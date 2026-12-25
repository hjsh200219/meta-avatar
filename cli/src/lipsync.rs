use anyhow::{Context, Result, bail};
use serde_json::{Value, json};
use std::{
    fs,
    io::{Read, Seek, SeekFrom, Write},
    path::Path,
    process::{Command, Stdio},
};

pub type Points = Vec<[f64; 3]>;
pub const FPS: f64 = 25.0;
pub const CLOSED: f64 = 0.012;

#[cfg(test)]
mod tests {
    use super::*;
    fn pattern() -> Vec<f64> {
        (0..200)
            .map(|i| {
                if i % 38 < 25 {
                    1000.0 + 300.0 * (i as f64).sin()
                } else {
                    5.0
                }
            })
            .collect()
    }
    #[test]
    fn good_sync_passes() {
        let r = pattern();
        let a: Vec<_> = r
            .iter()
            .enumerate()
            .map(|(i, r)| {
                if *r > 100.0 {
                    0.06 + 0.02 * (i as f64).sin()
                } else {
                    0.005
                }
            })
            .collect();
        assert_eq!(judge(&a, &r)["pass"], true);
    }
    #[test]
    fn mouth_open_warns() {
        let r = pattern();
        let a: Vec<_> = r
            .iter()
            .map(|r| if *r > 100.0 { 0.02 } else { 0.06 })
            .collect();
        let v = judge(&a, &r);
        assert_eq!(v["pass"], true);
        assert!(v["warn"].as_str().unwrap().contains("쉬는 동안"));
    }
    #[test]
    fn side_face_fails() {
        let mut a = vec![f64::NAN; 200];
        a[..100].fill(0.05);
        let v = judge(&a, &pattern());
        assert_eq!(v["pass"], false);
        assert!(v["reason"].as_str().unwrap().contains("측면"));
    }
    #[test]
    fn counts_closed() {
        let v = summarize(&[
            json!({"kind":"p","aperture":0.002}),
            json!({"kind":"p","aperture":0.04}),
            json!({"kind":"b","aperture":0.001}),
            json!({"kind":"b","aperture":null}),
            json!({"kind":"b","aperture":0.03}),
        ]);
        assert_eq!(
            (
                v["pause_closed"].as_u64(),
                v["pause_total"].as_u64(),
                v["bilabial_closed"].as_u64(),
                v["bilabial_total"].as_u64()
            ),
            (Some(1), Some(2), Some(1), Some(3))
        );
    }
    #[test]
    fn frontal_and_side() {
        let mut p = vec![[0.5, 0.5, 0.0]; 300];
        p[33][0] = 0.3;
        p[263][0] = 0.7;
        assert!(is_frontal(&p));
        p[1][0] = 0.35;
        assert!(!is_frontal(&p));
    }
    #[test]
    fn corr_reference_only() {
        let v = judge(&[0.03; 200], &pattern());
        assert!(!v["warn"].as_str().unwrap().contains("따라가지 않음"));
    }
    #[test]
    fn model_boundary_contains_only_numbers() {
        fn numeric(value: &Value) -> bool {
            match value {
                Value::Number(_) => true,
                Value::Array(values) => values.iter().all(numeric),
                _ => false,
            }
        }
        for request in [
            json!({"op":0,"raw":"input.rgb","model":"model.task","width":360,"height":640}),
            json!({"op":1,"raw":"input.rgb","out":"cell.rgb","width":360,"height":640,"crop":null,"label":"PAUSE 1.2s OPEN","closed":false}),
            json!({"op":2,"raw":"grid.rgb","out":"sheet.jpg","width":1200,"height":140}),
            json!({"op":3,"out":"decoded.rgb","images":["frame.png"]}),
        ] {
            let (paths, payload) = bridge_payload(&request).unwrap();
            assert_eq!(paths.len(), 2);
            assert!(numeric(&payload), "{payload}");
        }
    }
}

pub fn is_frontal(p: &[[f64; 3]]) -> bool {
    let lo = p[33][0].min(p[263][0]);
    let hi = p[33][0].max(p[263][0]);
    (lo + (hi - lo) * 0.3..=lo + (hi - lo) * 0.7).contains(&p[1][0])
}
pub fn aperture(p: &[[f64; 3]]) -> f64 {
    let fl = (p[152][1] - p[10][1]).abs();
    (p[14][1] - p[13][1]).abs() / if fl == 0.0 { 1.0 } else { fl }
}
fn smooth(x: &[f64]) -> Vec<f64> {
    let n = x.len().max(5);
    let start = (x.len().min(5) - 1) / 2;
    (0..n)
        .map(|j| {
            let c = j + start;
            (0..5)
                .filter_map(|k| c.checked_sub(k).and_then(|i| x.get(i)))
                .sum::<f64>()
                / 5.0
        })
        .collect()
}
fn mean(x: &[f64]) -> f64 {
    x.iter().sum::<f64>() / x.len() as f64
}
pub fn judge(ap: &[f64], rms: &[f64]) -> Value {
    let n = ap.len().min(rms.len());
    let ap = &ap[..n];
    let rms = &rms[..n];
    let good: Vec<_> = ap.iter().copied().filter(|x| !x.is_nan()).collect();
    let det = if n == 0 {
        0.0
    } else {
        good.len() as f64 / n as f64
    };
    let mut res = json!({"detect":crate::round(det,2),"ratio":null,"corr":null,"pass":false,"reason":"","warn":""});
    if det < 0.8 {
        res["reason"] = json!(format!(
            "정면 얼굴 {:.0}% — 측면·가림(정면 아바타로 바꾼다)",
            det * 100.0
        ));
        return res;
    }
    let avg = mean(&good);
    let a = smooth(
        &ap.iter()
            .map(|x| if x.is_nan() { avg } else { *x })
            .collect::<Vec<_>>(),
    );
    let r = smooth(rms);
    let mut sorted = r.clone();
    sorted.sort_by(f64::total_cmp);
    let index = 0.95 * (sorted.len() - 1) as f64;
    let lo = index.floor() as usize;
    let hi = index.ceil() as usize;
    let threshold = 0.25 * (sorted[lo] + (sorted[hi] - sorted[lo]) * (index - lo as f64));
    let am = mean(&a);
    let rm = mean(&r);
    let av = a.iter().map(|x| (x - am).powi(2)).sum::<f64>();
    let rv = r.iter().map(|x| (x - rm).powi(2)).sum::<f64>();
    let corr = if av > 0.0 && rv > 0.0 {
        a.iter()
            .zip(&r)
            .map(|(x, y)| (x - am) * (y - rm))
            .sum::<f64>()
            / (av * rv).sqrt()
    } else {
        0.0
    };
    let speech: Vec<_> = a
        .iter()
        .zip(&r)
        .filter(|(_, r)| **r > threshold)
        .map(|(a, _)| *a)
        .collect();
    let quiet: Vec<_> = a
        .iter()
        .zip(&r)
        .filter(|(_, r)| **r <= threshold)
        .map(|(a, _)| *a)
        .collect();
    let ratio = if quiet.len() >= 5 {
        Some(mean(&speech) / mean(&quiet).max(1e-6))
    } else {
        None
    };
    res["corr"] = json!(crate::round(corr, 2));
    res["ratio"] = json!(ratio.map(|r| crate::round(r, 2)));
    let mut warns = Vec::new();
    if let Some(r) = ratio
        && r < 1.1
    {
        warns.push(format!("쉬는 동안 입이 닫히지 않음(말/쉼 {r:.2} < 1.1)"));
    }
    if corr < 0.1 {
        warns.push(format!(
            "입 벌림–소리 상관 낮음(참고값 {corr:.2} — 시차는 SyncNet 으로 따로 잰다)"
        ));
    }
    res["pass"] = json!(true);
    res["warn"] = json!(warns.join(" · "));
    res
}
pub fn summarize(cells: &[Value]) -> Value {
    let count = |kind: &str| {
        let c: Vec<_> = cells.iter().filter(|c| c["kind"] == kind).collect();
        (
            c.iter()
                .filter(|c| c["aperture"].as_f64().is_some_and(|a| a < CLOSED))
                .count(),
            c.len(),
        )
    };
    let (pc, pt) = count("p");
    let (bc, bt) = count("b");
    json!({"pause_closed":pc,"pause_total":pt,"bilabial_closed":bc,"bilabial_total":bt,"text":format!("쉼 닫힘 {pc}/{pt} · ㅁ·ㅂ·ㅍ 닫힘 {bc}/{bt}")})
}
pub fn output(cmd: &mut Command) -> Result<Vec<u8>> {
    let r = cmd.output()?;
    if !r.status.success() {
        bail!("{}", String::from_utf8_lossy(&r.stderr));
    }
    Ok(r.stdout)
}
pub fn dimensions(path: &Path) -> Result<(usize, usize)> {
    let b = output(
        crate::tool("ffprobe")
            .args([
                "-v",
                "error",
                "-select_streams",
                "v:0",
                "-show_entries",
                "stream=width,height",
                "-of",
                "csv=p=0",
            ])
            .arg(path),
    )?;
    let s = String::from_utf8(b)?;
    let mut p = s.trim().split(',');
    Ok((
        p.next().context("width")?.parse()?,
        p.next().context("height")?.parse()?,
    ))
}
fn bridge_payload(request: &Value) -> Result<(Vec<String>, Value)> {
    // Paths stay in argv. The model boundary accepts only numeric JSON arrays.
    let text = |key: &str| -> Result<String> {
        Ok(request[key].as_str().context("bridge path")?.to_owned())
    };
    let (paths, numbers) = match request["op"].as_u64().context("bridge operation")? {
        0 => (
            vec![text("raw")?, text("model")?],
            json!([0, request["width"], request["height"]]),
        ),
        1 => {
            let label: Vec<_> = request["label"]
                .as_str()
                .context("cell label")?
                .chars()
                .map(u32::from)
                .collect();
            let color = if request["closed"] == true {
                [90, 220, 90]
            } else {
                [255, 120, 120]
            };
            (
                vec![text("raw")?, text("out")?],
                json!([
                    1,
                    request["width"],
                    request["height"],
                    request["crop"].as_array().cloned().unwrap_or_default(),
                    label,
                    [200, 140],
                    [0, 0, 200, 22],
                    [0, 0, 0],
                    color,
                    [4, 16],
                    0,
                    0.45,
                    1,
                    16
                ]),
            )
        }
        2 => (
            vec![text("raw")?, text("out")?],
            json!([2, request["width"], request["height"]]),
        ),
        3 => {
            let mut paths = vec![text("out")?];
            for path in request["images"].as_array().context("image paths")? {
                paths.push(path.as_str().context("image path")?.to_owned());
            }
            (paths, json!([3]))
        }
        _ => bail!("unknown bridge operation"),
    };
    Ok((paths, numbers))
}
fn bridge(request: &Value) -> Result<Value> {
    let (paths, numbers) = bridge_payload(request)?;
    let paths = paths
        .iter()
        .map(std::path::absolute)
        .collect::<std::io::Result<Vec<_>>>()?;
    let mut child = crate::tool("uv")
        .env_remove("UV_WORKING_DIRECTORY")
        .env_remove("UV_PROJECT")
        .env_remove("UV_CONFIG_FILE")
        .env_remove("VIRTUAL_ENV")
        .args([
            "run",
            "-q",
            "--no-project",
            "--no-config",
            "--no-env-file",
            "--isolated",
            "--python",
            "3.12",
            "--with",
            "mediapipe==1.5.0",
            "--with",
            "numpy==2.5.5",
            "--with",
            "opencv-python-headless==5.1.0.95",
            "python",
            "-I",
        ])
        .arg(crate::skill_dir().join("scripts/landmarks.py"))
        .args(paths)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    serde_json::to_writer(child.stdin.take().context("bridge stdin")?, &numbers)?;
    let r = child.wait_with_output()?;
    if !r.status.success() {
        bail!(
            "MediaPipe 실행 실패: {}",
            String::from_utf8_lossy(&r.stderr)
        );
    }
    serde_json::from_slice(&r.stdout).context("MediaPipe JSON")
}
pub fn landmarks(raw: &Path, w: usize, h: usize) -> Result<Vec<Option<Points>>> {
    let model = crate::home().join(".cache/meta-avatar/face_landmarker.task");
    if !model.is_file() {
        fs::create_dir_all(model.parent().unwrap())?;
        crate::api::download(
            "https://storage.googleapis.com/mediapipe-models/face_landmarker/face_landmarker/float16/1/face_landmarker.task",
            &model,
        )?;
    }
    let v = bridge(&json!({"op":0,"raw":raw,"width":w,"height":h,"model":model}))?;
    let points: Vec<Points> = serde_json::from_value(v)?;
    Ok(points
        .into_iter()
        .map(|p| if p.is_empty() { None } else { Some(p) })
        .collect())
}
fn check(path: &Path, ranges: &[(f64, f64)]) -> Result<Value> {
    let mut result = Vec::new();
    for &(t0, t1) in ranges {
        let (w, h) = dimensions(path)?;
        let dw = if w <= h { 360 } else { 640 };
        let dh = ((h as f64 * dw as f64 / w as f64 / 2.0).round_ties_even() * 2.0) as usize;
        let raw = output(
            crate::tool("ffmpeg")
                .args([
                    "-v",
                    "error",
                    "-ss",
                    &crate::python_float(t0),
                    "-t",
                    &crate::python_float(t1 - t0),
                    "-i",
                ])
                .arg(path)
                .args([
                    "-vf",
                    &format!("fps=25,scale={dw}:{dh}"),
                    "-pix_fmt",
                    "rgb24",
                    "-f",
                    "rawvideo",
                    "-",
                ]),
        )?;
        let mut temp = tempfile::NamedTempFile::new()?;
        temp.write_all(&raw)?;
        let pts = landmarks(temp.path(), dw, dh)?;
        let ap: Vec<_> = pts
            .iter()
            .map(|p| {
                p.as_ref()
                    .filter(|p| is_frontal(p))
                    .map_or(f64::NAN, |p| aperture(p))
            })
            .collect();
        let audio = output(
            crate::tool("ffmpeg")
                .args([
                    "-v",
                    "error",
                    "-ss",
                    &crate::python_float(t0),
                    "-t",
                    &crate::python_float(t1 - t0),
                    "-i",
                ])
                .arg(path)
                .args(["-ac", "1", "-ar", "16000", "-f", "s16le", "-"]),
        )?;
        let rms: Vec<_> = audio
            .as_chunks::<1280>()
            .0
            .iter()
            .map(|frame| {
                (frame
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|s| f64::from(i16::from_le_bytes([s[0], s[1]])).powi(2))
                    .sum::<f64>()
                    / 640.0)
                    .sqrt()
            })
            .collect();
        let mut r = judge(&ap, &rms);
        r["range"] = json!([t0, t1]);
        result.push(r);
    }
    Ok(json!(result))
}
fn face(path: &Path) -> Result<Value> {
    let temp = tempfile::NamedTempFile::new()?;
    let sizes = bridge(&json!({"op":3,"images":[path],"out":temp.path()}))?;
    let Some(w) = sizes[0][0].as_u64() else {
        return Ok(json!({"face":false,"reason":"그림을 읽지 못함"}));
    };
    let h = sizes[0][1].as_u64().context("image height")?;
    let pts = landmarks(temp.path(), w as usize, h as usize)?;
    Ok(match pts.first().and_then(Option::as_ref) {
        None => json!({"face":false,"reason":"얼굴 없음"}),
        Some(p) => {
            let front = is_frontal(p);
            json!({"face":front,"reason":if front{""}else{"측면 얼굴"}})
        }
    })
}
fn sheet(path: &Path, out: &Path, items: &[(String, f64)]) -> Result<Value> {
    if items.is_empty() {
        bail!("입 모양 시트 항목이 비었다");
    }
    let raw = tempfile::NamedTempFile::new()?;
    let work = tempfile::tempdir()?;
    let mut images = Vec::new();
    for (_, t) in items {
        for dt in [-1.0 / FPS, 0.0, 1.0 / FPS] {
            let bytes = output(
                crate::tool("ffmpeg")
                    .args([
                        "-v",
                        "error",
                        "-ss",
                        &format!("{:.3}", (t + dt).max(0.0)),
                        "-i",
                    ])
                    .arg(path)
                    .args(["-frames:v", "1", "-f", "image2pipe", "-vcodec", "png", "-"]),
            )?;
            let png = work.path().join(format!("frame{}.png", images.len()));
            fs::write(&png, bytes)?;
            images.push(png);
        }
    }
    let sizes = bridge(&json!({"op":3,"images":images,"out":raw.path()}))?;
    let w = sizes[0][0].as_u64().context("image width")? as usize;
    let h = sizes[0][1].as_u64().context("image height")? as usize;
    if !sizes
        .as_array()
        .is_some_and(|s| s.len() == images.len() && s.iter().all(|v| v == &sizes[0]))
    {
        bail!("입 모양 시트 프레임을 읽지 못했거나 크기가 다릅니다");
    }
    let pts = landmarks(raw.path(), w, h)?;
    if pts.len() != images.len() {
        bail!("입 모양 시트 프레임 수가 일치하지 않습니다");
    }
    let frame_size = w * h * 3;
    let mut all = fs::File::open(raw.path())?;
    let mut cells = Vec::new();
    let mut info = Vec::new();
    for (i, (kind, t)) in items.iter().enumerate() {
        let mut best = i * 3;
        let mut ap = pts[best].as_ref().map(|p| aperture(p));
        for (j, point) in pts.iter().enumerate().take(i * 3 + 3).skip(i * 3 + 1) {
            let a = point.as_ref().map(|p| aperture(p));
            if a.is_some_and(|a| ap.is_none_or(|b| a < b)) {
                best = j;
                ap = a;
            }
        }
        let crop = pts[best].as_ref().map(|p| {
            let x0 = p[61][0] * w as f64;
            let x1 = p[291][0] * w as f64;
            let pad = (x1 - x0) * 0.35;
            [
                (x0 - pad).max(0.0) as usize,
                (p[2][1] * h as f64).max(0.0) as usize,
                (x1 + pad).min(w as f64) as usize,
                (p[152][1] * h as f64).min(h as f64) as usize,
            ]
        });
        let source = work.path().join(format!("source{i}"));
        let cell = work.path().join(format!("cell{i}"));
        all.seek(SeekFrom::Start((best * frame_size) as u64))?;
        let mut frame = vec![0; frame_size];
        all.read_exact(&mut frame)?;
        fs::write(&source, frame)?;
        let closed = ap.is_some_and(|a| a < CLOSED);
        let label = format!(
            "{} {t:.1}s {}",
            if kind == "p" { "PAUSE" } else { "M/B/P" },
            if closed { "CLOSED" } else { "OPEN" }
        );
        bridge(
            &json!({"op":1,"raw":source,"out":cell,"width":w,"height":h,"crop":crop,"label":label,"closed":closed}),
        )?;
        cells.push(fs::read(cell)?);
        info.push(json!({"kind":kind,"t":t,"aperture":ap.map(|a|crate::round(a,4))}));
    }
    while cells.len() % 6 != 0 {
        cells.push(vec![255; 200 * 140 * 3]);
    }
    let rows = cells.len() / 6;
    let mut grid = Vec::with_capacity(rows * 1200 * 140 * 3);
    for row in cells.chunks(6) {
        for y in 0..140 {
            for c in row {
                grid.extend_from_slice(&c[y * 200 * 3..(y + 1) * 200 * 3]);
            }
        }
    }
    let image = work.path().join("grid");
    fs::write(&image, &grid)?;
    bridge(&json!({"op":2,"raw":image,"width":1200,"height":rows*140,"out":out}))?;
    let mut summary = summarize(&info);
    summary["cells"] = json!(info);
    Ok(summary)
}
pub fn cli(args: &[String]) -> Result<Value> {
    match args.first().map(String::as_str) {
        Some("face") if args.len() == 2 => face(&std::path::absolute(&args[1])?),
        Some("sheet") if args.len() >= 3 => {
            let items = args[3..]
                .iter()
                .map(|s| {
                    let (k, t) = s.split_once(':').unwrap_or(("b", s));
                    Ok((k.to_string(), t.parse()?))
                })
                .collect::<Result<Vec<_>>>()?;
            sheet(
                &std::path::absolute(&args[1])?,
                &std::path::absolute(&args[2])?,
                &items,
            )
        }
        _ => {
            let args = if args.first().is_some_and(|a| a == "check") {
                &args[1..]
            } else {
                args
            };
            if args.is_empty() {
                bail!(
                    "usage: lipsync-check check VIDEO START-END ... | face IMAGE | sheet VIDEO OUT ITEMS..."
                );
            }
            let ranges = args[1..]
                .iter()
                .map(|s| {
                    let (a, b) = s.split_once('-').context("START-END")?;
                    Ok((a.parse()?, b.parse()?))
                })
                .collect::<Result<Vec<_>>>()?;
            check(&std::path::absolute(&args[0])?, &ranges)
        }
    }
}

#[cfg(test)]
#[path = "lipsync/differential.rs"]
mod differential;
