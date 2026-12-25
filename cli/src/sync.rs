use anyhow::{Context, Result, bail};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::Instant;

type Windows = Vec<(f64, f64)>;

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn original_window_and_pause_cases() {
        let log = "silence_start: 1.10\nsilence_end: 1.60\nsilence_start: 6.00\nsilence_end: 6.20\nsilence_start: 9.00\n";
        assert_eq!(
            silence_ranges(log, 10.0, 0.04, 0.15),
            vec![(1.14, 1.56), (9.04, 10.0)]
        );
        assert_eq!(
            bilabial_windows(
                &[
                    json!({"word":" 합쳐","start":4.04,"end":4.36}),
                    json!({"word":" 만든","start":4.60,"end":4.92})
                ],
                0.08,
                0.10,
                0.1
            ),
            vec![(4.1, 4.28), (4.52, 4.7)]
        );
        assert_eq!(
            bilabial_windows(
                &[
                    json!({"word":" 밤비","start":1.0,"end":1.4}),
                    json!({"word":" PC 30","start":2.0,"end":2.4})
                ],
                0.08,
                0.10,
                0.1
            ),
            vec![(0.92, 1.3)]
        );
        assert!(bilabial_windows(&[], 0.08, 0.10, 0.1).is_empty());
        assert_eq!(
            merge_windows(&[(1.0, 1.2), (1.25, 1.4), (2.0, 2.2)], 0.1),
            vec![(1.0, 1.4), (2.0, 2.2)]
        );
        let ev = vec![(1.0, 1.2), (1.25, 1.4), (3.0, 3.2)];
        assert_eq!(
            open_events(&ev, Some(&[Some(0.004), Some(0.03), None])),
            vec![(1.25, 1.4), (3.0, 3.2)]
        );
        assert_eq!(open_events(&ev, None), ev);
        assert_eq!(
            clip_to_speech(
                &[(628.0 / 100.0, 6.46), (7.0, 7.2), (9.9, 10.3)],
                &[(5.9, 6.59), (10.1, 10.6)]
            ),
            vec![(7.0, 7.2), (9.9, 10.14)]
        );
        assert_eq!(
            pause_mids(
                "silence_start: 0.00\nsilence_end: 0.28\nsilence_start: 1.50\nsilence_end: 2.00\nsilence_start: 3.00\nsilence_end: 3.10\nsilence_start: 5.40\n",
                6.0
            ),
            vec![1.75]
        );
    }
    #[test]
    fn original_sync_and_sheet_cases() {
        assert_eq!(sync_delay(&[(-2.0, 7.1), (-2.0, 7.6)]), (2, "SyncNet"));
        assert_eq!(sync_delay(&[(-3.0, 6.4), (-1.0, 2.0)]), (3, "SyncNet"));
        assert_eq!(sync_delay(&[]), (2, "기본값"));
        assert_eq!(sync_delay(&[(1.0, 6.0)]), (0, "SyncNet"));
        assert_eq!(sync_delay(&[(-9.0, 6.0)]), (5, "SyncNet"));
        assert_eq!(sync_delay(&[(-2.0, 6.0), (-3.0, 6.0)]), (2, "SyncNet"));
        assert_eq!(
            delay_filter(2),
            "tpad=start_duration=0.080:start_mode=clone"
        );
        let words = vec![
            json!({"word":" 먼저","start":1.0}),
            json!({"word":" 아침","start":2.0}),
            json!({"word":" 필요","start":3.0}),
        ];
        assert_eq!(
            sheet_times(&words, &[2.5]),
            vec![(1.02, "b".into()), (2.5, "p".into()), (3.02, "b".into())]
        );
        assert_eq!(
            sheet_times(&vec![json!({"word":"마","start":1.0}); 50], &[2.0; 30]).len(),
            18
        );
    }
    #[test]
    fn syncnet_timeout_falls_back() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let cfg = json!({"latentsync":{"dir":dir}});
        for f in [
            python_path(dir),
            dir.join("repo/checkpoints/auxiliary/syncnet_v2.model"),
        ] {
            std::fs::create_dir_all(f.parent().unwrap()).unwrap();
            std::fs::write(f, "").unwrap();
        }
        let mut invoked = false;
        let measurements = measure_with(&cfg, Path::new("v.mp4"), |name, args, limit| {
            invoked = true;
            assert_eq!(name, "syncnet-offset");
            assert_eq!(args.last().unwrap(), "v.mp4");
            assert_eq!(limit, 1800);
            Err(std::io::Error::from(std::io::ErrorKind::TimedOut).into())
        });
        assert!(invoked);
        assert!(measurements.is_empty());
        assert_eq!(sync_delay(&measurements), (2, "기본값"));
    }
    #[test]
    fn failure_and_skip_keep_original() {
        let video = Path::new("missing.mp4");
        let work = tempfile::tempdir().unwrap();
        assert!(measure_sync(&json!({"latentsync":{"dir":work.path()}}), video).is_empty());
        let info = early_skip(None).unwrap();
        assert!(info["skipped"].as_str().unwrap().contains("받아쓰기 실패"));
        let words = vec![json!({"word":"안녕하세요.","start":0.0,"end":0.7})];
        assert!(
            early_skip(Some(&words)).unwrap()["skipped"]
                .as_str()
                .unwrap()
                .contains("입술소리 없음")
        );
        assert!(
            open_events(&[(1.0, 1.2), (1.3, 1.5)], Some(&[Some(0.003), Some(0.004)])).is_empty()
        );
    }
}

pub fn silence_ranges(log: &str, total: f64, pad: f64, min_len: f64) -> Windows {
    let mut out = vec![];
    let mut start = None;
    let re = regex::Regex::new(r"silence_(start|end): ([\d.]+)").expect("static expression");
    for line in log.lines() {
        // The original checks start and end independently, including lines with both.
        for c in re.captures_iter(line) {
            let Ok(v) = c[2].parse::<f64>() else { continue };
            if &c[1] == "start" {
                start = Some(v)
            } else if let Some(s) = start.take() {
                let a = crate::round(s + pad, 2);
                let b = crate::round(v - pad, 2);
                if b - a >= min_len {
                    out.push((a, b));
                }
            }
        }
    }
    if let Some(s) = start
        && total - (s + pad) >= min_len
    {
        out.push((crate::round(s + pad, 2), crate::round(total, 2)));
    }
    out
}
fn onset(c: char) -> bool {
    ('가'..='힣').contains(&c) && [6, 7, 8, 17].contains(&((c as u32 - 0xac00) / 588))
}
pub fn sheet_times(words: &[Value], pauses: &[f64]) -> Vec<(f64, String)> {
    let mut out: Vec<_> = words
        .iter()
        .filter_map(|w| {
            let c = w["word"].as_str()?.trim().chars().next()?;
            onset(c).then(|| {
                (
                    crate::round(w["start"].as_f64().unwrap_or(0.0) + 0.02, 2),
                    "b".to_owned(),
                )
            })
        })
        .take(18 - pauses.len().min(6))
        .collect();
    out.extend(
        pauses
            .iter()
            .take(6)
            .map(|p| (crate::round(*p, 2), "p".to_owned())),
    );
    out.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
    out
}
pub fn merge_windows(win: &[(f64, f64)], merge: f64) -> Windows {
    let mut sorted = win.to_vec();
    sorted.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1)));
    let mut out: Windows = vec![];
    for (a, b) in sorted {
        if let Some(last) = out.last_mut()
            && a - last.1 < merge
        {
            last.1 = last.1.max(b);
            continue;
        }
        out.push((a, b));
    }
    out.into_iter()
        .map(|(a, b)| (crate::round(a, 2), crate::round(b, 2)))
        .collect()
}
pub fn bilabial_windows(words: &[Value], pre: f64, post: f64, merge: f64) -> Windows {
    let mut win = vec![];
    for w in words {
        let syl: Vec<_> = w["word"]
            .as_str()
            .unwrap_or("")
            .chars()
            .filter(|c| ('가'..='힣').contains(c))
            .collect();
        if syl.is_empty() {
            continue;
        }
        let start = w["start"].as_f64().unwrap_or(0.0);
        let end = w["end"].as_f64().unwrap_or(0.0);
        let d = (end - start) / syl.len() as f64;
        for (i, c) in syl.into_iter().enumerate() {
            let code = c as u32 - 0xac00;
            let s0 = start + i as f64 * d;
            if onset(c) {
                win.push(((s0 - pre).max(0.0), s0 + post));
            }
            if [16, 17, 18, 10, 11].contains(&(code % 28)) {
                win.push(((s0 + d - post).max(0.0), s0 + d + pre));
            }
        }
    }
    merge_windows(&win, merge)
}
pub fn open_events(events: &[(f64, f64)], apertures: Option<&[Option<f64>]>) -> Windows {
    match apertures {
        None => events.to_vec(),
        Some(aps) => events
            .iter()
            .zip(aps)
            .filter(|(_, ap)| ap.is_none_or(|a| a >= 0.012))
            .map(|(e, _)| *e)
            .collect(),
    }
}
pub fn clip_to_speech(win: &[(f64, f64)], silences: &[(f64, f64)]) -> Windows {
    win.iter()
        .filter_map(|&(mut a, mut b)| {
            for &(s, e) in silences {
                if s <= a && a <= e {
                    a = a.max(e - 0.04);
                }
                if s <= b && b <= e {
                    b = b.min(s + 0.04);
                }
            }
            (b - a >= 0.04).then(|| (crate::round(a, 2), crate::round(b, 2)))
        })
        .collect()
}
pub fn pause_mids(log: &str, total: f64) -> Vec<f64> {
    silence_ranges(log, total, 0.0, 0.3)
        .into_iter()
        .filter(|&(a, b)| a > 0.05 && b < total - 0.05)
        .map(|(a, b)| crate::round((a + b) / 2.0, 2))
        .collect()
}
pub fn sync_delay(measures: &[(f64, f64)]) -> (i32, &'static str) {
    let mut ok: Vec<_> = measures
        .iter()
        .filter(|(_, c)| *c >= 3.0)
        .map(|(o, _)| *o)
        .collect();
    ok.sort_by(f64::total_cmp);
    if ok.is_empty() {
        return (2, "기본값");
    }
    let med = if ok.len() % 2 == 1 {
        ok[ok.len() / 2]
    } else {
        (ok[ok.len() / 2 - 1] + ok[ok.len() / 2]) / 2.0
    };
    ((-med).round_ties_even().clamp(0.0, 5.0) as i32, "SyncNet")
}
pub fn delay_filter(frames: i32) -> String {
    format!(
        "tpad=start_duration={:.3}:start_mode=clone",
        f64::from(frames) / 25.0
    )
}
fn command_output(command: &mut Command) -> Result<Output> {
    let output = command.output()?;
    if !output.status.success() {
        bail!(
            "명령 실행 실패(코드 {}): {}",
            output.status,
            String::from_utf8_lossy(&output.stderr)
                .chars()
                .rev()
                .take(300)
                .collect::<String>()
                .chars()
                .rev()
                .collect::<String>()
        );
    }
    Ok(output)
}
fn changed(video: &Path, suffix: &str) -> PathBuf {
    PathBuf::from(video.to_string_lossy().replace(".mp4", suffix))
}
fn ls_dir(cfg: &Value) -> PathBuf {
    crate::settings_path(
        cfg["latentsync"]["dir"]
            .as_str()
            .unwrap_or("~/.local/share/latentsync-src"),
    )
}
pub fn measure_sync(cfg: &Value, video: &Path) -> Vec<(f64, f64)> {
    measure_with(cfg, video, crate::helper)
}
fn python_path(dir: &Path) -> PathBuf {
    if cfg!(windows) {
        dir.join("pyenv/Scripts/python.exe")
    } else {
        dir.join("pyenv/bin/python")
    }
}
fn measure_with(
    cfg: &Value,
    video: &Path,
    mut execute: impl FnMut(&str, &[String], u64) -> Result<Value>,
) -> Vec<(f64, f64)> {
    let d = ls_dir(cfg);
    let py = python_path(&d);
    let repo = d.join("repo");
    if !py.is_file()
        || !repo
            .join("checkpoints/auxiliary/syncnet_v2.model")
            .is_file()
    {
        eprintln!(
            "  [싱크] SyncNet 가중치가 없어 기본값을 쓴다 — README 「립싱크 보정」 설치 절차"
        );
        return vec![];
    }
    let args = vec![
        "--python".into(),
        py.to_string_lossy().into_owned(),
        "--repo".into(),
        repo.to_string_lossy().into_owned(),
        video.to_string_lossy().into_owned(),
    ];
    match execute("syncnet-offset", &args, 1800)
        .and_then(|v| Ok(serde_json::from_value::<Vec<(f64, f64)>>(v)?))
    {
        Ok(v) => v,
        Err(e) => {
            eprintln!("  [싱크] SyncNet 실패 — 기본값을 쓴다: {e}");
            vec![]
        }
    }
}
pub fn av_sync(
    cfg: &Value,
    video: &Path,
    ranges: &[(f64, f64)],
) -> Result<(PathBuf, Windows, Value)> {
    let measures = measure_sync(cfg, video);
    let (n, how) = sync_delay(&measures);
    let measures_json: Vec<_> = measures
        .iter()
        .map(|(offset, confidence)| json!([*offset as i64, confidence]))
        .collect();
    let info = json!({"delay_frames":n,"basis":how,"syncnet":measures_json});
    if n == 0 {
        return Ok((video.into(), ranges.to_vec(), info));
    }
    let out = changed(video, "-sync.mp4");
    command_output(&mut delay_command(video, n, &out))?;
    let d = f64::from(n) / 25.0;
    let total = crate::duration(&out)?;
    let mut ranges: Windows = ranges
        .iter()
        .map(|&(a, b)| {
            (
                if a != 0.0 { (a + d).min(total) } else { 0.0 },
                (b + d).min(total),
            )
        })
        .collect();
    if let Some(last) = ranges.last_mut() {
        last.1 = total;
    }
    Ok((out, ranges, info))
}
fn delay_command(video: &Path, n: i32, out: &Path) -> Command {
    let mut cmd = crate::tool("ffmpeg");
    cmd.args(["-v", "error", "-y", "-i"])
        .arg(video)
        .args([
            "-vf",
            &delay_filter(n),
            "-map",
            "0:v",
            "-map",
            "0:a",
            "-c:v",
            "libx264",
            "-crf",
            "18",
            "-preset",
            "medium",
            "-pix_fmt",
            "yuv420p",
            "-c:a",
            "copy",
            "-shortest",
        ])
        .arg(out);
    cmd
}
fn early_skip(words: Option<&[Value]>) -> Option<Value> {
    match words {
        None => Some(json!({"skipped":"받아쓰기 실패 — 창을 잴 수 없어 보정 없이 원본"})),
        Some(w) if bilabial_windows(w, 0.08, 0.10, 0.0).is_empty() => {
            Some(json!({"skipped":"입술소리 없음 — 보정할 창이 없어 원본"}))
        }
        _ => None,
    }
}
fn relipsync(cfg: &Value, video: &Path, work: &Path) -> Result<(PathBuf, Value)> {
    let words = crate::audio::word_times(video, work);
    if let Some(info) = early_skip(words.as_deref()) {
        return Ok((video.into(), info));
    }
    let words = words.expect("early_skip checked words");
    let events = bilabial_windows(&words, 0.08, 0.10, 0.0);
    let log = crate::tool("ffmpeg")
        .args(["-hide_banner", "-i"])
        .arg(video)
        .args(["-af", "silencedetect=n=-40dB:d=0.15", "-f", "null", "-"])
        .output()?;
    let events = clip_to_speech(
        &events,
        &silence_ranges(
            &String::from_utf8_lossy(&log.stderr),
            crate::duration(video)?,
            0.0,
            0.15,
        ),
    );
    if events.is_empty() {
        return Ok((
            video.into(),
            json!({"skipped":"입술소리 창이 모두 쉼 안 — 원본"}),
        ));
    }
    let aps = crate::helper(
        "splice-mouth",
        &[
            "apertures".into(),
            video.to_string_lossy().into_owned(),
            serde_json::to_string(&events)?,
        ],
        900,
    )
    .ok()
    .and_then(|v| serde_json::from_value::<Vec<Option<f64>>>(v).ok());
    let opened = open_events(&events, aps.as_deref());
    if opened.is_empty() {
        return Ok((
            video.into(),
            json!({"skipped":format!("HeyGen 이 입술소리 {}곳을 모두 이미 닫음 — 보정(추론) 생략",events.len()),"events":events.len()}),
        ));
    }
    let win = merge_windows(&opened, 0.1);
    let d = ls_dir(cfg);
    let py = python_path(&d);
    let repo = d.join("repo");
    let ckpt = repo.join("checkpoints/latentsync_unet.pt");
    if !py.is_file() || !ckpt.is_file() {
        bail!(
            "LatentSync 가 설치돼 있지 않다({}) — README 「립싱크 보정」 설치 절차",
            d.display()
        )
    }
    let wav = work.join("_relip16k.wav");
    command_output(
        crate::tool("ffmpeg")
            .args(["-v", "error", "-y", "-i"])
            .arg(video)
            .args(["-vn", "-ac", "1", "-ar", "16000"])
            .arg(&wav),
    )?;
    let raw = changed(video, "-relip-raw.mp4");
    let start = Instant::now();
    let result = (|| {
        command_output(
            crate::tool(py)
                .args([
                    "-I",
                    "-c",
                    "import runpy,sys; sys.path.insert(0,sys.argv.pop(1)); runpy.run_module('scripts.inference',run_name='__main__',alter_sys=True)",
                ])
                .arg(&repo)
                .args([
                    "--unet_config_path",
                    "configs/unet/stage2.yaml",
                    "--inference_ckpt_path",
                ])
                .arg(ckpt)
                .arg("--inference_steps")
                .arg(
                    cfg["latentsync"]["steps"]
                        .as_i64()
                        .unwrap_or(10)
                        .to_string(),
                )
                .arg("--guidance_scale")
                .arg(
                    cfg["latentsync"]
                        .get("guidance")
                        .map(Value::to_string)
                        .unwrap_or_else(|| "1.0".into()),
                )
                .arg("--video_path")
                .arg(video)
                .arg("--audio_path")
                .arg(&wav)
                .arg("--video_out_path")
                .arg(&raw)
                .current_dir(repo)
                .env("PYTORCH_ENABLE_MPS_FALLBACK", "1"),
        )?;
        let out = changed(video, "-relip.mp4");
        let spliced = crate::helper(
            "splice-mouth",
            &[
                video.to_string_lossy().into_owned(),
                raw.to_string_lossy().into_owned(),
                out.to_string_lossy().into_owned(),
                serde_json::to_string(&win)?,
            ],
            0,
        )?;
        let mut info = json!({"engine":"latentsync","sec":start.elapsed().as_secs_f64().round_ties_even() as u64,"events":events.len(),"open":opened.len(),"windows":win.len()});
        if let Some(obj) = spliced.as_object() {
            info.as_object_mut().expect("object").extend(obj.clone());
        }
        Ok((out, info))
    })();
    for path in [&wav, &raw] {
        if path.is_file() {
            std::fs::remove_file(path)?;
        }
    }
    result
}
pub fn try_relip(cfg: &Value, video: &Path, work: &Path) -> (PathBuf, Value) {
    match relipsync(cfg, video, work) {
        Ok(v) => v,
        Err(e) => (video.into(), json!({"error":format!("RuntimeError: {e}")})),
    }
}

pub fn cli(args: &[String]) -> Result<Value> {
    use std::io::{BufRead, BufReader, Write};
    use std::process::Stdio;
    let install = ls_dir(&crate::load_config()?);
    let mut python = python_path(&install);
    let mut repo = install.join("repo");
    let mut pos = vec![];
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--python" | "--repo" => {
                let value = args.get(i + 1).context("옵션 값 필요")?;
                if !Path::new(value).is_absolute() {
                    bail!(
                        "{}에는 신뢰하는 설치 위치의 절대 경로를 지정하세요",
                        args[i]
                    );
                }
                if args[i] == "--python" {
                    python = PathBuf::from(value)
                } else {
                    repo = PathBuf::from(value)
                }
                i += 2
            }
            "--help" | "-h" => {
                bail!(
                    "usage: meta-avatar syncnet-offset [--python PATH --repo PATH] VIDEO [START ...]"
                )
            }
            _ => {
                pos.push(args[i].clone());
                i += 1
            }
        }
    }
    let video = pos
        .first()
        .context("usage: meta-avatar syncnet-offset VIDEO [START ...]")?;
    let video = std::path::absolute(video)?;
    if !python.is_file() {
        bail!(
            "LatentSync Python 실행 파일이 없습니다: {}",
            python.display()
        );
    }
    #[cfg(windows)]
    if !python
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
    {
        bail!("LatentSync Python은 .exe 실행 파일이어야 합니다");
    }
    if !repo.is_dir() {
        bail!("LatentSync 저장소가 없습니다: {}", repo.display());
    }
    let repo = repo.canonicalize()?;
    for path in [
        "eval/syncnet.py",
        "eval/syncnet_detect.py",
        "checkpoints/auxiliary/syncnet_v2.model",
        "checkpoints/auxiliary/sfd_face.pth",
    ] {
        let file = repo.join(path);
        if !file.is_file() {
            bail!("LatentSync 구성 파일이 없습니다: {}", file.display());
        }
    }
    let dur = crate::duration(&video)?;
    let starts: Vec<f64> = if pos.len() > 1 {
        pos[1..]
            .iter()
            .map(|s| s.parse().context("시작 시각은 숫자여야 합니다"))
            .collect::<Result<_>>()?
    } else {
        let mid = (dur / 2.0 - 4.0).max(1.0);
        if mid == 1.0 {
            vec![1.0]
        } else {
            vec![1.0, mid]
        }
    };
    let bridge = crate::skill_dir().join("scripts/syncnet.py");
    let tmp = tempfile::Builder::new().prefix("syncnet-").tempdir()?;
    let mut child = crate::tool(python)
        .arg("-I")
        .arg(bridge)
        .arg(&repo)
        .arg(std::path::absolute(tmp.path())?)
        .current_dir(&repo)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()?;
    let mut input = child.stdin.take().context("SyncNet stdin")?;
    let mut output = BufReader::new(child.stdout.take().context("SyncNet stdout")?);
    let mut line = String::new();
    let result = (|| {
        output.read_line(&mut line)?;
        let _: Value = serde_json::from_str(&line).context("SyncNet 초기화 실패")?;
        let mut out = vec![];
        for (i, s) in starts.into_iter().enumerate() {
            let clip = tmp.path().join(format!("c{i}.mp4"));
            command_output(&mut clip_command(&video, s, &clip))?;
            let res = tmp.path().join(format!("d{i}"));
            writeln!(input, "{}", json!([0, i]))?;
            input.flush()?;
            line.clear();
            output.read_line(&mut line)?;
            let _: Value = serde_json::from_str(&line).context("SyncNet 얼굴 검출 실패")?;
            let crop = res.join("crop");
            if crop.is_dir() {
                let mut crops = std::fs::read_dir(crop)?
                    .map(|e| e.map(|e| e.path()))
                    .collect::<std::io::Result<Vec<_>>>()?;
                crops.sort();
                for (index, c) in crops.into_iter().enumerate() {
                    std::fs::rename(c, tmp.path().join(format!("e{i}-{index}.avi")))?;
                    writeln!(input, "{}", json!([1, i, index]))?;
                    input.flush()?;
                    line.clear();
                    output.read_line(&mut line)?;
                    let measure: Value =
                        serde_json::from_str(&line).context("SyncNet 측정 실패")?;
                    let (offset, confidence): (i64, f64) = serde_json::from_value(measure)?;
                    out.push(json!([offset, crate::round(confidence, 2)]));
                }
            }
        }
        Ok(Value::Array(out))
    })();
    drop(input);
    if result.is_err() {
        let _ = child.kill();
    }
    let status = child.wait()?;
    if !status.success() && result.is_ok() {
        bail!("SyncNet 모델 실행 실패({status})")
    }
    result
}
fn clip_command(video: &Path, start: f64, clip: &Path) -> Command {
    let mut cmd = crate::tool("ffmpeg");
    cmd.args(["-v", "error", "-y", "-ss"])
        .arg(crate::python_float(start))
        .args(["-t", "8", "-i"])
        .arg(video)
        .args([
            "-vf",
            "scale='if(gt(iw,ih),960,540)':-2",
            "-r",
            "25",
            "-c:v",
            "libx264",
            "-crf",
            "16",
            "-c:a",
            "aac",
        ])
        .arg(clip);
    cmd
}

#[cfg(test)]
mod differential {
    use super::*;
    use std::io::Write;
    #[test]
    #[ignore = "기준 커밋과 Python 필요"]
    fn legacy_numeric_contracts() {
        let mut cases = vec![];
        let mut actual = vec![];
        for n in 0..500 {
            let start = n as f64 * 0.037;
            let words = vec![
                json!({"word":if n%2==0{" 만남을 합쳐봅시다."}else{" 안녕하세요 PC 30"},"start":start,"end":start+1.33}),
            ];
            let win = vec![
                (start, start + 0.18),
                (start + 0.27, start + 0.44),
                (start + 0.8, start + 1.1),
            ];
            let sil = vec![(start + 0.1, start + 0.3), (start + 0.9, start + 1.4)];
            for merge in [0.0, 0.1] {
                cases.push(json!({"op":"bilabial_windows","args":[words,0.08,0.10,merge]}));
                actual.push(json!(bilabial_windows(&words, 0.08, 0.10, merge)));
                cases.push(json!({"op":"merge_windows","args":[win,merge]}));
                actual.push(json!(merge_windows(&win, merge)));
            }
            cases.push(json!({"op":"clip_to_speech","args":[win,sil]}));
            actual.push(json!(clip_to_speech(&win, &sil)));
            cases.push(json!({"op":"sheet_times","args":[words,[start+0.5,start+1.5]]}));
            actual.push(json!(sheet_times(&words, &[start + 0.5, start + 1.5])));
            let measures = vec![
                (-(n % 12) as f64, 6.0),
                (-((n + 1) % 7) as f64, 2.9),
                (-((n + 2) % 9) as f64, 3.0),
            ];
            cases.push(json!({"op":"sync_delay","args":[measures]}));
            actual.push(json!(sync_delay(&measures)));
        }
        let source=Command::new("git").args(["show","1012242f6c0539f4412c6d966c0ad887ed261c22:skills/meta-avatar/scripts/meta_avatar.py"]).output().unwrap();
        assert!(source.status.success());
        let dir = tempfile::tempdir().unwrap();
        let old = dir.path().join("legacy.py");
        std::fs::write(&old, source.stdout).unwrap();
        let script = "import importlib.util,json,sys;s=importlib.util.spec_from_file_location('legacy',sys.argv[1]);m=importlib.util.module_from_spec(s);s.loader.exec_module(m);c=json.load(sys.stdin);print(json.dumps([getattr(m,x['op'])(*x['args']) for x in c],ensure_ascii=False))";
        let mut child = Command::new("python3")
            .args(["-B", "-c", script])
            .arg(old)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let mut input = child.stdin.take().unwrap();
        let body = serde_json::to_vec(&cases).unwrap();
        let writer = std::thread::spawn(move || {
            input.write_all(&body).unwrap();
        });
        let output = child.wait_with_output().unwrap();
        writer.join().unwrap();
        assert!(output.status.success());
        let expected: Vec<Value> = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(expected.len(), 3500);
        for (i, (a, b)) in actual.iter().zip(expected.iter()).enumerate() {
            assert_eq!(a, b, "차등 입력 {i} {}", cases[i]);
        }
    }
}

#[cfg(test)]
mod process_contracts {
    use super::*;
    #[test]
    #[ignore = "기준 커밋과 Python 필요"]
    fn legacy_ffmpeg_argument_arrays() {
        let source=Command::new("git").args(["show","1012242f6c0539f4412c6d966c0ad887ed261c22:skills/meta-avatar/scripts/meta_avatar.py"]).output().unwrap();
        let offset=Command::new("git").args(["show","1012242f6c0539f4412c6d966c0ad887ed261c22:skills/meta-avatar/scripts/syncnet_offset.py"]).output().unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let old = tmp.path().join("old.py");
        let sync = tmp.path().join("sync.py");
        std::fs::write(&old, source.stdout).unwrap();
        std::fs::write(&sync, offset.stdout).unwrap();
        let script = r#"import importlib.util,json,sys,types,contextlib,io
from unittest.mock import patch,MagicMock
s=importlib.util.spec_from_file_location('old',sys.argv[1]);m=importlib.util.module_from_spec(s);s.loader.exec_module(m)
calls=[]
with patch.object(m,'run',side_effect=lambda cmd: calls.append(cmd)):
 for n in range(6):m.delay_video('video.mp4',n,'out.mp4')
for name,cls in [('eval.syncnet','SyncNetEval'),('eval.syncnet_detect','SyncNetDetector')]:
 module=types.ModuleType(name);setattr(module,cls,MagicMock());sys.modules[name]=module
s=importlib.util.spec_from_file_location('offset',sys.argv[2]);m=importlib.util.module_from_spec(s);s.loader.exec_module(m)
def run(cmd,**kw):
 if cmd[0]=='ffprobe':return types.SimpleNamespace(stdout='20.0')
 calls.append(cmd)
with patch.object(m.subprocess,'run',side_effect=run),patch.object(m.tempfile,'mkdtemp',return_value='TMP'),patch.object(m.shutil,'rmtree'),contextlib.redirect_stdout(io.StringIO()):
 for start in ['0.0','0.0005','1.0','3.125','9.99999','1e-08','1e+16']:
  sys.argv=['sync.py','video.mp4',start];m.main()
print(json.dumps(calls))"#;
        let output = Command::new("python3")
            .args(["-B", "-c", script])
            .arg(old)
            .arg(sync)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let expected: Vec<Vec<String>> = serde_json::from_slice(&output.stdout).unwrap();
        let mut actual = vec![];
        for n in 0..6 {
            let cmd = delay_command(Path::new("video.mp4"), n, Path::new("out.mp4"));
            actual.push(
                std::iter::once("ffmpeg".into())
                    .chain(cmd.get_args().map(|v| v.to_string_lossy().into_owned()))
                    .collect::<Vec<String>>(),
            );
        }
        for start in [0.0, 0.0005, 1.0, 3.125, 9.99999, 1e-8, 1e16] {
            let cmd = clip_command(Path::new("video.mp4"), start, Path::new("TMP/c0.mp4"));
            actual.push(
                std::iter::once("ffmpeg".into())
                    .chain(cmd.get_args().map(|v| v.to_string_lossy().into_owned()))
                    .collect::<Vec<String>>(),
            );
        }
        assert_eq!(actual, expected);
    }
    #[test]
    #[ignore = "Python 모델 대역 필요"]
    fn model_bridge_only_emits_numeric_json() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::create_dir(tmp.path().join("eval")).unwrap();
        std::fs::write(tmp.path().join("eval/__init__.py"), "").unwrap();
        std::fs::write(tmp.path().join("eval/syncnet.py"),"class SyncNetEval:\n def __init__(self,device):print('model log')\n def loadParameters(self,path):print('load log')\n def evaluate(self,video_path,temp_dir):return -2,0,5.255\n").unwrap();
        std::fs::write(tmp.path().join("eval/syncnet_detect.py"),"class SyncNetDetector:\n def __init__(self,device,detect_results_dir):print('detect init')\n def __call__(self,video_path,min_track):print('detect log')\n").unwrap();
        use std::io::Write;
        let mut child = Command::new("python3")
            .arg("-I")
            .arg(crate::skill_dir().join("scripts/syncnet.py"))
            .arg(tmp.path())
            .arg(tmp.path())
            .current_dir(crate::skill_dir())
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(b"[0,0]\n[1,0,0]\n")
            .unwrap();
        let result = child.wait_with_output().unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        let output = String::from_utf8(result.stdout).unwrap();
        let rows: Vec<Value> = output
            .lines()
            .map(|s| serde_json::from_str(s).unwrap())
            .collect();
        assert_eq!(rows, vec![json!([1]), json!([]), json!([-2, 5.255])]);
        assert!(String::from_utf8_lossy(&result.stderr).contains("model log"));
    }
}
