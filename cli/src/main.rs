mod api;
mod audio;
mod job;
mod lipsync;
mod normalize;
mod options;
mod render;
mod splice;
mod sync;

use anyhow::{Context, Result, bail, ensure};
use serde::Serialize;
use serde_json::{Value, json};
use std::{
    env, fs,
    io::Write,
    path::{Path, PathBuf},
    process::{Command, ExitCode, Stdio},
    time::{Duration, Instant},
};

fn home() -> PathBuf {
    env::home_dir().expect("사용자 홈 폴더가 필요합니다")
}
fn expand(p: &str) -> PathBuf {
    if p == "~" {
        home()
    } else if let Some(sub) = p.strip_prefix("~/") {
        home().join(sub)
    } else {
        p.into()
    }
}
fn skill_dir() -> PathBuf {
    env::var_os("META_AVATAR_ROOT")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .parent()
                .unwrap()
                .to_owned()
        })
        .join("skills/meta-avatar")
}
fn config_dir() -> PathBuf {
    env::var_os("META_AVATAR_HOME")
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| home().join(".config/meta-avatar"))
}

// Caller files are data. External tools start in the installed skill, with no
// relative search path, even when the caller's PATH starts with "." or ":".
fn tool(program: impl AsRef<Path>) -> Command {
    let program = program.as_ref();
    let cwd = env::current_dir().ok();
    let path = env::var_os("PATH").unwrap_or_default();
    let dirs = env::split_paths(&path).filter(|p| {
        p.is_absolute()
            && cwd
                .as_ref()
                .is_none_or(|here| p != here && p.canonicalize().ok().as_ref() != Some(here))
    });
    let safe_path = env::join_paths(dirs).expect("PATH entries");
    #[cfg(windows)]
    let mut cmd = Command::new(if program.is_absolute() {
        program.to_owned()
    } else {
        program.with_extension("exe")
    });
    #[cfg(not(windows))]
    let mut cmd = Command::new(program);
    cmd.current_dir(skill_dir())
        .env("PATH", safe_path)
        .env("NoDefaultCurrentDirectoryInExePath", "1")
        .env_remove("PYTHONPATH")
        .env_remove("PYTHONHOME")
        .env_remove("PYTHONSTARTUP")
        .env_remove("FFREPORT");
    cmd
}

fn settings_path(value: &str) -> PathBuf {
    config_dir().join(expand(value))
}
fn read_json(path: &Path) -> Result<Value> {
    serde_json::from_slice(&fs::read(path).with_context(|| path.display().to_string())?)
        .with_context(|| format!("JSON 오류: {}", path.display()))
}
fn read_optional(path: &Path) -> Result<Value> {
    if path.try_exists()? {
        read_json(path)
    } else {
        Ok(json!({}))
    }
}
// 같은 폴더에서 완성한 뒤 교체한다. 렌더 ID가 든 파일에 절반만 쓴 JSON이 남지 않게 한다.
fn write_json(path: &Path, data: &Value) -> Result<()> {
    let parent = path.parent().context("저장 폴더 없음")?;
    fs::create_dir_all(parent)?;
    let mut tmp = tempfile::NamedTempFile::new_in(parent)?;
    let fmt = serde_json::ser::PrettyFormatter::with_indent(b" ");
    data.serialize(&mut serde_json::Serializer::with_formatter(&mut tmp, fmt))?;
    tmp.flush()?;
    tmp.as_file().sync_all()?;
    tmp.persist(path)?;
    Ok(())
}
fn load_config() -> Result<Value> {
    let mut cfg = read_optional(&config_dir().join("config.json"))?;
    ensure!(cfg.is_object(), "config.json 객체가 필요하다");
    for k in [
        "output_audio_dir",
        "output_video_dir",
        "env_file",
        "require_mount",
    ] {
        if let Some(p) = cfg[k].as_str().filter(|s| !s.is_empty()) {
            cfg[k] = if k == "env_file" {
                json!(settings_path(p))
            } else {
                json!(std::path::absolute(expand(p))?)
            };
        }
    }
    for kind in ["audio", "video"] {
        let key = format!("output_{kind}_dir");
        if cfg.get(&key).is_none() {
            cfg[key] = json!(home().join("meta-avatar-output").join(kind));
        }
    }
    Ok(cfg)
}
fn secret(name: &str, cfg: &Value) -> Option<String> {
    env::var(name).ok().filter(|s| !s.is_empty()).or_else(|| {
        let text = fs::read_to_string(settings_path(cfg["env_file"].as_str()?)).ok()?;
        text.lines()
            .rev()
            .filter_map(|line| line.split_once('='))
            .find(|(k, _)| k.trim() == name)
            .map(|(_, v)| v.trim().trim_matches(['\'', '"']).to_owned())
            .filter(|s| !s.is_empty())
    })
}
fn resolve_person<'a>(people: &'a Value, name: Option<&str>) -> Result<(&'a str, &'a Value)> {
    let people = people.as_object().context("people.json 객체가 필요하다")?;
    let who = name.filter(|s| !s.is_empty()).unwrap_or("default");
    for (k, p) in people {
        if who == k
            || (name.is_some()
                && p["aliases"]
                    .as_array()
                    .is_some_and(|a| a.iter().any(|v| v == who)))
        {
            return Ok((k, p));
        }
    }
    bail!(
        "people.json 에 없는 인물: {who} (등록: {})",
        people.keys().cloned().collect::<Vec<_>>().join(", ")
    )
}
fn duration(path: &Path) -> Result<f64> {
    let r = tool("ffprobe")
        .args([
            "-v",
            "error",
            "-show_entries",
            "format=duration",
            "-of",
            "csv=p=0",
        ])
        .arg(path)
        .output()?;
    ensure!(
        r.status.success(),
        "ffprobe: {}",
        String::from_utf8_lossy(&r.stderr)
    );
    Ok(std::str::from_utf8(&r.stdout)?.trim().parse()?)
}
// Python round는 이진 부동소수점 값을 십진수로 직접 반올림한다.
fn round(x: f64, digits: usize) -> f64 {
    format!("{x:.digits$}").parse().unwrap()
}

fn helper(name: &str, args: &[String], timeout_secs: u64) -> Result<Value> {
    let mut exe = env::current_exe()?;
    if cfg!(debug_assertions)
        && let Some(path) = env::var_os("META_AVATAR_TEST_HELPER")
    {
        exe = path.into();
    }
    ensure!(exe.is_absolute(), "보조 실행 파일은 절대 경로여야 합니다");
    let mut cmd = tool(exe);
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    // 파일로 받아 큰 출력도 파이프가 가득 차서 멈추지 않게 한다.
    let out = tempfile::NamedTempFile::new()?;
    let err = tempfile::NamedTempFile::new()?;
    let mut child = cmd
        .arg(name)
        .args(args)
        .stdin(Stdio::null())
        .stdout(out.reopen()?)
        .stderr(err.reopen()?)
        .spawn()?;
    let start = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if timeout_secs != 0 && start.elapsed() >= Duration::from_secs(timeout_secs) {
            #[cfg(unix)]
            let _ = tool("kill")
                .args(["-KILL", "--", &format!("-{}", child.id())])
                .output();
            #[cfg(windows)]
            let _ = tool("taskkill")
                .args(["/T", "/F", "/PID", &child.id().to_string()])
                .output();
            let _ = child.kill();
            let _ = child.wait();
            bail!("{name} 시간 초과 ({timeout_secs}초)")
        }
        std::thread::sleep(Duration::from_millis(25));
    };
    if !status.success() {
        let msg = fs::read_to_string(err.path())?;
        let text = msg.trim();
        bail!(
            "실행 실패(코드 {}): {}",
            status.code().unwrap_or(-1),
            text.chars()
                .skip(text.chars().count().saturating_sub(400))
                .collect::<String>()
        );
    }
    let text = fs::read_to_string(out.path())?;
    Ok(serde_json::from_str(
        text.trim().lines().last().context("결과 없음")?,
    )?)
}

fn run() -> Result<i32> {
    ensure!(
        skill_dir().is_absolute() && config_dir().is_absolute() && home().is_absolute(),
        "플러그인·설정·사용자 홈은 절대 경로여야 합니다"
    );
    #[cfg(not(debug_assertions))]
    ensure!(
        env::var_os("META_AVATAR_TEST_SERVER").is_none()
            && env::var_os("META_AVATAR_TEST_HELPER").is_none(),
        "시험 대역은 디버그 빌드에서만 사용합니다"
    );
    let args: Vec<_> = env::args().skip(1).collect();
    if let Some((name, rest)) = args.split_first().filter(|(n, _)| !n.starts_with('-')) {
        let value = match name.as_str() {
            "tts-normalize" => return normalize::cli(rest),
            "lipsync-check" => lipsync::cli(rest)?,
            "splice-mouth" => splice::cli(rest)?,
            "syncnet-offset" => sync::cli(rest)?,
            "jev" => api::jev_cli(rest, secret("JEV_API_KEY", &load_config()?).as_deref())?,
            _ => {
                return Ok(options::error(&format!(
                    "unrecognized arguments: {}",
                    args.join(" ")
                )));
            }
        };
        println!("{value}");
        return Ok(0);
    }
    if args.iter().any(|a| a == "--help" || a == "-h") {
        options::help();
        return Ok(0);
    }
    match options::parse(&args) {
        Ok(opts) => job::run(opts),
        Err(e) => Ok(options::error(&e.to_string())),
    }
}
fn main() -> ExitCode {
    match run() {
        Ok(code) => ExitCode::from(code as u8),
        Err(e) => {
            eprintln!("{e:#}");
            ExitCode::FAILURE
        }
    }
}

fn python_float(value: f64) -> String {
    if value.is_finite() && value != 0.0 && (value.abs() < 0.0001 || value.abs() >= 1e16) {
        let text = format!("{value:e}");
        let (mantissa, exponent) = text.split_once('e').expect("scientific format");
        let exponent: i32 = exponent.parse().expect("formatted exponent");
        return format!("{mantissa}e{exponent:+03}");
    }
    let text = value.to_string();
    if !text.contains(['.', 'e', 'E']) {
        format!("{text}.0")
    } else {
        text
    }
}
#[cfg(test)]
mod numeric_arguments {
    #[test]
    fn decimal_and_exponent_thresholds() {
        for (v, expected) in [
            (0.000001, "1e-06"),
            (0.0001, "0.0001"),
            (25.0, "25.0"),
            (1e16, "1e+16"),
        ] {
            assert_eq!(crate::python_float(v), expected);
        }
    }
}
