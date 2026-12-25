use anyhow::{Context, Result, bail};
use serde_json::{Value, json};
#[cfg(test)]
use std::process::Command;
use std::{
    collections::{HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
    process::Output,
};

pub const PASS: f64 = 0.85;
pub const FISH_MODEL: &str = "s2.1-pro";
const ROOM_TONE: f64 = 0.0035;
const QUIET_DB: f64 = -40.0;
fn path(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}
fn run(args: &[&str]) -> Result<Output> {
    let out = crate::tool(args[0])
        .args(&args[1..])
        .output()
        .with_context(|| format!("{} 실행 실패", args[0]))?;
    if !out.status.success() {
        bail!(
            "{} 실패(코드 {:?}): {}",
            args[0],
            out.status.code(),
            String::from_utf8_lossy(&out.stderr)
        )
    }
    Ok(out)
}

pub fn split_sentences(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let mut start = 0;
        let mut previous_end = false;
        for (i, c) in line.char_indices() {
            if c.is_whitespace() && previous_end {
                let s = line[start..i].trim();
                if !s.is_empty() {
                    out.push(s.to_owned())
                }
                start = i + c.len_utf8();
            } else if !c.is_whitespace() {
                previous_end = ".?!。？！".contains(c);
            }
        }
        let s = line[start..].trim();
        if !s.is_empty() {
            out.push(s.to_owned())
        }
    }
    out
}
fn plain(s: &str) -> Vec<char> {
    static NON_ALNUM: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r"[^\p{L}\p{N}]").expect("고정된 유니코드 문자 식")
    });
    NON_ALNUM
        .replace_all(&s.to_lowercase(), "")
        .chars()
        .collect()
}
pub fn score(expected: &str, heard: &str) -> f64 {
    let (a, b) = (plain(expected), plain(heard));
    if a.is_empty() && b.is_empty() {
        return 1.0;
    }
    let mut positions: HashMap<char, Vec<usize>> = HashMap::new();
    for (j, &c) in b.iter().enumerate() {
        positions.entry(c).or_default().push(j)
    }
    let popular: HashSet<char> = if b.len() >= 200 {
        positions
            .iter()
            .filter_map(|(&c, ids)| (ids.len() > b.len() / 100 + 1).then_some(c))
            .collect()
    } else {
        HashSet::new()
    };
    let mut stack = vec![(0, a.len(), 0, b.len())];
    let mut matched = 0;
    while let Some((alo, ahi, blo, bhi)) = stack.pop() {
        let (mut ai, mut bj, mut size) = (alo, blo, 0);
        let mut previous = HashMap::new();
        for (i, &c) in a.iter().enumerate().take(ahi).skip(alo) {
            let mut current = HashMap::new();
            if !popular.contains(&c)
                && let Some(ids) = positions.get(&c)
            {
                for &j in ids {
                    if j < blo {
                        continue;
                    }
                    if j >= bhi {
                        break;
                    }
                    let n = if j > 0 {
                        previous.get(&(j - 1)).copied().unwrap_or(0)
                    } else {
                        0
                    } + 1;
                    current.insert(j, n);
                    if n > size {
                        ai = i + 1 - n;
                        bj = j + 1 - n;
                        size = n
                    }
                }
            }
            previous = current;
        }
        while ai > alo && bj > blo && a[ai - 1] == b[bj - 1] {
            ai -= 1;
            bj -= 1;
            size += 1
        }
        while ai + size < ahi && bj + size < bhi && a[ai + size] == b[bj + size] {
            size += 1
        }
        if size > 0 {
            matched += size;
            if alo < ai && blo < bj {
                stack.push((alo, ai, blo, bj))
            }
            if ai + size < ahi && bj + size < bhi {
                stack.push((ai + size, ahi, bj + size, bhi))
            }
        }
    }
    crate::round(2.0 * matched as f64 / (a.len() + b.len()) as f64, 3)
}
pub fn normalize_texts(sentences: &[String]) -> Vec<String> {
    sentences
        .iter()
        .map(|s| {
            let v = crate::normalize::normalize(s);
            if let Some(w) = v["warnings"].as_array() {
                for warning in w {
                    eprintln!("[정규화 경고] {s} — {}", warning.as_str().unwrap_or(""));
                }
            }
            v["text"].as_str().unwrap_or(s).to_owned()
        })
        .collect()
}
pub fn heard_score(tts: &str, heard: &str) -> f64 {
    if heard.is_empty() {
        0.0
    } else {
        score(tts, &normalize_texts(&[heard.to_owned()])[0])
    }
}
pub fn fish_model(person: &Value) -> &str {
    person["fish_model"]
        .as_str()
        .filter(|s| !s.is_empty())
        .unwrap_or(FISH_MODEL)
}
const PHRASE_ENDS: &[&str] = &[
    "은", "는", "지만", "는데", "하면", "으면", "다면", "되면", "보면", "라면", "었고", "았고",
    "였고", "했고", "되고", "있고", "없고", "에서", "이도", "에도", "서도", "로도", "하며", "으며",
    "이며",
];
const ADNOMINAL: &[&str] = &[
    "있는",
    "없는",
    "하는",
    "되는",
    "않는",
    "맞는",
    "보는",
    "쓰는",
    "주는",
    "받는",
    "가는",
    "오는",
    "드는",
    "나는",
    "좋은",
    "작은",
    "많은",
    "적은",
    "같은",
    "높은",
    "낮은",
    "넓은",
    "좁은",
    "짧은",
    "얇은",
    "깊은",
    "밝은",
    "젊은",
    "늦은",
    "맑은",
    "옅은",
    "굵은",
    "괜찮은",
    "싫은",
    "나은",
    "검은",
    "붉은",
    "알맞은",
];
fn connective_seo(core: &str) -> bool {
    let c: Vec<_> = core.chars().collect();
    if c.len() < 2 || c.last() != Some(&'서') {
        return false;
    }
    let c = c[c.len() - 2];
    ('가'..='힣').contains(&c) && [0, 1, 4, 6, 9, 14].contains(&((c as u32 - 0xac00) % 588 / 28))
}
pub fn phrase_final(words: &[String]) -> Vec<bool> {
    words
        .iter()
        .enumerate()
        .map(|(i, w)| {
            let t = w.trim();
            let core = t.trim_end_matches([',', '.', '?', '!']);
            i + 1 == words.len()
                || t.ends_with(',')
                || (words.len() >= 4
                    && (PHRASE_ENDS.iter().any(|x| core.ends_with(x)) || connective_seo(core))
                    && !ADNOMINAL.iter().any(|x| core.ends_with(x)))
        })
        .collect()
}
pub fn phrase_commas(text: &str) -> String {
    let words: Vec<String> = text.split_whitespace().map(str::to_owned).collect();
    let fin = phrase_final(&words);
    words
        .iter()
        .enumerate()
        .map(|(i, w)| {
            if fin[i] && i + 1 < words.len() && !w.ends_with([',', '.', '?', '!']) {
                format!("{w},")
            } else {
                w.clone()
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}
pub fn rhythm_params(cfg: &Value) -> Option<(f64, f64)> {
    let r = &cfg["rhythm"];
    if r == false {
        return None;
    }
    Some((
        r["slow"].as_f64().unwrap_or(1.10),
        r["pause"].as_f64().unwrap_or(0.07),
    ))
}
pub fn sentence_gaps(sentences: &[String], base: f64) -> Vec<f64> {
    sentences
        .iter()
        .take(sentences.len().saturating_sub(1))
        .map(|s| {
            let syl = s.chars().filter(|c| ('가'..='힣').contains(c)).count();
            let mut g = if s.trim_end().ends_with(['?', '？']) {
                base + 0.2
            } else if syl <= 6 {
                base - 0.12
            } else {
                base + (0.004 * (syl as f64 - 20.0)).clamp(-0.05, 0.12)
            };
            g += (crc32fast::hash(s.as_bytes()) as i64 % 11 - 5) as f64 * 0.01;
            crate::round(g.clamp(0.3, 0.8), 2)
        })
        .collect()
}
pub fn level_gains(levels: &[Option<f64>], tol: f64) -> Vec<f64> {
    let mut ok: Vec<f64> = levels.iter().flatten().copied().collect();
    ok.sort_by(f64::total_cmp);
    if ok.is_empty() {
        return vec![0.0; levels.len()];
    }
    let mid = if ok.len() % 2 == 1 {
        ok[ok.len() / 2]
    } else {
        (ok[ok.len() / 2 - 1] + ok[ok.len() / 2]) / 2.0
    };
    levels
        .iter()
        .map(|v| match v {
            Some(v) if (mid - v).abs() >= tol => crate::round(mid - v, 1),
            _ => 0.0,
        })
        .collect()
}
pub fn refine_cuts(
    env: &[f64],
    bounds: &[f64],
    finals: &[bool],
    pause: f64,
) -> (Vec<f64>, Vec<f64>) {
    let mut cuts = bounds.to_vec();
    let mut pauses = vec![0.0; finals.len()];
    for k in 1..finals.len() {
        let lo = (cuts[k - 1] + 0.05).max(bounds[k] - 0.3);
        let hi = (bounds[k + 1] - 0.05).min(bounds[k] + 0.3);
        let i0 = (lo / 0.01).round_ties_even().max(0.0) as usize;
        let i1 = env
            .len()
            .min((hi / 0.01).round_ties_even().max(-1.0) as usize + 1);
        if i1 <= i0 {
            continue;
        }
        let idx = (i0..i1).min_by(|&i, &j| env[i].total_cmp(&env[j])).unwrap();
        if env[idx] >= QUIET_DB {
            cuts[k] = crate::round((idx as f64 + 0.5) * 0.01, 3);
            continue;
        }
        let (mut a, mut b) = (idx, idx + 1);
        while a > i0 && env[a - 1] < QUIET_DB {
            a -= 1
        }
        while b < i1 && env[b] < QUIET_DB {
            b += 1
        }
        cuts[k] = crate::round((a + b) as f64 / 2.0 * 0.01, 3);
        if finals[k - 1] && (b - a) as f64 * 0.01 < 0.08 {
            pauses[k - 1] = pause
        }
    }
    (cuts, pauses)
}
pub fn rhythm_filter(bounds: &[f64], finals: &[bool], slow: f64, pauses: Option<&[f64]>) -> String {
    let n = finals.len();
    let default;
    let pauses = match pauses {
        Some(p) => p,
        None => {
            default = finals
                .iter()
                .enumerate()
                .map(|(k, f)| if *f && k + 1 < n { 0.07 } else { 0.0 })
                .collect::<Vec<_>>();
            &default
        }
    };
    let mut chains = Vec::new();
    let mut labels = Vec::new();
    for (k, &fin) in finals.iter().enumerate() {
        let tempo = if fin {
            format!(",atempo={:.4}", 1.0 / slow)
        } else {
            String::new()
        };
        let seg = (bounds[k + 1] - bounds[k]) * if fin { slow } else { 1.0 };
        let mut fx = String::new();
        if k > 0 && pauses[k - 1] > 0.0 {
            fx.push_str(",afade=t=in:st=0:d=0.008")
        }
        if pauses[k] > 0.0 && k + 1 < n {
            fx.push_str(&format!(
                ",afade=t=out:st={:.3}:d=0.008",
                (seg - 0.008).max(0.0)
            ))
        }
        chains.push(format!(
            "[i{k}]atrim=start={:.3}:end={:.3},asetpts=PTS-STARTPTS{tempo}{fx}[s{k}]",
            bounds[k],
            bounds[k + 1]
        ));
        labels.push(format!("[s{k}]"));
        if pauses[k] > 0.0 && k + 1 < n {
            chains.push(format!("anoisesrc=d={}:c=pink:r=44100:a={ROOM_TONE}:seed={k},aformat=sample_rates=44100:channel_layouts=mono[z{k}]",crate::python_float(pauses[k])));
            labels.push(format!("[z{k}]"))
        }
    }
    let heads = (0..n).map(|k| format!("[i{k}]")).collect::<String>();
    format!(
        "[0:a]aformat=sample_rates=44100:channel_layouts=mono,asplit={n}{heads};{};{}concat=n={}:v=0:a=1[o]",
        chains.join(";"),
        labels.join(""),
        labels.len()
    )
}

pub fn whisper(audio: &Path, work: &Path) -> Result<String> {
    let name = format!(
        "{}_stt",
        audio.file_stem().unwrap_or_default().to_string_lossy()
    );
    let _ = crate::tool("mlx_whisper")
        .args([
            path(audio),
            "--model".into(),
            "mlx-community/whisper-large-v3-turbo".into(),
            "--language".into(),
            "ko".into(),
            "--output-format".into(),
            "txt".into(),
            "--output-dir".into(),
            path(work),
            "--output-name".into(),
            name.clone(),
        ])
        .output()?;
    let p = work.join(format!("{name}.txt"));
    Ok(if p.is_file() {
        fs::read_to_string(p)?.trim().to_owned()
    } else {
        String::new()
    })
}
pub fn word_times(audio: &Path, work: &Path) -> Option<Vec<Value>> {
    word_times_with_command(audio, work, Path::new("mlx_whisper"))
}
fn word_times_with_command(audio: &Path, work: &Path, command: &Path) -> Option<Vec<Value>> {
    let d = tempfile::Builder::new()
        .prefix("_words-")
        .tempdir_in(work)
        .ok()?;
    let out = crate::tool(command)
        .args([
            path(audio),
            "--model".into(),
            "mlx-community/whisper-large-v3-turbo".into(),
            "--language".into(),
            "ko".into(),
            "--word-timestamps".into(),
            "True".into(),
            "--output-format".into(),
            "json".into(),
            "--output-dir".into(),
            path(d.path()),
            "--output-name".into(),
            "w".into(),
        ])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let v: Value = serde_json::from_slice(&fs::read(d.path().join("w.json")).ok()?).ok()?;
    Some(
        v["segments"]
            .as_array()
            .map(|s| {
                s.iter()
                    .filter_map(|s| s["words"].as_array())
                    .flatten()
                    .filter(|w| w.get("start").is_some() && w.get("end").is_some())
                    .cloned()
                    .collect()
            })
            .unwrap_or_default(),
    )
}
fn trim_command(src: &Path, dst: &Path) -> Vec<String> {
    ["ffmpeg", "-v", "error", "-y", "-i", &path(src), "-af",
     "silenceremove=start_periods=1:start_threshold=-45dB,areverse,silenceremove=start_periods=1:start_threshold=-45dB,areverse",
     "-ar", "44100", "-ac", "1", &path(dst)].iter().map(|s|(*s).to_owned()).collect()
}
fn silence_command(out: &Path, sec: f64) -> Vec<String> {
    [
        "ffmpeg",
        "-v",
        "error",
        "-y",
        "-f",
        "lavfi",
        "-i",
        &format!(
            "anoisesrc=d={}:c=pink:r=44100:a={ROOM_TONE}:seed=7",
            crate::python_float(sec)
        ),
        "-ac",
        "1",
        "-t",
        &crate::python_float(sec),
        &path(out),
    ]
    .iter()
    .map(|s| (*s).to_owned())
    .collect()
}
pub fn trim_to_wav(src: &Path, dst: &Path) -> Result<()> {
    run(&trim_command(src, dst)
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>())?;
    Ok(())
}
pub fn silence(out: &Path, sec: f64) -> Result<()> {
    run(&silence_command(out, sec)
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>())?;
    Ok(())
}
pub fn wav_envelope(p: &Path, hop: f64) -> Result<Vec<f64>> {
    let b = fs::read(p)?;
    if b.len() < 12 || &b[..4] != b"RIFF" || &b[8..12] != b"WAVE" {
        bail!("16비트 PCM WAV가 아닙니다")
    }
    let mut sr = 0;
    let mut ch = 0;
    let mut raw = &[][..];
    let mut offset = 12;
    while offset + 8 <= b.len() {
        let len = u32::from_le_bytes(b[offset + 4..offset + 8].try_into()?) as usize;
        let end = (offset + 8 + len).min(b.len());
        let body = &b[offset + 8..end];
        match &b[offset..offset + 4] {
            b"fmt " if body.len() >= 16 => {
                if u16::from_le_bytes(body[..2].try_into()?) != 1
                    || u16::from_le_bytes(body[14..16].try_into()?) != 16
                {
                    bail!("16비트 PCM WAV가 아닙니다")
                }
                ch = u16::from_le_bytes(body[2..4].try_into()?) as usize;
                sr = u32::from_le_bytes(body[4..8].try_into()?) as usize
            }
            b"data" => raw = body,
            _ => (),
        }
        offset = end + (len % 2)
    }
    if sr == 0 || ch == 0 {
        bail!("WAV 형식 정보가 없습니다")
    }
    let x: Vec<i16> = raw
        .as_chunks::<2>()
        .0
        .iter()
        .step_by(ch)
        .map(|b| i16::from_le_bytes([b[0], b[1]]))
        .collect();
    let n = ((sr as f64 * hop) as usize).max(1);
    Ok(x.chunks_exact(n)
        .map(|s| {
            let ms = s.iter().map(|&v| f64::from(v).powi(2)).sum::<f64>() / n as f64;
            if ms > 0.0 {
                10.0 * (ms / 32768.0_f64.powi(2)).log10()
            } else {
                -120.0
            }
        })
        .collect())
}
pub fn speech_level(p: &Path) -> Result<Option<f64>> {
    let e: Vec<f64> = wav_envelope(p, 0.01)?
        .into_iter()
        .filter(|&v| v > QUIET_DB)
        .collect();
    Ok(if e.is_empty() {
        None
    } else {
        Some(10.0 * (e.iter().map(|v| 10_f64.powf(v / 10.0)).sum::<f64>() / e.len() as f64).log10())
    })
}
pub fn phrase_rhythm(wav: &Path, work: &Path, slow: f64, pause: f64) -> Result<()> {
    let Some(words) = word_times(wav, work).filter(|w| !w.is_empty()) else {
        return Ok(());
    };
    let mut bounds = vec![0.0];
    for w in words.windows(2) {
        bounds.push(
            (w[0]["end"].as_f64().unwrap_or(0.0) + w[1]["start"].as_f64().unwrap_or(0.0)) / 2.0,
        )
    }
    bounds.push(crate::duration(wav)?);
    let finals = phrase_final(
        &words
            .iter()
            .map(|w| w["word"].as_str().unwrap_or("").to_owned())
            .collect::<Vec<_>>(),
    );
    let (cuts, pauses) = refine_cuts(&wav_envelope(wav, 0.01)?, &bounds, &finals, pause);
    let tmp = PathBuf::from(path(wav).replace(".wav", "_rhythm.wav"));
    run(&[
        "ffmpeg",
        "-v",
        "error",
        "-y",
        "-i",
        &path(wav),
        "-filter_complex",
        &rhythm_filter(&cuts, &finals, slow, Some(&pauses)),
        "-map",
        "[o]",
        &path(&tmp),
    ])?;
    fs::rename(tmp, wav)?;
    Ok(())
}
pub fn build_track(
    parts: &[PathBuf],
    gaps: &[f64],
    adir: &Path,
    name: &str,
    lead: bool,
    end: &str,
) -> Result<PathBuf> {
    let mut tmp = Vec::new();
    let mut seq = Vec::new();
    let pad = |sec: f64, tmp: &mut Vec<PathBuf>| -> Result<PathBuf> {
        let p = adir.join(format!("_sil{}.wav", tmp.len()));
        silence(&p, sec)?;
        tmp.push(p.clone());
        Ok(p)
    };
    if lead {
        seq.push(pad(0.3, &mut tmp)?)
    }
    for (i, p) in parts.iter().enumerate() {
        seq.push(p.clone());
        if i + 1 < parts.len() {
            seq.push(pad(gaps[i], &mut tmp)?);
        }
    }
    if end == "tail" {
        seq.push(pad(0.6, &mut tmp)?)
    } else if end == "gap" {
        seq.push(pad(gaps[parts.len() - 1], &mut tmp)?)
    }
    let lst = adir.join("_list.txt");
    let cwd = std::env::current_dir()?;
    fs::write(
        &lst,
        seq.iter()
            .map(|p| {
                format!(
                    "file '{}'\n",
                    path(&if p.is_absolute() {
                        p.clone()
                    } else {
                        cwd.join(p)
                    })
                )
            })
            .collect::<String>(),
    )?;
    let out = adir.join(name);
    run(&[
        "ffmpeg",
        "-v",
        "error",
        "-y",
        "-f",
        "concat",
        "-safe",
        "0",
        "-i",
        &path(&lst),
        "-c:a",
        "libmp3lame",
        "-b:a",
        "192k",
        &path(&out),
    ])?;
    tmp.push(lst);
    for p in tmp {
        fs::remove_file(p)?
    }
    Ok(out)
}
pub fn make_audio(
    sentences: &[String],
    person: &Value,
    key: &str,
    adir: &Path,
    check: bool,
    rhythm: Option<(f64, f64)>,
) -> Result<(Vec<PathBuf>, Vec<Value>)> {
    let tts = normalize_texts(sentences);
    crate::write_json(
        &adir.join("sentences.json"),
        &json!(
            sentences
                .iter()
                .zip(&tts)
                .map(|(s, t)| json!({"script":s,"tts":t}))
                .collect::<Vec<_>>()
        ),
    )?;
    let mut parts = Vec::new();
    let mut report = Vec::new();
    for (i, t) in tts.iter().enumerate() {
        let mp3 = adir.join(format!("s{i:02}.mp3"));
        let (mut best, mut heard) = (-1.0, String::new());
        for k in 0..if check { 4 } else { 1 } {
            let tmp = adir.join(format!("s{i:02}_try{k}.mp3"));
            crate::api::fish_tts(
                key,
                person["fish_voice"].as_str().unwrap_or(""),
                &if rhythm.is_some() {
                    phrase_commas(t)
                } else {
                    t.clone()
                },
                &tmp,
                fish_model(person),
            )?;
            if !check {
                fs::rename(&tmp, &mp3)?;
                break;
            }
            let h = whisper(&tmp, adir)?;
            let sc = heard_score(t, &h);
            if sc > best {
                best = sc;
                heard = h;
                fs::rename(&tmp, &mp3)?
            } else {
                fs::remove_file(tmp)?
            }
            if best >= PASS {
                break;
            }
        }
        let wav = adir.join(format!("s{i:02}.wav"));
        trim_to_wav(&mp3, &wav)?;
        if let Some((slow, pause)) = rhythm {
            phrase_rhythm(&wav, adir, slow, pause)?
        }
        report.push(json!({"i":i,"tts":t,"heard":heard,"score":best,"sec":crate::round(crate::duration(&wav)?,2)}));
        parts.push(wav);
        println!(
            "  {i:02} {} {t}",
            if check {
                crate::python_float(best)
            } else {
                "-".into()
            }
        );
    }
    let levels = parts
        .iter()
        .map(|p| speech_level(p))
        .collect::<Result<Vec<_>>>()?;
    for ((wav, g), r) in parts.iter().zip(level_gains(&levels, 0.5)).zip(&mut report) {
        if g != 0.0 {
            let tmp = PathBuf::from(path(wav).replace(".wav", "_lv.wav"));
            run(&[
                "ffmpeg",
                "-v",
                "error",
                "-y",
                "-i",
                &path(wav),
                "-af",
                &format!("volume={}dB", crate::python_float(g)),
                &path(&tmp),
            ])?;
            fs::rename(tmp, wav)?;
            r["gain_db"] = json!(g)
        }
    }
    Ok((parts, report))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn words(t: &str) -> Vec<String> {
        t.split_whitespace().map(str::to_owned).collect()
    }
    #[test]
    fn sentence_split_preserves_lines_decimals_and_paragraphs() {
        assert_eq!(
            split_sentences("안녕하세요.\n반갑습니다.\n"),
            words("안녕하세요. 반갑습니다.")
        );
        assert_eq!(
            split_sentences("버전 5.6이 나왔어. 좋아."),
            vec!["버전 5.6이 나왔어.", "좋아."]
        );
        assert_eq!(split_sentences("\n\n가.\n\n나.\n"), words("가. 나."));
        assert_eq!(
            split_sentences("왜일까요? 이제 설명합니다. 끝!"),
            vec!["왜일까요?", "이제 설명합니다.", "끝!"]
        );
    }
    #[test]
    fn transcript_score() {
        assert_eq!(
            score("상담은 일 회 충분히 받아봐.", "상담은 일회 충분히 받아봐"),
            1.0
        );
        assert!(score("상담은 일 회 충분히 받아봐.", "상담은 이를 충분히 받아봐.") < 0.95);
    }
    #[test]
    fn phrase_rules() {
        let w = words(
            "목소리는 피시 오디오가 원고를 읽어 만들었고, 화면 속 아바타는 헤이젠이 그 음성에 맞춰 입 모양과 표정을 움직였습니다.",
        );
        assert_eq!(
            phrase_final(&w)
                .iter()
                .enumerate()
                .filter_map(|(i, &f)| f.then_some(i))
                .collect::<Vec<_>>(),
            vec![0, 5, 8, 16]
        );
        assert_eq!(phrase_final(&words("안녕하세요.")), vec![true]);
        assert_eq!(
            phrase_final(&words("끝까지 봐 주셔서 감사합니다.")),
            vec![false, false, true, true]
        );
        assert_eq!(
            phrase_final(&words("화면 광고 정도 이렇게 하면, 끝.")),
            vec![false, false, false, false, true, true]
        );
        assert_eq!(
            phrase_final(&words("녹음 없이도 만들 수 있습니다.")),
            vec![false, true, false, false, true]
        );
        assert_eq!(
            phrase_final(&words("문서 독서 고를 수 있어서 좋습니다.")),
            vec![false, false, false, false, true, true]
        );
        assert_eq!(
            phrase_final(&words("만들 수 있는 방법이 많습니다.")),
            vec![false, false, false, false, true]
        );
        assert_eq!(
            phrase_final(&words("좋은 방법을 고르는 기준은 간단합니다.")),
            vec![false, false, true, true, true]
        );
        assert_eq!(
            phrase_commas("이렇게 하면 촬영이나 녹음 없이도, 원고만으로 만들 수 있습니다."),
            "이렇게 하면, 촬영이나 녹음 없이도, 원고만으로 만들 수 있습니다."
        );
        assert_eq!(
            phrase_commas("브랜드에 맞는 조합을 찾기도 쉽습니다."),
            "브랜드에 맞는 조합을 찾기도 쉽습니다."
        );
    }
    #[test]
    fn parameters_and_gains() {
        assert_eq!(rhythm_params(&json!({})), Some((1.1, 0.07)));
        assert_eq!(rhythm_params(&json!({"rhythm":false})), None);
        assert_eq!(
            rhythm_params(&json!({"rhythm":{"slow":1.2}})),
            Some((1.2, 0.07))
        );
        assert_eq!(
            level_gains(&[Some(-12.0), Some(-14.0), Some(-13.0)], 0.5),
            vec![-1.0, 1.0, 0.0]
        );
        assert_eq!(
            level_gains(&[Some(-13.0), Some(-13.4)], 0.5),
            vec![0.0, 0.0]
        );
    }
    #[test]
    fn cuts_choose_quiet_points() {
        let bounds = [0.0, 0.45, 1.2];
        let mut env = vec![-15.0; 120];
        env[60..75].fill(-60.0);
        let (c, p) = refine_cuts(&env, &bounds, &[true, true], 0.07);
        assert_eq!(c[1], 0.675);
        assert_eq!(p, vec![0.0, 0.0]);
        env.fill(-15.0);
        env[50..53].fill(-60.0);
        let (c, p) = refine_cuts(&env, &bounds, &[true, true], 0.07);
        assert_eq!(c[1], 0.515);
        assert_eq!(p, vec![0.07, 0.0]);
        assert_eq!(
            refine_cuts(&env, &bounds, &[false, true], 0.07).1,
            vec![0.0, 0.0]
        );
        env.fill(-15.0);
        assert_eq!(
            refine_cuts(&env, &bounds, &[true, true], 0.07).1,
            vec![0.0, 0.0]
        );
    }
    #[test]
    fn filter_has_room_tone_fades_and_tempo() {
        let fc = rhythm_filter(&[0.0, 1.0, 2.0, 3.0], &[false, true, true], 1.1, None);
        assert_eq!(fc.matches("atempo=0.9091").count(), 2);
        assert_eq!(fc.matches("anoisesrc").count(), 1);
        assert_eq!(fc.matches("afade=t=out").count(), 1);
        assert_eq!(fc.matches("afade=t=in").count(), 1);
        assert!(fc.contains("concat=n=4:v=0:a=1"));
        assert!(!fc.contains("aevalsrc"));
    }
    #[test]
    fn gaps_are_deterministic_and_follow_meaning() {
        let s = vec![
            "안녕하세요.".into(),
            "이 영상은 헤이젠 아바타와 피시 오디오 음성을 합쳐 만든 삼십 초 샘플입니다.".into(),
            "왜 이렇게 만들었을까요?".into(),
            "목소리와 얼굴을 각각 고를 수 있어서, 브랜드에 맞는 조합을 찾기도 쉽습니다.".into(),
            "끝까지 봐 주셔서 감사합니다.".into(),
        ];
        let g = sentence_gaps(&s, 0.45);
        assert_eq!(g.len(), 4);
        assert!(g[2] > g[1]);
        assert!(g[0] < 0.45);
        assert!(g.iter().all(|&x| (0.3..=0.8).contains(&x)));
        assert_eq!(sentence_gaps(&s, 0.45), g);
    }
}

#[cfg(test)]
mod differential {
    use super::*;
    use std::io::Write;
    use std::process::Stdio;
    #[test]
    #[ignore = "기준 커밋과 Python 필요"]
    fn python_differential_audio_rules_and_ffmpeg_filters() {
        let mut cases = Vec::new();
        let mut expected = Vec::new();
        let phrases = [
            "원고는 숫자를 읽어서 소리를 만들었습니다.",
            "화면 광고 정도 이렇게 하면 끝.",
            "좋은 방법을 고르는 기준은 간단합니다.",
            "끝까지 봐 주셔서 감사합니다.",
            "브랜드에 맞는 조합을 찾기도 쉽습니다.",
        ];
        for i in 0..120 {
            let text = format!(
                "{}\n버전 {i}.6 입니다. 질문인가요? 좋아요!",
                phrases[i % phrases.len()]
            );
            cases.push(json!(["split_sentences", [text]]));
            expected.push(json!(split_sentences(&text)));
            let words: Vec<String> = phrases[i % phrases.len()]
                .split_whitespace()
                .map(str::to_owned)
                .collect();
            cases.push(json!(["phrase_final", [words]]));
            expected.push(json!(phrase_final(&words)));
            cases.push(json!(["phrase_commas", [text]]));
            expected.push(json!(phrase_commas(&text)));
            let a = format!(
                "{}{}",
                "가나다 abc .,_".repeat(i % 25),
                phrases[i % phrases.len()]
            );
            let b = format!(
                "{}{}",
                "가다 abc .,\n".repeat(i % 25),
                phrases[(i + 1) % phrases.len()]
            );
            cases.push(json!(["score", [a, b]]));
            expected.push(json!(score(&a, &b)));
            let s = vec![text, phrases[(i + 2) % phrases.len()].to_owned()];
            let base = 0.25 + 0.01 * (i % 60) as f64;
            cases.push(json!(["sentence_gaps", [s, base]]));
            expected.push(json!(sentence_gaps(&s, base)));
        }
        for i in 0..60 {
            let mut env = vec![-15.0; 120];
            if i % 3 != 0 {
                let start = 30 + i;
                env[start..(start + 3 + i % 16)].fill(-60.0);
            }
            let bounds = [0.0, 0.45, 1.2];
            let finals = [i % 2 == 0, true];
            let pause = 0.07;
            cases.push(json!(["refine_cuts", [env, bounds, finals]]));
            expected.push(json!(refine_cuts(&env, &bounds, &finals, pause)));
            let bounds = [0.0, 0.40 + i as f64 * 0.01, 2.0, 3.0];
            let finals = [i % 2 == 0, true, true];
            let slow = 1.10 + i as f64 * 0.001;
            cases.push(json!(["rhythm_filter", [bounds, finals, slow]]));
            expected.push(json!(rhythm_filter(&bounds, &finals, slow, None)));
            let levels = [Some(-12.0), None, Some(-14.0 + i as f64 * 0.1), Some(-13.0)];
            cases.push(json!(["level_gains", [levels]]));
            expected.push(json!(level_gains(&levels, 0.5)));
        }
        let code = r#"import json,sys,subprocess
source=subprocess.check_output(['git','show','1012242f6c0539f4412c6d966c0ad887ed261c22:skills/meta-avatar/scripts/meta_avatar.py'],text=True)
g={'__name__':'old_avatar','__file__':'skills/meta-avatar/scripts/meta_avatar.py'}
exec(compile(source,g['__file__'],'exec'),g)
print(json.dumps([g[name](*args) for name,args in json.load(sys.stdin)],ensure_ascii=False))
"#;
        let mut child = Command::new("python3")
            .args(["-B", "-c", code])
            .current_dir(Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(&serde_json::to_vec(&cases).unwrap())
            .unwrap();
        let output = child.wait_with_output().unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let actual: Vec<Value> = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(actual.len(), 780);
        for (i, (old, new)) in actual.iter().zip(expected).enumerate() {
            assert_eq!(*old, new, "차등 사례 {i}: {}", cases[i]);
        }
        eprintln!("음성 계산·ffmpeg 필터 차등 {}건 중 차이 0건", actual.len());
    }
    #[test]
    #[ignore = "ffmpeg와 ffprobe 필요"]
    fn room_tone_wav_levels_and_track_duration() {
        let tmp = tempfile::tempdir().unwrap();
        let p = tmp.path().join("s.wav");
        silence(&p, 0.5).unwrap();
        assert!((crate::duration(&p).unwrap() - 0.5).abs() < 0.01);
        let env = wav_envelope(&p, 0.01).unwrap();
        let rms = 10.0
            * (env.iter().map(|x| 10_f64.powf(x / 10.0)).sum::<f64>() / env.len() as f64).log10();
        assert!((-70.0..-58.0).contains(&rms), "{rms}");
        assert_eq!(speech_level(&p).unwrap(), None);
        let mut parts = Vec::new();
        for i in 0..3 {
            let p = tmp.path().join(format!("p{i}.wav"));
            run(&[
                "ffmpeg",
                "-v",
                "error",
                "-y",
                "-f",
                "lavfi",
                "-i",
                "sine=f=440:r=44100:d=0.5",
                "-ac",
                "1",
                &path(&p),
            ])
            .unwrap();
            parts.push(p);
        }
        let out = build_track(&parts, &[0.2, 0.6], tmp.path(), "t.mp3", true, "tail").unwrap();
        assert!((crate::duration(&out).unwrap() - 3.2).abs() < 0.06);
        assert!(!tmp.path().join("_list.txt").exists());
        assert!(!tmp.path().join("_sil0.wav").exists());
    }
}

#[cfg(test)]
mod command_tests {
    use super::*;
    #[test]
    #[ignore = "기준 커밋과 Python 필요"]
    fn old_ffmpeg_trim_and_silence_argument_arrays() {
        let code = r#"import json,subprocess
source=subprocess.check_output(['git','show','1012242f6c0539f4412c6d966c0ad887ed261c22:skills/meta-avatar/scripts/meta_avatar.py'],text=True)
g={'__name__':'old_avatar','__file__':'skills/meta-avatar/scripts/meta_avatar.py'}
exec(compile(source,g['__file__'],'exec'),g)
a=[]
g['run']=lambda cmd,**kw:a.append(cmd)
g['trim_to_wav']('source.mp3','dest.wav')
for n in [0.0,0.3,0.6,0.45,1.0,2.5]:g['silence']('silence.wav',n)
print(json.dumps(a))
"#;
        let out = Command::new("python3")
            .args(["-B", "-c", code])
            .current_dir(Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap())
            .output()
            .unwrap();
        assert!(out.status.success());
        let old: Vec<Vec<String>> = serde_json::from_slice(&out.stdout).unwrap();
        let mut new = vec![trim_command(Path::new("source.mp3"), Path::new("dest.wav"))];
        for n in [0.0, 0.3, 0.6, 0.45, 1.0, 2.5] {
            new.push(silence_command(Path::new("silence.wav"), n));
        }
        assert_eq!(old, new);
    }
    #[cfg(unix)]
    #[test]
    fn failed_word_times_ignores_stale_file_and_cleans_directory() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let stale = tmp.path().join("w.json");
        fs::write(
            &stale,
            r#"{"segments":[{"words":[{"word":"stale","start":0,"end":1}]}]}"#,
        )
        .unwrap();
        let cmd = tmp.path().join("fake-whisper");
        fs::write(&cmd, "#!/bin/sh\nexit 1\n").unwrap();
        fs::set_permissions(&cmd, fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(
            word_times_with_command(Path::new("video.mp4"), tmp.path(), &cmd),
            None
        );
        assert_eq!(fs::read_dir(tmp.path()).unwrap().count(), 2);
        fs::write(&cmd,"#!/bin/sh\nwhile [ \"$#\" -gt 0 ]; do if [ \"$1\" = --output-dir ]; then shift; output=$1; fi; shift; done\nprintf '%s' '{\"segments\":[]}' > \"$output/w.json\"\n").unwrap();
        assert_eq!(
            word_times_with_command(Path::new("video.mp4"), tmp.path(), &cmd),
            Some(vec![])
        );
        assert_eq!(fs::read_dir(tmp.path()).unwrap().count(), 2);
    }
    #[test]
    fn normalizer_and_fish_defaults() {
        assert_eq!(fish_model(&json!({"fish_model":"s3-pro"})), "s3-pro");
        assert_eq!(fish_model(&json!({})), "s2.1-pro");
        assert_eq!(
            normalize_texts(&[
                "상담은 1회 받아봐.".into(),
                "24시간 안에".into(),
                "30% 빨라.".into()
            ]),
            vec!["상담은 일회 받아봐.", "스물네시간 안에", "삼십퍼센트 빨라."]
        );
        assert!(
            heard_score(
                "숫자 세개와 삼십퍼센트, 그리고 스물네시간을 제대로 읽는지 들어 보세요.",
                "숫자 3개와 30% 그리고 24시간을 제대로 읽는지 들어보세요."
            ) >= PASS
        );
        assert_eq!(
            phrase_final(&["좋은", "방법을", "작은", "차이로", "찾습니다."].map(str::to_owned)),
            vec![false, false, false, false, true]
        );
    }
}
