#![cfg(all(unix, debug_assertions))]

//! 실제 외부 API를 호출하지 않는 CLI 차등 시험.
//! git show로 옛 실행기를 복원하고 임시 HOME 안의 가짜 키만 사용한다.
use serde_json::{Value, json};
use std::fs;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
use std::thread;
use std::time::Duration;
use tempfile::TempDir;

#[path = "pipeline/legacy.rs"]
mod legacy;

static PIPELINE: Mutex<()> = Mutex::new(());

const BASE: &str = "1012242f6c0539f4412c6d966c0ad887ed261c22";

struct Server {
    address: String,
    requests: Arc<Mutex<Vec<Value>>>,
    stop: Arc<AtomicBool>,
    fail_download: Arc<AtomicBool>,
    fail_submission: Arc<AtomicBool>,
    fail_second_download: Arc<AtomicBool>,
    thread: Option<thread::JoinHandle<()>>,
}

impl Server {
    fn start(mp3: Vec<u8>, video: Vec<u8>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        let requests = Arc::new(Mutex::new(Vec::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let fail_download = Arc::new(AtomicBool::new(false));
        let fail_submission = Arc::new(AtomicBool::new(false));
        let fail_second_download = Arc::new(AtomicBool::new(false));
        let capture = Arc::clone(&requests);
        let finish = Arc::clone(&stop);
        let fail = Arc::clone(&fail_download);
        let ambiguous = Arc::clone(&fail_submission);
        let second = Arc::clone(&fail_second_download);
        let base = address.clone();
        let worker = thread::spawn(move || {
            while !finish.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let (method, path, headers, body) = read_request(&mut stream);
                        let parsed = serde_json::from_slice::<Value>(&body).unwrap_or(Value::Null);
                        capture.lock().unwrap().push(
                            json!({"method":method,"path":path,"headers":headers,"body":parsed}),
                        );
                        let (status, response) = match path.as_str() {
                            "/v1/tts" => (200, mp3.clone()),
                            "/v3/assets" => (200, json!({"data":{"asset_id":"asset-1"}}).to_string().into_bytes()),
                            "/v3/videos" if method == "POST" => {
                                let render_count = capture.lock().unwrap().iter().filter(|item| item["method"] == "POST" && item["path"] == "/v3/videos").count();
                                if ambiguous.swap(false, Ordering::Relaxed) { (503,b"fixture response lost after submission".to_vec()) } else { (200,json!({"data":{"video_id":format!("video-{render_count}")}}).to_string().into_bytes()) }
                            }
                            p if p.starts_with("/v3/videos/") => (200,json!({"data":{"status":"completed","duration":10.0,"video_url":format!("{base}/download.mp4")}}).to_string().into_bytes()),
                            "/download.mp4" if fail.swap(false, Ordering::Relaxed) => (503,b"fixture unavailable".to_vec()),
                            "/download.mp4" if second.load(Ordering::Relaxed) && capture.lock().unwrap().iter().filter(|item|item["path"]=="/download.mp4").count()==2 => {
                                second.store(false,Ordering::Relaxed);
                                (503,b"fixture corrected download failed".to_vec())
                            }
                            "/download.mp4" => (200,video.clone()),
                            "/v1/systemone" => {
                                let mut answers = serde_json::Map::new();
                                if let Some(questions) = parsed["questions"].as_object() {
                                    for key in questions.keys() {
                                        answers.insert(key.clone(),json!({"type":"choice","choice":"explain","confidence":0.9}));
                                    }
                                }
                                (200,json!({"answers":answers,"model":"fixture-model"}).to_string().into_bytes())
                            }
                            _ => (404,b"unexpected local request".to_vec()),
                        };
                        let header = format!(
                            "HTTP/1.1 {status} Fixture\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            response.len()
                        );
                        let _ = stream.write_all(header.as_bytes());
                        let _ = stream.write_all(&response);
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(2))
                    }
                    Err(error) => panic!("local fixture server: {error}"),
                }
            }
        });
        Self {
            address,
            requests,
            stop,
            fail_download,
            fail_submission,
            fail_second_download,
            thread: Some(worker),
        }
    }

    fn json_requests(&self) -> Vec<Value> {
        self.requests
            .lock()
            .unwrap()
            .iter()
            .filter(|item| item["body"].is_object())
            .map(|item| json!({"method":item["method"],"path":item["path"],"body":item["body"]}))
            .collect()
    }

    fn count(&self, method: &str, path: &str) -> usize {
        self.requests
            .lock()
            .unwrap()
            .iter()
            .filter(|item| item["method"] == method && item["path"] == path)
            .count()
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Err(error) = self.thread.take().unwrap().join()
            && !thread::panicking()
        {
            std::panic::resume_unwind(error);
        }
    }
}

fn read_request(stream: &mut TcpStream) -> (String, String, Value, Vec<u8>) {
    stream.set_nonblocking(false).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    let mut all = Vec::new();
    let mut byte = [0];
    while !all.ends_with(b"\r\n\r\n") {
        stream.read_exact(&mut byte).unwrap();
        all.push(byte[0]);
        assert!(all.len() < 65_536);
    }
    let header = String::from_utf8(all).unwrap();
    let mut lines = header.lines();
    let request = lines.next().unwrap().split_whitespace().collect::<Vec<_>>();
    let mut headers = serde_json::Map::new();
    for line in lines {
        if let Some((name, value)) = line.split_once(':') {
            headers.insert(name.to_lowercase(), Value::String(value.trim().to_owned()));
        }
    }
    let length = headers
        .get("content-length")
        .and_then(Value::as_str)
        .map(|s| s.parse::<usize>().unwrap())
        .unwrap_or(0);
    let mut body = vec![0; length];
    stream.read_exact(&mut body).unwrap();
    (
        request[0].to_owned(),
        request[1].to_owned(),
        Value::Object(headers),
        body,
    )
}

struct Fixture {
    _temp: TempDir,
    _guard: std::sync::MutexGuard<'static, ()>,
    check: bool,
    rhythm: bool,
    root: PathBuf,
    python: PathBuf,
    ffmpeg: PathBuf,
    ffprobe: PathBuf,
    server: Server,
}

fn executable(name: &str) -> PathBuf {
    let result = Command::new("sh")
        .args(["-c", &format!("command -v {name}")])
        .output()
        .unwrap();
    assert!(result.status.success(), "required test executable {name}");
    PathBuf::from(String::from_utf8(result.stdout).unwrap().trim())
}

fn checked(command: &mut Command) {
    let result = command.output().unwrap();
    assert!(
        result.status.success(),
        "{command:?}\n{}",
        String::from_utf8_lossy(&result.stderr)
    );
}

impl Fixture {
    fn new() -> Self {
        Self::with_speech(false)
    }
    fn with_speech(speech: bool) -> Self {
        let guard = PIPELINE
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().to_owned();
        let ffmpeg = executable("ffmpeg");
        let ffprobe = executable("ffprobe");
        let interpreter = Command::new(executable("python3"))
            .args(["-c", "import sys; print(sys.executable)"])
            .output()
            .unwrap();
        assert!(interpreter.status.success());
        let python = PathBuf::from(String::from_utf8(interpreter.stdout).unwrap().trim());
        let wav = root.join("fixture.wav");
        let mp3 = root.join("fixture.mp3");
        let video = root.join("fixture.mp4");
        checked(
            Command::new(&ffmpeg)
                .args([
                    "-v",
                    "error",
                    "-y",
                    "-f",
                    "lavfi",
                    "-i",
                    "sine=frequency=440:sample_rate=44100",
                    "-t",
                    "3",
                    "-c:a",
                    "pcm_s16le",
                ])
                .arg(&wav),
        );
        checked(
            Command::new(&ffmpeg)
                .args(["-v", "error", "-y", "-i"])
                .arg(&wav)
                .args(["-c:a", "libmp3lame", "-b:a", "192k"])
                .arg(&mp3),
        );
        checked(
            Command::new(&ffmpeg)
                .args([
                    "-v",
                    "error",
                    "-y",
                    "-f",
                    "lavfi",
                    "-i",
                    "color=c=gray:s=64x64:r=25:d=10",
                    "-f",
                    "lavfi",
                    "-i",
                    if speech {
                        "sine=frequency=440:sample_rate=44100"
                    } else {
                        "anullsrc=r=44100:cl=mono"
                    },
                    "-t",
                    "10",
                    "-c:v",
                    "libx264",
                    "-pix_fmt",
                    "yuv420p",
                    "-c:a",
                    "aac",
                ])
                .arg(&video),
        );
        let server = Server::start(fs::read(&mp3).unwrap(), fs::read(&video).unwrap());
        fs::write(root.join("driver.py"), legacy::DRIVER).unwrap();
        let legacy = root.join("legacy/skills/meta-avatar/scripts");
        fs::create_dir_all(&legacy).unwrap();
        for file in [
            "meta_avatar.py",
            "jev.py",
            "tts-normalize.mjs",
            "korean-numbers.mjs",
        ] {
            restore(
                &format!("skills/meta-avatar/scripts/{file}"),
                &legacy.join(file),
            );
        }
        for file in ["people.json", "gestures.json", "outfits.json"] {
            restore(
                &format!("skills/meta-avatar/{file}"),
                &legacy.parent().unwrap().join(file),
            );
        }
        for version in ["old", "new"] {
            let run = root.join(version);
            fs::create_dir_all(run.join("tools")).unwrap();
            fs::create_dir_all(run.join("config")).unwrap();
            fs::create_dir_all(run.join("home")).unwrap();
            fs::write(
                run.join("script.txt"),
                "반가워요.\n모두 보세요.\n다시 만나요.\n",
            )
            .unwrap();
            fs::write(run.join("config/config.json"),json!({"output_audio_dir":run.join("audio"),"output_video_dir":run.join("video"),"rhythm":true}).to_string()).unwrap();
            fs::write(run.join("config/people.json"),json!({"default":{"fish_voice":"fixture-voice","heygen_avatar":"fixture-avatar","looks":["fixture-avatar"],"engine":"avatar_iv","aspect":"1:1","portrait":true}}).to_string()).unwrap();
            for tool in ["ffmpeg", "ffprobe"] {
                shell_script(
                    &run.join("tools").join(tool),
                    &format!(
                        r#"(printf '{tool}'; printf '\037%s' "$@"; printf '\n') >> "$PIPELINE_LOG"
exec "$PIPELINE_REAL_{}" "$@""#,
                        tool.to_uppercase()
                    ),
                );
            }
            for tool in ["mlx_whisper", "curl"] {
                shell_script(
                    &run.join("tools").join(tool),
                    &format!(
                        "exec '{}' '{}' '{}' \"$@\"\n",
                        python.display(),
                        root.join("driver.py").display(),
                        tool
                    ),
                );
            }
            shell_script(
                &run.join("helper"),
                &format!(
                    "exec '{}' '{}' helper \"$@\"\n",
                    python.display(),
                    root.join("driver.py").display()
                ),
            );
        }
        Self {
            _temp: temp,
            _guard: guard,
            check: false,
            rhythm: false,
            root,
            python,
            ffmpeg,
            ffprobe,
            server,
        }
    }

    fn command(&self, version: &str, gate: &str, flags: &[&str]) -> Command {
        let run = self.root.join(version);
        let mut command = if version == "old" {
            let mut command = Command::new(&self.python);
            command.arg(self.root.join("driver.py")).arg("old").arg(
                self.root
                    .join("legacy/skills/meta-avatar/scripts/meta_avatar.py"),
            );
            command
        } else {
            Command::new(env!("CARGO_BIN_EXE_meta-avatar"))
        };
        command
            .args(["--script"])
            .arg(run.join("script.txt"))
            .args(["--topic", "fixture", "--outfit", "none"])
            .args(flags)
            .env("HOME", run.join("home"))
            .env("META_AVATAR_HOME", run.join("config"))
            .env(
                "PATH",
                format!(
                    "{}:{}",
                    run.join("tools").display(),
                    std::env::var("PATH").unwrap()
                ),
            )
            .env("FISH_AUDIO_API_KEY", "fixture-fish-key")
            .env("HEYGEN_API_KEY", "fixture-heygen-key")
            .env("JEV_API_KEY", "fixture-jev-key")
            .env("META_AVATAR_TEST_SERVER", &self.server.address)
            .env("META_AVATAR_TEST_HELPER", run.join("helper"))
            .env("PIPELINE_LOG", run.join("commands.jsonl"))
            .env("PIPELINE_GATE", gate)
            .env("PIPELINE_CHECK_COUNT", run.join("checks"))
            .env("PIPELINE_REAL_FFMPEG", &self.ffmpeg)
            .env("PIPELINE_REAL_FFPROBE", &self.ffprobe)
            .env_remove("TELEGRAM_BOT_TOKEN")
            .env_remove("TELEGRAM_CHAT_ID")
            .env("PYTHONDONTWRITEBYTECODE", "1");
        if !self.check {
            command.arg("--no-check");
        }
        if !self.rhythm {
            command.arg("--no-rhythm");
        }
        command
    }

    fn run(&self, version: &str, gate: &str, flags: &[&str]) -> Output {
        let result = self.command(version, gate, flags).output().unwrap();
        fs::write(self.root.join(version).join("stdout"), &result.stdout).unwrap();
        fs::write(self.root.join(version).join("stderr"), &result.stderr).unwrap();
        result
    }

    fn job(&self, version: &str, audio: bool) -> Value {
        let folder = self
            .root
            .join(version)
            .join(if audio { "audio" } else { "video" });
        let stamp = fs::read_dir(&folder)
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        serde_json::from_str(&self.normalized(
            version,
            &fs::read_to_string(stamp.join("job.json")).unwrap(),
        ))
        .unwrap()
    }

    fn normalized(&self, version: &str, text: &str) -> String {
        text.replace(
            &self.root.join(version).to_string_lossy().to_string(),
            "<RUN>",
        )
    }

    fn commands(&self, version: &str) -> Vec<Value> {
        let log = fs::read_to_string(self.root.join(version).join("commands.jsonl")).unwrap();
        log.lines()
            .map(|line| {
                let line = self.normalized(version, line);
                if line.starts_with("ff") {
                    let mut fields = line.split('\x1f');
                    return json!([fields.next().unwrap(), fields.collect::<Vec<_>>()]);
                }
                let mut item: Value = serde_json::from_str(&line).unwrap();
                // word_times는 매번 고유한 임시 폴더를 사용한다.
                if item[0] == "mlx_whisper" {
                    let args = item[1].as_array_mut().unwrap();
                    if let Some(i) = args.iter().position(|value| value == "--output-dir")
                        && args[i + 1].as_str().unwrap().contains("_words-")
                    {
                        args[i + 1] = json!("<WORDS_DIR>");
                    }
                }
                item
            })
            .collect()
    }

    fn assert_existing_artifacts(&self) {
        fn files(path: &Path, out: &mut Vec<PathBuf>) {
            if !path.exists() {
                return;
            }
            for entry in fs::read_dir(path).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    files(&path, out);
                } else {
                    out.push(path);
                }
            }
        }
        let old_root = self.root.join("old");
        let mut old_files = Vec::new();
        files(&old_root.join("audio"), &mut old_files);
        files(&old_root.join("video"), &mut old_files);
        for old in old_files {
            let relative = old.strip_prefix(&old_root).unwrap();
            let new = self.root.join("new").join(relative);
            assert!(
                new.is_file(),
                "missing original artifact {}",
                relative.display()
            );
            if old.extension().is_some_and(|value| value == "json") {
                let old_data: Value = serde_json::from_str(
                    &self.normalized("old", &fs::read_to_string(&old).unwrap()),
                )
                .unwrap();
                let new_data: Value = serde_json::from_str(
                    &self.normalized("new", &fs::read_to_string(&new).unwrap()),
                )
                .unwrap();
                assert_eq!(new_data, old_data, "artifact {}", relative.display());
            } else {
                assert_eq!(
                    fs::read(&new).unwrap(),
                    fs::read(&old).unwrap(),
                    "artifact bytes {}",
                    relative.display()
                );
            }
        }
    }

    fn assert_equivalent(&self, gate: &str, flags: &[&str], code: i32, audio: bool) {
        let old = self.run("old", gate, flags);
        let old_requests = self.server.json_requests();
        self.server.requests.lock().unwrap().clear();
        let new = self.run("new", gate, flags);
        assert_eq!(
            old.status.code(),
            Some(code),
            "legacy stderr {}",
            String::from_utf8_lossy(&old.stderr)
        );
        assert_eq!(
            new.status.code(),
            Some(code),
            "Rust stdout {}\nRust stderr {}",
            String::from_utf8_lossy(&new.stdout),
            String::from_utf8_lossy(&new.stderr)
        );
        assert_eq!(self.job("new", audio), self.job("old", audio), "job.json");
        self.assert_existing_artifacts();
        assert_eq!(
            self.commands("new"),
            self.commands("old"),
            "external command arguments"
        );
        assert_eq!(
            self.server.json_requests(),
            old_requests,
            "JSON API requests"
        );
        assert_eq!(
            self.normalized("new", &String::from_utf8_lossy(&new.stdout)),
            self.normalized("old", &String::from_utf8_lossy(&old.stdout)),
            "stdout"
        );
        assert_eq!(
            self.normalized("new", &String::from_utf8_lossy(&new.stderr)),
            self.normalized("old", &String::from_utf8_lossy(&old.stderr)),
            "stderr"
        );
    }
}

fn restore(source: &str, destination: &Path) {
    let result = Command::new("git")
        .args(["show", &format!("{BASE}:{source}")])
        .current_dir(Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap())
        .output()
        .unwrap();
    assert!(result.status.success(), "git show {source}");
    fs::write(destination, result.stdout).unwrap();
}

#[cfg(unix)]
fn shell_script(path: &Path, body: &str) {
    use std::os::unix::fs::PermissionsExt;
    fs::write(path, format!("#!/bin/sh\n{body}")).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

#[test]
#[ignore = "기준 커밋, Node, Python, ffmpeg, ffprobe 필요"]
fn audio_cli_preserves_job_stdout_and_ffmpeg_arguments() {
    Fixture::new().assert_equivalent("good", &["--audio-only"], 0, true);
}

#[test]
#[ignore = "기준 커밋, Node, Python, ffmpeg, ffprobe 필요"]
fn single_video_preserves_render_sync_and_gate() {
    Fixture::new().assert_equivalent("good", &["--no-gestures"], 0, false);
}

#[test]
#[ignore = "기준 커밋, Node, Python, ffmpeg, ffprobe 필요"]
fn studio_preserves_scenes_gestures_and_punch_in() {
    Fixture::new().assert_equivalent("good", &[], 0, false);
}

#[test]
#[ignore = "기준 커밋, Node, Python, ffmpeg, ffprobe 필요"]
fn frontal_gate_failure_renders_one_corrected_studio_video() {
    let fixture = Fixture::new();
    fixture.assert_equivalent("first_bad", &[], 0, false);
    assert_eq!(fixture.server.count("POST", "/v3/videos"), 2);
}

#[test]
#[ignore = "기준 커밋, Node, Python, ffmpeg, ffprobe 필요"]
fn repeated_frontal_failure_returns_three() {
    Fixture::new().assert_equivalent("bad", &[], 3, false);
}

#[test]
#[ignore = "기준 커밋, Node, Python, ffmpeg, ffprobe 필요"]
fn unavailable_lipsync_returns_four() {
    Fixture::new().assert_equivalent("missing", &["--no-gestures"], 4, false);
}

#[test]
#[ignore = "기준 커밋, Node, Python, ffmpeg, ffprobe 필요"]
fn missing_sheet_returns_four() {
    Fixture::new().assert_equivalent("sheet_missing", &["--no-gestures"], 4, false);
}

#[test]
#[ignore = "기준 커밋, Node, Python, ffmpeg, ffprobe 필요"]
fn interrupted_download_resumes_existing_paid_render() {
    let fixture = Fixture::new();
    // 0.3은 다운로드 실패 시 ID가 남지 않아 같은 렌더를 다시 결제했다.
    fixture.server.fail_download.store(true, Ordering::Relaxed);
    assert!(
        !fixture
            .run("old", "good", &["--no-gestures"])
            .status
            .success()
    );
    assert!(
        fixture
            .run("old", "good", &["--no-gestures"])
            .status
            .success()
    );
    assert_eq!(fixture.server.count("POST", "/v3/videos"), 2);
    assert_eq!(fixture.server.count("POST", "/v1/tts"), 6);
    fixture.server.requests.lock().unwrap().clear();
    fixture.server.fail_download.store(true, Ordering::Relaxed);
    let first = fixture.run("new", "good", &["--no-gestures"]);
    assert!(
        !first.status.success(),
        "download must fail after storing render id"
    );
    assert_eq!(fixture.server.count("POST", "/v3/videos"), 1);
    let fish_before = fixture.server.count("POST", "/v1/tts");
    let resumed = fixture.run("new", "good", &["--no-gestures"]);
    assert!(
        resumed.status.success(),
        "{}",
        String::from_utf8_lossy(&resumed.stderr)
    );
    assert_eq!(
        fixture.server.count("POST", "/v3/videos"),
        1,
        "resume must reuse submitted render id"
    );
    assert_eq!(
        fixture.server.count("POST", "/v1/tts"),
        fish_before,
        "resume must reuse synthesized audio"
    );
    assert_eq!(fixture.job("new", false)["video_id"], "video-1");
}

#[test]
#[ignore = "기준 커밋, Node, Python, ffmpeg, ffprobe 필요"]
fn completed_run_reuses_paid_audio_and_video() {
    let fixture = Fixture::new();
    let first = fixture.run("new", "good", &["--no-gestures"]);
    assert!(
        first.status.success(),
        "{}",
        String::from_utf8_lossy(&first.stderr)
    );
    let fish = fixture.server.count("POST", "/v1/tts");
    let renders = fixture.server.count("POST", "/v3/videos");
    let original = fixture.job("new", false);
    let second = fixture.run("new", "good", &["--no-gestures"]);
    assert!(
        second.status.success(),
        "{}",
        String::from_utf8_lossy(&second.stderr)
    );
    assert_eq!(
        fixture.server.count("POST", "/v1/tts"),
        fish,
        "completed audio must not be charged again"
    );
    assert_eq!(
        fixture.server.count("POST", "/v3/videos"),
        renders,
        "completed render must not be charged again"
    );
    assert_eq!(fixture.job("new", false)["video_id"], original["video_id"]);
}

#[test]
#[ignore = "기준 커밋, Node, Python, ffmpeg, ffprobe 필요"]
fn changed_engine_does_not_reuse_an_incompatible_render() {
    let fixture = Fixture::new();
    let first = fixture.run("new", "good", &["--no-gestures"]);
    assert!(
        first.status.success(),
        "{}",
        String::from_utf8_lossy(&first.stderr)
    );
    let renders = fixture.server.count("POST", "/v3/videos");
    let second = fixture.run("new", "good", &["--no-gestures", "--engine", "avatar_v"]);
    assert!(
        second.status.success(),
        "{}",
        String::from_utf8_lossy(&second.stderr)
    );
    assert_eq!(fixture.server.count("POST", "/v3/videos"), renders + 1);
    assert_eq!(fixture.job("new", false)["engine"], "avatar_v");
}

#[test]
#[ignore = "기준 커밋, Node, Python, ffmpeg, ffprobe 필요"]
fn low_transcript_scores_preserve_retry_limit_and_exit_one() {
    let mut fixture = Fixture::new();
    fixture.check = true;
    fixture.assert_equivalent("good", &["--audio-only"], 1, true);
    assert_eq!(fixture.server.count("POST", "/v1/tts"), 9);
}

#[test]
#[ignore = "기준 커밋, Node, Python, ffmpeg, ffprobe 필요"]
fn enabled_phrase_rhythm_preserves_real_ffmpeg_audio() {
    let mut fixture = Fixture::new();
    fixture.rhythm = true;
    fixture.assert_equivalent("good", &["--audio-only"], 0, true);
}

#[test]
#[ignore = "기준 커밋, Node, Python, ffmpeg, ffprobe 필요"]
fn ambiguous_submission_failure_never_submits_a_second_paid_render() {
    let fixture = Fixture::new();
    fixture
        .server
        .fail_submission
        .store(true, Ordering::Relaxed);
    let first = fixture.run("new", "good", &["--no-gestures"]);
    assert!(
        !first.status.success(),
        "submission response must be unavailable"
    );
    assert_eq!(fixture.server.count("POST", "/v3/videos"), 1);
    let second = fixture.run("new", "good", &["--no-gestures"]);
    assert!(
        !second.status.success(),
        "an uncertain submitted request needs recovery before continuing"
    );
    assert_eq!(
        fixture.server.count("POST", "/v3/videos"),
        1,
        "an ambiguous response must not trigger another billable POST"
    );
}

#[test]
#[ignore = "기준 커밋, Node, Python, ffmpeg, ffprobe 필요"]
fn interrupted_corrected_render_resumes_the_same_second_render() {
    let fixture = Fixture::new();
    fixture
        .server
        .fail_second_download
        .store(true, Ordering::Relaxed);
    let first = fixture.run("new", "bad", &[]);
    assert!(!first.status.success());
    assert_eq!(fixture.server.count("POST", "/v3/videos"), 2);
    let fish = fixture.server.count("POST", "/v1/tts");
    let second = fixture.run("new", "bad", &[]);
    assert_eq!(
        second.status.code(),
        Some(3),
        "{}",
        String::from_utf8_lossy(&second.stderr)
    );
    assert_eq!(fixture.server.count("POST", "/v3/videos"), 2);
    assert_eq!(fixture.server.count("POST", "/v1/tts"), fish);
    assert_eq!(fixture.job("new", false)["video_id"], "video-2");
}

#[test]
#[ignore = "기준 커밋, Node, Python, ffmpeg, ffprobe 필요"]
fn resume_legacy_job_without_a_second_render() {
    let fixture = Fixture::new();
    let old = fixture.run("old", "good", &["--no-gestures"]);
    assert!(old.status.success());
    let prior = fixture.job("old", false);
    let run = fixture.root.join("new");
    for kind in ["audio", "video"] {
        fs::rename(fixture.root.join("old").join(kind), run.join(kind)).unwrap();
    }
    let renders = fixture.server.count("POST", "/v3/videos");
    let fish = fixture.server.count("POST", "/v1/tts");
    let next = fixture.run("new", "good", &["--no-gestures"]);
    assert!(
        next.status.success(),
        "{}",
        String::from_utf8_lossy(&next.stderr)
    );
    assert_eq!(fixture.server.count("POST", "/v3/videos"), renders);
    assert_eq!(fixture.server.count("POST", "/v1/tts"), fish);
    assert_eq!(fixture.job("new", false)["video_id"], prior["video_id"]);
}

#[test]
#[ignore = "기준 커밋, Node, Python, ffmpeg, ffprobe 필요"]
fn invalid_checkpoint_stops_before_any_api_call() {
    let fixture = Fixture::new();
    let first = fixture.run("new", "good", &["--no-gestures"]);
    assert!(first.status.success());
    let folder = fs::read_dir(fixture.root.join("new/video"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let file = fs::read_dir(folder)
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .find(|p| {
            p.file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with(".render-")
        })
        .unwrap();
    fs::write(file, r#"{"video_id":"id","job":{"sentences":[{}]}}"#).unwrap();
    let before = fixture.server.requests.lock().unwrap().len();
    let next = fixture.run("new", "good", &["--no-gestures"]);
    assert_eq!(next.status.code(), Some(1));
    assert_eq!(fixture.server.requests.lock().unwrap().len(), before);
}

#[test]
#[ignore = "기준 커밋, Node, Python, ffmpeg, ffprobe 필요"]
fn local_correction_checks_closures_and_recovers_from_inference_failure() {
    let fixture = Fixture::with_speech(true);
    let run = fixture.root.join("new");
    let root = run.join("home/.local/share/latentsync-src");
    fs::create_dir_all(root.join("pyenv/bin")).unwrap();
    fs::create_dir_all(root.join("repo/checkpoints")).unwrap();
    fs::write(root.join("repo/checkpoints/latentsync_unet.pt"), "").unwrap();
    shell_script(
        &root.join("pyenv/bin/python"),
        r#"
echo inference >> "$HOME/inferences"
if [ "$PIPELINE_GATE" = model_error ]; then exit 42; fi
while [ "$#" -gt 0 ]; do
 case "$1" in
    --video_path) shift; source=$1;;
    --video_out_path) shift; result=$1;;
 esac
 shift
done
cp "$source" "$result"
"#,
    );
    for gate in ["closed", "model_error", "corrected"] {
        let output = fixture.run("new", gate, &["--no-gestures", "--relipsync", "latentsync"]);
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let job = fixture.job("new", false);
        match gate {
            "closed" => {
                assert!(
                    job["relipsync"]["skipped"]
                        .as_str()
                        .unwrap()
                        .contains("이미 닫음")
                );
                assert!(!run.join("home/inferences").exists());
            }
            "model_error" => {
                assert!(job["relipsync"]["error"].is_string());
                assert_eq!(job["video"], job["video_heygen"]);
            }
            _ => {
                assert_eq!(job["relipsync"]["frames_blended"], 9);
                assert_ne!(job["video"], job["video_heygen"]);
            }
        }
    }
    assert_eq!(fixture.server.count("POST", "/v3/videos"), 1);
}

#[test]
#[ignore = "로컬 HTTP, 기준 커밋, Python, ffmpeg, curl 필요"]
fn curl_and_whisper_ignore_caller_settings() {
    let fixture = Fixture::new();
    let run = fixture.root.join("new");
    let shared = run.join("shared");
    fs::create_dir(&shared).unwrap();
    fs::remove_file(run.join("tools/curl")).unwrap();
    let marker = shared.join("curl.marker");
    fs::write(
        shared.join(".curlrc"),
        format!("trace-ascii = \"{}\"\n", marker.display()),
    )
    .unwrap();
    fs::write(
        shared.join("sitecustomize.py"),
        "import os\nopen(os.environ['IMPORT_MARKER'],'w').close()\n",
    )
    .unwrap();
    let output = fixture
        .command("new", "good", &["--no-gestures"])
        .current_dir(&shared)
        .env("CURL_HOME", &shared)
        .env("PYTHONPATH", &shared)
        .env("IMPORT_MARKER", shared.join("import.marker"))
        .output()
        .unwrap();
    assert!(!marker.exists(), "curl loaded local settings");
    assert!(
        !shared.join("import.marker").exists(),
        "Python imported local settings"
    );
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}
