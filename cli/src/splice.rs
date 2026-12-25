#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn edges_half_inside_full() {
        assert_eq!(
            &frame_alpha(20, &[(0.2, 0.4)], 25.0)[4..11],
            &[0.0, 0.5, 1.0, 1.0, 1.0, 0.5, 0.0]
        );
    }
    #[test]
    fn short_window_full() {
        assert_eq!(
            &frame_alpha(10, &[(0.2, 0.28)], 25.0)[4..8],
            &[0.0, 1.0, 1.0, 0.0]
        );
    }
    #[test]
    fn mask_geometry() {
        assert_eq!(mask(50, 120, 50.0, 120.0, 100.0), 1.0);
        assert_eq!(mask(50, 10, 50.0, 120.0, 100.0), 0.0);
        assert_eq!(mask(2, 120, 50.0, 120.0, 100.0), 0.0);
        assert!(mask(78, 120, 50.0, 120.0, 100.0) > 0.0 && mask(78, 120, 50.0, 120.0, 100.0) < 1.0);
    }
    #[test]
    fn global_shift_removed() {
        let a: Vec<_> = (0..1200).map(|x| 20.0 + (x % 211) as f32).collect();
        let b: Vec<_> = a.iter().map(|x| x * 0.96 - 3.0).collect();
        let (g, o) = fit(&b, &a);
        assert!(
            a.iter()
                .zip(b)
                .all(|(x, y)| (g * f64::from(y) + o - f64::from(*x)).abs() < 0.5)
        );
    }
}

use crate::lipsync::{Points, output};
use anyhow::{Context, Result, bail};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    io::{Read, Write},
    path::Path,
    process::{Child, ChildStdout, Stdio},
};

type Geometry = BTreeMap<usize, [f64; 4]>;

pub fn frame_alpha(n: usize, windows: &[(f64, f64)], fps: f64) -> Vec<f32> {
    let mut a = vec![0.0; n];
    for &(s, e) in windows {
        let i0 = frame_index(s, fps);
        let i1 = frame_index(e, fps).min(n);
        if i1 <= i0 {
            continue;
        }
        a[i0..i1].fill(1.0);
        if i1 - i0 >= 3 {
            a[i0] = 0.5;
            a[i1 - 1] = 0.5;
        }
    }
    a
}
fn frame_index(t: f64, fps: f64) -> usize {
    (t * fps - 1e-6).ceil().max(0.0) as usize
}
fn distance(x: usize, y: usize, cx: f32, cy: f32, fl: f64) -> f32 {
    (((x as f32 - cx) / ((0.30 * fl) as f32)).powi(2)
        + ((y as f32 - cy) / ((0.19 * fl) as f32)).powi(2))
    .sqrt()
}
pub fn mask(x: usize, y: usize, cx: f32, cy: f32, fl: f64) -> f32 {
    ((1.25 - distance(x, y, cx, cy, fl)) / 0.5).clamp(0.0, 1.0)
}
pub fn fit(x: &[f32], y: &[f32]) -> (f64, f64) {
    if x.len() < 10 {
        return (1.0, 0.0);
    }
    let n = x.len() as f64;
    let xm = x.iter().map(|x| f64::from(*x)).sum::<f64>() / n;
    let ym = y.iter().map(|y| f64::from(*y)).sum::<f64>() / n;
    let var = x.iter().map(|x| (f64::from(*x) - xm).powi(2)).sum::<f64>();
    if (var / n).sqrt() <= 1e-3 {
        return (1.0, 0.0);
    }
    let cov = x
        .iter()
        .zip(y)
        .map(|(x, y)| (f64::from(*x) - xm) * (f64::from(*y) - ym))
        .sum::<f64>();
    let g = cov / var;
    (g, ym - g * xm)
}
fn probe(path: &Path) -> Result<(usize, usize, f64, String)> {
    let raw = output(
        crate::tool("ffprobe")
            .args([
                "-v",
                "error",
                "-select_streams",
                "v:0",
                "-show_entries",
                "stream=width,height,r_frame_rate,color_space",
                "-of",
                "json",
            ])
            .arg(path),
    )?;
    let value: Value = serde_json::from_slice(&raw)?;
    let s = &value["streams"][0];
    let (num, den) = s["r_frame_rate"]
        .as_str()
        .context("frame rate")?
        .split_once('/')
        .context("frame rate ratio")?;
    Ok((
        s["width"].as_u64().context("width")? as usize,
        s["height"].as_u64().context("height")? as usize,
        num.parse::<f64>()? / den.parse::<f64>()?,
        s["color_space"]
            .as_str()
            .filter(|s| !s.is_empty())
            .unwrap_or("bt709")
            .into(),
    ))
}
fn count_frames(path: &Path) -> Result<usize> {
    let r = output(
        crate::tool("ffprobe")
            .args([
                "-v",
                "error",
                "-count_packets",
                "-select_streams",
                "v:0",
                "-show_entries",
                "stream=nb_read_packets",
                "-of",
                "csv=p=0",
            ])
            .arg(path),
    )?;
    Ok(String::from_utf8(r)?
        .trim()
        .split(',')
        .next()
        .context("packets")?
        .parse()?)
}
struct Reader {
    child: Child,
    stdout: Option<ChildStdout>,
}
impl Reader {
    fn new(path: &Path, w: usize, h: usize, fps: f64, format: &str) -> Result<Self> {
        let mut child = crate::tool("ffmpeg")
            .args(["-v", "error", "-i"])
            .arg(path)
            .args([
                "-vf",
                &format!("fps={},scale={w}:{h}", crate::python_float(fps)),
                "-pix_fmt",
                format,
                "-f",
                "rawvideo",
                "-",
            ])
            .stdout(Stdio::piped())
            .spawn()?;
        let stdout = child.stdout.take();
        Ok(Self { child, stdout })
    }
    fn frame(&mut self, size: usize) -> Result<Option<Vec<u8>>> {
        let mut frame = vec![0; size];
        match self
            .stdout
            .as_mut()
            .context("reader closed")?
            .read_exact(&mut frame)
        {
            Ok(()) => Ok(Some(frame)),
            Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => Ok(None),
            Err(e) => Err(e.into()),
        }
    }
    fn finish(&mut self) -> Result<()> {
        drop(self.stdout.take());
        let status = self.child.wait()?;
        if !status.success() {
            bail!("ffmpeg 읽기 실패({status})");
        }
        Ok(())
    }
}
impl Drop for Reader {
    fn drop(&mut self) {
        drop(self.stdout.take());
        if self.child.try_wait().ok().flatten().is_none() {
            let _ = self.child.kill();
        }
        let _ = self.child.wait();
    }
}
fn geometry(original: &Path, alpha: &[f32], w: usize, h: usize, fps: f64) -> Result<Geometry> {
    let dh = ((h as f64 * 360.0 / w as f64 / 2.0).round_ties_even() * 2.0) as usize;
    let mut reader = Reader::new(original, 360, dh, fps, "rgb24")?;
    let mut raw = tempfile::NamedTempFile::new()?;
    let mut selected = Vec::new();
    let mut i = 0;
    while let Some(frame) = reader.frame(360 * dh * 3)? {
        if alpha.get(i).is_some_and(|a| *a > 0.0) {
            raw.write_all(&frame)?;
            selected.push(i);
        }
        i += 1;
    }
    reader.finish()?;
    if selected.is_empty() {
        return Ok(Geometry::new());
    }
    let pts = crate::lipsync::landmarks(raw.path(), 360, dh)?;
    Ok(selected
        .into_iter()
        .zip(pts)
        .filter_map(|(i, p)| p.map(|p| (i, geometry_of(&p, w, h))))
        .collect())
}
fn geometry_of(p: &Points, w: usize, h: usize) -> [f64; 4] {
    let fl = (p[152][1] - p[10][1]).abs();
    [
        p[1][0] * w as f64,
        (p[1][1] + 0.21 * fl) * h as f64,
        fl * h as f64,
        crate::lipsync::aperture(p),
    ]
}
fn blend(a: &[u8], b: &[u8], w: usize, h: usize, geo: [f64; 4], alpha: f32) -> Vec<u8> {
    let [cx, cy, fl, _] = geo;
    let (cx, cy) = (cx as f32, cy as f32);
    let n = w * h;
    let mut result = a.to_vec();
    let far: Vec<_> = (0..h)
        .step_by(7)
        .flat_map(|y| (0..w).step_by(7).map(move |x| (x, y)))
        .filter(|(x, y)| distance(*x, *y, cx, cy, fl) > 2.0)
        .map(|(x, y)| y * w + x)
        .collect();
    for c in 0..3 {
        let x: Vec<_> = far.iter().map(|i| b[c * n + i] as f32).collect();
        let y: Vec<_> = far.iter().map(|i| a[c * n + i] as f32).collect();
        let (g, o) = fit(&x, &y);
        for y in 0..h {
            for x in 0..w {
                let i = c * n + y * w + x;
                let mm = mask(x, y, cx, cy, fl) * alpha;
                let corrected = (g * f64::from(b[i]) + o) as f32;
                result[i] =
                    (a[i] as f32 * (1.0 - mm) + corrected * mm + 0.5).clamp(0.0, 255.0) as u8;
            }
        }
    }
    result
}
fn splice_frames(
    original: &Path,
    relip: &Path,
    out: &Path,
    windows: &[(f64, f64)],
    geo: &Geometry,
    info: (usize, usize, f64, String),
    alpha: &[f32],
) -> Result<Value> {
    let (w, h, fps, matrix) = info;
    let tag = if matrix == "bt709" {
        vec![
            "-colorspace",
            "bt709",
            "-color_primaries",
            "bt709",
            "-color_trc",
            "bt709",
            "-color_range",
            "tv",
        ]
    } else {
        vec![]
    };
    let mut cmd = crate::tool("ffmpeg");
    cmd.args([
        "-v",
        "error",
        "-y",
        "-f",
        "rawvideo",
        "-pix_fmt",
        "yuv444p",
        "-s",
        &format!("{w}x{h}"),
        "-r",
        &crate::python_float(fps),
    ])
    .args(&tag)
    .args(["-i", "-", "-i"])
    .arg(original)
    .args([
        "-map", "0:v", "-map", "1:a?", "-c:v", "libx264", "-crf", "18", "-preset", "medium",
        "-pix_fmt", "yuv420p",
    ])
    .args(&tag)
    .args(["-c:a", "copy"])
    .arg(out)
    .stdin(Stdio::piped());
    let mut writer = cmd.spawn()?;
    let result = (|| -> Result<usize> {
        let mut stdin = writer.stdin.take().context("encoder stdin")?;
        let mut ra = Reader::new(original, w, h, fps, "yuv444p")?;
        let mut rb = Reader::new(relip, w, h, fps, "yuv444p")?;
        let mut blended = 0;
        let mut i = 0;
        while let Some(a) = ra.frame(w * h * 3)? {
            let b = rb.frame(w * h * 3)?;
            if let (Some(g), Some(b), Some(&weight)) = (geo.get(&i), b.as_ref(), alpha.get(i))
                && weight > 0.0
            {
                stdin.write_all(&blend(&a, b, w, h, *g, weight))?;
                blended += 1;
            } else {
                stdin.write_all(&a)?;
            }
            i += 1;
        }
        ra.finish()?;
        drop(stdin);
        Ok(blended)
    })();
    if result.is_err() {
        drop(writer.stdin.take());
        let _ = writer.kill();
        let _ = writer.wait();
    }
    let blended = result?;
    if !writer.wait()?.success() {
        bail!("splice_mouth: 인코딩 실패");
    }
    Ok(json!({"windows_used":windows.len(),"frames_blended":blended}))
}
pub fn splice(original: &Path, relip: &Path, out: &Path, windows: &[(f64, f64)]) -> Result<Value> {
    let info = probe(original)?;
    let n = count_frames(original)?;
    let alpha = frame_alpha(n, windows, info.2);
    let geo = geometry(original, &alpha, info.0, info.1, info.2)?;
    splice_frames(original, relip, out, windows, &geo, info, &alpha)
}
pub fn apertures(video: &Path, events: &[(f64, f64)]) -> Result<Value> {
    let (w, h, fps, _) = probe(video)?;
    let n = count_frames(video)?;
    let geo = geometry(video, &frame_alpha(n, events, fps), w, h, fps)?;
    Ok(json!(
        events
            .iter()
            .map(|(s, e)| {
                let ap = (frame_index(*s, fps)..frame_index(*e, fps).min(n))
                    .filter_map(|i| geo.get(&i).map(|g| g[3]))
                    .min_by(f64::total_cmp);
                ap.map(|a| crate::round(a, 4))
            })
            .collect::<Vec<_>>()
    ))
}
pub fn cli(args: &[String]) -> Result<Value> {
    match args.first().map(String::as_str) {
        Some("apertures") if args.len() == 3 => apertures(
            &std::path::absolute(&args[1])?,
            &serde_json::from_str::<Vec<(f64, f64)>>(&args[2])?,
        ),
        _ if args.len() == 4 => splice(
            &std::path::absolute(&args[0])?,
            &std::path::absolute(&args[1])?,
            &std::path::absolute(&args[2])?,
            &serde_json::from_str::<Vec<(f64, f64)>>(&args[3])?,
        ),
        _ => bail!(
            "usage: splice-mouth ORIGINAL RELIP OUT '[[a,b],...]' | apertures VIDEO '[[a,b],...]'"
        ),
    }
}

#[cfg(test)]
#[path = "splice/verification.rs"]
mod verification;
