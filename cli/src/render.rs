use crate::{
    api, config_dir, duration, helper, read_json, read_optional, round, skill_dir, write_json,
};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};

const REST: &str = "Keep a calm, neutral, attentive expression. During silent pauses between sentences, rest the lips gently closed with relaxed jaw — no smiling and no visible teeth. Speak with natural, clear articulation.";

pub fn rest(cfg: &Value) -> Option<&str> {
    match &cfg["rest_prompt"] {
        Value::Bool(false) => None,
        Value::String(s) => Some(s),
        _ => Some(REST),
    }
}

pub fn gestures() -> Result<Value> {
    let mut g = read_json(&skill_dir().join("gestures.json"))?;
    g.as_object_mut()
        .context("gestures.json")?
        .retain(|k, _| !k.starts_with('_'));
    Ok(g)
}

pub fn groups(secs: &[f64]) -> Vec<Vec<usize>> {
    let (mut low, mut high) = (6., 12.);
    loop {
        let mut result: Vec<Vec<usize>> = vec![];
        let mut cur = vec![];
        let mut total = 0.;
        for (i, &d) in secs.iter().enumerate() {
            if !cur.is_empty() && total + d > high {
                result.push(std::mem::take(&mut cur));
                total = 0.;
            }
            cur.push(i);
            total += d;
            if total >= low {
                result.push(std::mem::take(&mut cur));
                total = 0.;
            }
        }
        if total < 3.
            && let Some(last) = result.last_mut()
        {
            last.extend(cur);
        } else if !cur.is_empty() {
            result.push(cur);
        }
        if result.len() <= 50 {
            return result;
        }
        low *= 1.5;
        high *= 1.5;
    }
}

fn zoom_ranges(cuts: &[f64], total: f64) -> Vec<(f64, f64)> {
    cuts.chunks(2)
        .map(|pair| (pair[0], pair.get(1).copied().unwrap_or(total)))
        .collect()
}

fn snap(t: f64, diffs: &[f64]) -> f64 {
    let lo = 1.max(((t - 0.2) * 25.) as usize);
    let hi = diffs
        .len()
        .saturating_sub(1)
        .min(((t + 0.2) * 25.) as usize);
    let idx = (lo..=hi)
        .min_by(|&i, &j| diffs[j].total_cmp(&diffs[i]))
        .unwrap_or((t * 25.) as usize);
    round(idx as f64 / 25., 2)
}

fn frame_diffs(path: &Path) -> Result<Vec<f64>> {
    let r = Command::new("ffmpeg")
        .args(["-v", "error", "-i"])
        .arg(path)
        .args([
            "-vf",
            "fps=25,scale=32:56,format=gray",
            "-f",
            "rawvideo",
            "-",
        ])
        .output()?;
    ensure!(
        r.status.success(),
        "ffmpeg: {}",
        String::from_utf8_lossy(&r.stderr)
    );
    let frames = r.stdout.as_chunks::<1792>().0.iter();
    let mut d = vec![0.];
    for (prev, next) in frames.clone().zip(frames.skip(1)) {
        d.push(
            prev.iter()
                .zip(next)
                .map(|(a, b)| a.abs_diff(*b) as u32)
                .sum::<u32>() as f64
                / (1792. * 255.),
        );
    }
    Ok(d)
}

fn punch_in(raw: &Path, ranges: &[(f64, f64)], out: &Path) -> Result<()> {
    if ranges.is_empty() {
        return Ok(fs::rename(raw, out)?);
    }
    let enable = ranges
        .iter()
        .map(|(a, b)| format!("between(t,{a:.3},{b:.3})"))
        .collect::<Vec<_>>()
        .join("+");
    let filter = format!(
        "[0:v]split[a][b];[b]scale=iw*1.12:ih*1.12,crop=iw/1.12:ih/1.12:(iw-iw/1.12)/2:(ih-ih/1.12)*0.25[z];[a][z]overlay=0:0:enable='{enable}'[v]"
    );
    let r = Command::new("ffmpeg")
        .args(["-v", "error", "-y", "-i"])
        .arg(raw)
        .args([
            "-filter_complex",
            &filter,
            "-map",
            "[v]",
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
        ])
        .arg(out)
        .output()?;
    ensure!(
        r.status.success(),
        "ffmpeg: {}",
        String::from_utf8_lossy(&r.stderr)
    );
    Ok(())
}

pub struct Spec<'a> {
    pub engine: &'a str,
    pub aspect: &'a str,
    pub title: &'a str,
    pub rest: Option<&'a str>,
}
impl Spec<'_> {
    fn single(&self, avatar: &str, asset: &str) -> Value {
        let mut body = json!({"type":"avatar","avatar_id":avatar,"engine":{"type":self.engine},"audio_asset_id":asset,"title":self.title,"aspect_ratio":self.aspect,"resolution":"1080p","fit":"cover"});
        if let Some(prompt) = self.rest.filter(|s| !s.is_empty()) {
            body["motion_prompt"] = json!(prompt);
        }
        body
    }
    fn studio(&self, scenes: &Value, g: &Value, assets: &[String]) -> Value {
        let mut out = vec![];
        for (index, asset) in assets.iter().enumerate() {
            let sc = &scenes[index];
            let mut inp = json!({"type":"avatar","avatar_id":sc["look"],"audio_asset_id":asset,"engine":{"type":self.engine}});
            let motion = sc["gesture"]
                .as_str()
                .and_then(|s| g[s]["motion_prompt"].as_str());
            let prompt = [motion, self.rest]
                .into_iter()
                .flatten()
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
                .join(" ");
            if !prompt.is_empty() {
                inp["motion_prompt"] = json!(prompt);
            }
            out.push(json!({"type":"avatar_video","input":inp}));
        }
        json!({"type":"studio","title":self.title,"aspect_ratio":self.aspect,"resolution":"1080p","scenes":out})
    }
}

enum Pending<'a> {
    Outfit(&'a str),
    Video(&'a str),
}
fn poll(key: &str, item: Pending<'_>) -> Result<Value> {
    let (path, attempts) = match item {
        Pending::Outfit(id) => (format!("/v3/avatars/looks/{id}"), 90),
        Pending::Video(id) => (format!("/v3/videos/{id}"), 180),
    };
    let mut d = Value::Null;
    for _ in 0..attempts {
        d = api::heygen(key, "GET", &path, None)?["data"].take();
        let done = match item {
            Pending::Outfit(_) => d["status"] != "processing",
            Pending::Video(_) => matches!(d["status"].as_str(), Some("completed" | "failed")),
        };
        if done {
            break;
        }
        std::thread::sleep(Duration::from_secs(10));
    }
    Ok(d)
}

pub fn choose(script: &str, option: &str, key: Option<&str>) -> Result<Option<Value>> {
    let data = read_json(&skill_dir().join("outfits.json"))?;
    let outfits = &data["professions"];
    if option == "auto" {
        return Ok(api::pick_outfit(script, outfits, key));
    }
    for (k, p) in outfits.as_object().context("outfits.json")? {
        if let Some(o) = p["outfits"].get(option) {
            return Ok(Some(
                json!({"profession":k,"outfit":option,"job_conf":null,"outfit_conf":null,"prompt":o["prompt"],"ko":o["ko"]}),
            ));
        }
    }
    bail!("outfits.json 에 없는 복장: {option}")
}

pub fn ensure_look(
    key: &str,
    base: &str,
    choice: &Value,
    aspect: &str,
    work: &Path,
) -> Result<String> {
    let path = config_dir().join("outfit-looks.json");
    let mut cache = read_optional(&path)?;
    let outfit = choice["outfit"].as_str().context("outfit")?;
    if let Some(hit) = cache[base][outfit].as_str().filter(|s| !s.is_empty()) {
        return Ok(hit.into());
    }
    let body = json!({"type":"prompt","name":format!("meta-avatar {outfit}"),"avatar_id":base,"prompt":choice["prompt"],"aspect_ratio":aspect});
    let response = api::heygen(key, "POST", "/v3/avatars", Some(&body))?;
    let look = response["data"]["avatar_item"]["id"]
        .as_str()
        .context("HeyGen look id 없음")?;
    println!("  복장 아바타 생성 {look} — 대기");
    let d = poll(key, Pending::Outfit(look))?;
    let url = d["preview_image_url"].as_str().unwrap_or_default();
    ensure!(
        d["status"] == "completed" && !url.is_empty(),
        "복장 아바타 생성 실패: {}",
        d["status"].as_str().unwrap_or("None")
    );
    let prev = work.join(format!("outfit-{outfit}.webp"));
    api::download(url, &prev)?;
    let face = helper(
        "lipsync-check",
        &["face".into(), prev.display().to_string()],
        1800,
    );
    ensure!(
        face.is_ok_and(|v| v["face"] == true),
        "복장 아바타 미리보기에서 정면 얼굴을 찾지 못했다({}) — 다른 복장으로 다시",
        prev.display()
    );
    cache[base][outfit] = json!(look);
    write_json(&path, &cache)?;
    Ok(look.to_owned())
}

pub struct Video {
    pub id: String,
    pub file: PathBuf,
    pub seconds: f64,
    pub ranges: Vec<(f64, f64)>,
}

pub struct Render<'a> {
    pub key: &'a str,
    pub spec: Spec<'a>,
    pub audio: &'a [PathBuf],
    pub gestures: &'a Value,
    pub dir: &'a Path,
    pub state_path: &'a Path,
}

impl Render<'_> {
    pub fn submit(&self, job: &Value, fix: bool) -> Result<String> {
        let assets = self
            .audio
            .iter()
            .map(|p| api::heygen_upload(self.key, p))
            .collect::<Result<Vec<_>>>()?;
        let body = if job["scenes"].is_array() {
            self.spec.studio(&job["scenes"], self.gestures, &assets)
        } else {
            self.spec
                .single(job["avatar"].as_str().context("avatar")?, &assets[0])
        };
        // POST 응답이 사라진 경우에도 다음 실행이 같은 렌더를 무조건 다시 요청하지 않게 한다.
        let mut state = json!({"job":job,"fix":fix,"video_id":null});
        write_json(self.state_path, &state)?;
        let response = api::heygen(self.key, "POST", "/v3/videos", Some(&body))?;
        let vid = response["data"]["video_id"]
            .as_str()
            .filter(|s| !s.is_empty())
            .context("HeyGen video_id 없음")?;
        state["video_id"] = json!(vid);
        write_json(self.state_path, &state)?;
        Ok(vid.into())
    }
    pub fn finish(&self, vid: String, studio: bool, fix: bool, secs: &[f64]) -> Result<Video> {
        println!("HeyGen video_id {vid} — 렌더 대기");
        let d = poll(self.key, Pending::Video(&vid))?;
        ensure!(
            d["status"] == "completed",
            "HeyGen 렌더 실패: {}",
            d["failure_message"]
                .as_str()
                .map(str::to_owned)
                .unwrap_or_else(|| d.to_string())
        );
        let tag = if fix { "-fix" } else { "" };
        let stem = format!(
            "{}-{}",
            self.spec.engine,
            self.spec.aspect.replace(':', "x")
        );
        let raw = self.dir.join(if studio {
            format!("{stem}-gestures{tag}-raw.mp4")
        } else {
            format!("{stem}.mp4")
        });
        api::download(
            d["video_url"].as_str().context("HeyGen video_url 없음")?,
            &raw,
        )?;
        let seconds = match d["duration"]
            .as_f64()
            .or_else(|| d["duration"].as_str()?.parse().ok())
        {
            Some(s) if s != 0. => s,
            _ => duration(&raw)?,
        };
        let mut edges = vec![0.];
        let file = if studio {
            let times = self
                .audio
                .iter()
                .map(|p| duration(p))
                .collect::<Result<Vec<_>>>()?;
            let diffs = frame_diffs(&raw)?;
            let mut t = 0.;
            for s in times.iter().take(times.len() - 1) {
                t += s;
                edges.push(snap(t, &diffs));
            }
            let cuts = &edges[1..];
            let out = self.dir.join(format!("{stem}-gestures{tag}.mp4"));
            punch_in(&raw, &zoom_ranges(cuts, seconds), &out)?;
            println!("  장면 경계(실측) {cuts:?} — 짝수 장면 1.12배 펀치 인");
            out
        } else {
            let mut t = 0.;
            for group in groups(secs) {
                t += group.iter().map(|&i| secs[i]).sum::<f64>();
                edges.push(t.min(seconds));
            }
            edges.pop();
            raw
        };
        edges.push(seconds);
        Ok(Video {
            id: vid,
            file,
            seconds,
            ranges: edges.windows(2).map(|w| (w[0], w[1])).collect(),
        })
    }
}
#[cfg(test)]
mod tests;
