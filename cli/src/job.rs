use crate::{
    api, audio, config_dir, duration, helper, load_config, normalize,
    options::Options,
    read_json, read_optional,
    render::{self, Render, Spec, Video},
    resolve_person, round, secret, skill_dir, sync, write_json,
};
use anyhow::{Context, Result, bail, ensure};
use chrono::Local;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::Command,
};

fn show(v: &Value) -> String {
    match v {
        Value::Null => "None".into(),
        Value::String(s) => s.clone(),
        _ => v.to_string(),
    }
}
fn text(v: &Value) -> Result<&str> {
    v.as_str().context("필수 문자열 설정이 없습니다")
}
fn merge(target: &mut Value, source: Value) -> Result<()> {
    target
        .as_object_mut()
        .context("JSON 객체 필요")?
        .extend(source.as_object().context("JSON 객체 필요")?.clone());
    Ok(())
}
fn scene_seconds(job: &Value) -> Vec<f64> {
    job["sentences"]
        .as_array()
        .unwrap()
        .iter()
        .enumerate()
        .map(|(i, s)| {
            s["sec"].as_f64().unwrap()
                + job["gaps"][i]
                    .as_f64()
                    .unwrap_or_else(|| job["gap"].as_f64().unwrap())
        })
        .collect()
}
fn weak(job: &Value, check: bool) -> i32 {
    let mut status = 0;
    if check {
        for r in job["sentences"].as_array().unwrap() {
            if r["score"].as_f64().unwrap() < audio::PASS {
                eprintln!(
                    "[확인 필요] {:02} 점수 {} — 원고 「{}」 / 받아쓰기 「{}」",
                    r["i"].as_u64().unwrap(),
                    r["score"],
                    show(&r["tts"]),
                    show(&r["heard"])
                );
                status = 1;
            }
        }
    }
    status
}

struct Work<'a> {
    args: &'a Options,
    cfg: &'a Value,
    person: &'a Value,
    who: &'a str,
    audio: PathBuf,
    video: PathBuf,
    lines: Vec<String>,
    key: &'a str,
    jev: Option<String>,
}

impl Work<'_> {
    // 0.3에서 이미 접수한 영상은 당시 기록된 입력과 원고를 대조한 뒤에만 이어받는다.
    fn legacy_state(&self, engine: &str, aspect: &str, avatar: &str) -> Result<Option<Value>> {
        let file = self.video.join("job.json");
        if !file.try_exists()? {
            return Ok(None);
        }
        for entry in fs::read_dir(&self.video)? {
            if entry?.file_name().to_string_lossy().starts_with(".render-") {
                return Ok(None);
            }
        }
        let mut old = read_json(&file)?;
        let a = self.args;
        if !old["video_id"].is_string()
            || old["engine"] != engine
            || old["aspect"] != aspect
            || old["voice"] != self.person["fish_voice"]
            || old["person"] != self.who
            || old["gap"] != a.gap
            || old["scenes"].is_array() == a.no_gestures
            || old["rest_prompt"] != render::rest(self.cfg).is_some()
            || (old["outfit"].is_null() && old["avatar"] != avatar)
            || (a.outfit == "none" && old["outfit"].is_object())
            || (!matches!(a.outfit.as_str(), "auto" | "none")
                && old["outfit"]["outfit"] != a.outfit)
        {
            return Ok(None);
        }
        let original = read_optional(&self.audio.join("sentences.json"))?;
        let items = original
            .as_array()
            .context("이전 영상의 sentences.json을 확인할 수 없어 재요청을 중단합니다")?;
        if items.len() != self.lines.len()
            || items
                .iter()
                .zip(&self.lines)
                .any(|(v, s)| v["script"] != s.as_str())
        {
            return Ok(None);
        }
        ensure!(
            items
                .iter()
                .enumerate()
                .all(|(i, s)| s["tts"] == old["sentences"][i]["tts"]),
            "음성과 영상의 원고 기록이 다릅니다"
        );
        let fix = old["scenes"]
            .as_array()
            .is_some_and(|v| v.iter().any(|s| s.get("refixed").is_some()));
        let id = old["video_id"].take();
        old["audio"] = json!(self.audio.join("vo.mp3"));
        old.as_object_mut().unwrap().retain(|k, _| {
            !matches!(
                k.as_str(),
                "video_id"
                    | "video"
                    | "video_heygen"
                    | "video_sec"
                    | "av_sync"
                    | "lipsync"
                    | "lipsync_sheet"
                    | "relipsync"
                    | "telegram_message_id"
                    | "telegram_sheet_id"
            )
        });
        Ok(Some(json!({"video_id":id,"job":old,"fix":fix})))
    }

    fn prepare(&self, job: &mut Value, parts: &[PathBuf], gestures: &Value) -> Result<()> {
        let a = self.args;
        let aspect = show(&job["aspect"]);
        let studio = !a.no_gestures;
        if studio && aspect == "9:16" && self.person["portrait"] == false && a.avatar.is_none() {
            bail!(
                "{} 아바타는 가로 사진뿐이라 장면 방식(studio)에서 세로로 넣으면 위아래가 빈다 — --aspect 16:9 로 만들거나 --no-gestures 로 한 영상(잘라 채움)으로 만든다",
                self.who
            );
        }
        let mut looks = if a.avatar.is_none() {
            self.person["looks"].as_array().cloned().unwrap_or_default()
        } else {
            vec![]
        };
        if looks.is_empty() {
            looks.push(job["avatar"].clone());
        }
        let script = self.lines.join("\n");
        if a.outfit != "none" && a.avatar.is_none() {
            if let Some(base) = self.person["restyle_base"]
                .as_str()
                .filter(|s| !s.is_empty())
            {
                if let Some(mut choice) = render::choose(&script, &a.outfit, self.jev.as_deref())? {
                    let look = render::ensure_look(self.key, base, &choice, &aspect, &self.video)?;
                    println!(
                        "  복장 {}/{}(Jev {}·{}) — {} → look {look}",
                        show(&choice["profession"]),
                        show(&choice["outfit"]),
                        show(&choice["job_conf"]),
                        show(&choice["outfit_conf"]),
                        show(&choice["ko"])
                    );
                    looks = vec![json!(look)];
                    job["avatar"] = json!(look);
                    choice["look"] = json!(look);
                    job["outfit"] = choice;
                }
            } else {
                eprintln!(
                    "[복장] {} 는 restyle_base(내 HeyGen 계정 소유 아바타)가 없어 복장을 바꾸지 않는다 — 공개 아바타는 옷을 바꿀 수 없다(HeyGen 404)",
                    self.who
                );
            }
        }
        if !studio {
            return Ok(());
        }
        let groups = render::groups(&scene_seconds(job));
        let mut texts = vec![];
        let mut tracks = vec![];
        for (j, group) in groups.iter().enumerate() {
            let wavs: Vec<_> = group.iter().map(|&i| parts[i].clone()).collect();
            let gaps: Vec<_> = group
                .iter()
                .map(|&i| job["gaps"][i].as_f64().unwrap_or(a.gap))
                .collect();
            let end = if j + 1 == groups.len() { "tail" } else { "gap" };
            tracks.push(audio::build_track(
                &wavs,
                &gaps,
                &self.audio,
                &format!("scene{j:02}.mp3"),
                j == 0,
                end,
            )?);
            texts.push(
                group
                    .iter()
                    .map(|&i| self.lines[i].as_str())
                    .collect::<Vec<_>>()
                    .join(" "),
            );
        }
        let picks = api::pick_gestures(&texts, &script, gestures, self.jev.as_deref());
        let only = a
            .gesture_only
            .as_deref()
            .filter(|s| !s.is_empty())
            .map(|s| {
                s.split(',')
                    .map(|x| x.trim().parse::<i64>())
                    .collect::<Result<Vec<_>, _>>()
            })
            .transpose()?;
        let mut scenes = vec![];
        for (j, (g, c)) in picks.iter().enumerate() {
            let name = only
                .as_ref()
                .is_none_or(|o| o.contains(&(j as i64 + 1)))
                .then_some(g);
            let sec = round(duration(&tracks[j])?, 2);
            let sc = json!({"sentences":groups[j],"text":texts[j],"gesture":name,"jev":g,"confidence":c,"look":looks[j%looks.len()],"sec":sec});
            println!(
                "  장면{} {sec:?}초 · {}({c:?}) · {}",
                j + 1,
                show(&sc["gesture"]),
                texts[j].chars().take(40).collect::<String>()
            );
            scenes.push(sc);
        }
        job["scenes"] = json!(scenes);
        Ok(())
    }

    fn video(&self, job: &mut Value, state_path: &Path, state: &Value, status: i32) -> Result<i32> {
        let studio = !self.args.no_gestures;
        let audio = if studio {
            (0..job["scenes"].as_array().context("장면 기록 없음")?.len())
                .map(|j| self.audio.join(format!("scene{j:02}.mp3")))
                .collect::<Vec<_>>()
        } else {
            vec![self.audio.join("vo.mp3")]
        };
        let (engine, aspect) = (show(&job["engine"]), show(&job["aspect"]));
        let title = format!("{} {}", self.who, self.args.topic);
        let spec = Spec {
            engine: &engine,
            aspect: &aspect,
            title: &title,
            rest: render::rest(self.cfg),
        };
        let g = render::gestures()?;
        let request = Render {
            key: self.key,
            spec,
            audio: &audio,
            gestures: &g,
            dir: &self.video,
            state_path,
        };
        let label = if studio {
            format!("(장면 {}개·제스처)", audio.len())
        } else {
            String::new()
        };
        println!("[2/4] HeyGen 렌더{label} — {engine} · {aspect}");
        let mut fix = state["fix"] == true;
        let mut id = if let Some(id) = state["video_id"].as_str() {
            id.to_owned()
        } else {
            request.submit(job, false)?
        };
        let times = scene_seconds(job);
        let mut previous = None;
        let (video, results, bad) = loop {
            let mut v = request.finish(id, studio, fix, &times)?;
            if !fix {
                println!("영상 {:.1}초 → {}", v.seconds, v.file.display());
            }
            (v.file, v.ranges, job["av_sync"]) = sync::av_sync(self.cfg, &v.file, &v.ranges)?;
            if !fix {
                let info = &job["av_sync"];
                let measures = info["syncnet"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|p| format!("({}, {})", p[0], p[1]))
                    .collect::<Vec<_>>()
                    .join(", ");
                println!(
                    "  싱크 보정 — 화면 {}프레임 늦춤({} [{measures}])",
                    info["delay_frames"],
                    show(&info["basis"])
                );
                println!(
                    "[3/4] 립싱크 검사 — 장면마다 정면 얼굴(검출률 80% 이상)이 관문, 입 벌림 비·상관은 경고"
                );
            }
            let mut args = vec!["check".into(), v.file.display().to_string()];
            args.extend(v.ranges.iter().map(|(a, b)| format!("{a:.2}-{b:.2}")));
            let results = lipsync(&args)
                .filter(|v| {
                    v.as_array().is_some_and(|r| {
                        r.len() == args.len() - 2 && r.iter().all(|x| x["pass"].is_boolean())
                    })
                })
                .or(previous);
            let Some(res) = results else {
                record_video(job, &v, json!("미실행"))?;
                write_json(&self.video.join("job.json"), job)?;
                eprintln!(
                    "립싱크 검사 미실행 — uv·mediapipe 를 확인하고 다시 돌린다. 영상은 보내지 않는다."
                );
                return Ok(4);
            };
            let bad = res
                .as_array()
                .unwrap()
                .iter()
                .enumerate()
                .filter_map(|(i, r)| (r["pass"] != true).then_some(i))
                .collect::<Vec<_>>();
            let first = job["scenes"][0]["look"].clone();
            if fix
                || !studio
                || !bad.iter().any(|&i| {
                    job["scenes"][i]["look"] != first || job["scenes"][i]["gesture"].is_string()
                })
            {
                break (v, res, bad);
            }
            eprintln!(
                "  관문 실패 장면 {:?} — 정면 아바타·제스처 없음으로 한 번 다시 렌더",
                one_based(&bad)
            );
            for &i in &bad {
                let sc = &mut job["scenes"][i];
                sc["look"] = first.clone();
                sc["gesture"] = Value::Null;
                sc["refixed"] = res[i]["reason"].clone();
            }
            previous = Some(res);
            fix = true;
            id = request.submit(job, true)?;
        };
        for (i, r) in results.as_array().unwrap().iter().enumerate() {
            let mark = if r["pass"] == true {
                "통과"
            } else {
                "실패"
            };
            let mut extra = String::new();
            for (k, prefix) in [("reason", " · "), ("warn", " · 경고: ")] {
                if let Some(s) = r[k].as_str().filter(|s| !s.is_empty()) {
                    extra.push_str(prefix);
                    extra.push_str(s);
                }
            }
            println!(
                "  구간{} {mark} · 검출 {} · 말/쉼 {} · 상관 {}{extra}",
                i + 1,
                show(&r["detect"]),
                show(&r["ratio"]),
                show(&r["corr"])
            );
        }
        record_video(job, &video, results)?;
        let mut out = video.file;
        if bad.is_empty()
            && self
                .args
                .relipsync
                .as_deref()
                .or(self.cfg["relipsync"].as_str())
                == Some("latentsync")
        {
            println!(
                "  립싱크 보정(LatentSync, 로컬) — 입 모양만 다시 맞춘다. 30초에 수십 분 걸린다"
            );
            job["relipsync"] = json!("진행 중");
            write_json(&self.video.join("job.json"), job)?;
            let (new, info) = sync::try_relip(self.cfg, &out, &self.audio);
            if new != out {
                println!(
                    "  보정본 {} ({}초 · 창 {}개)",
                    new.display(),
                    info["sec"],
                    info["windows"]
                );
            } else {
                eprintln!(
                    "  보정 건너뜀 — {}",
                    show(info.get("skipped").unwrap_or(&info["error"]))
                );
            }
            merge(
                job,
                json!({"video_heygen":out,"video":new,"relipsync":info}),
            )?;
            out = new;
        }
        self.sheet(job, &out, &bad, status)
    }

    fn sheet(&self, job: &mut Value, out: &Path, bad: &[usize], mut status: i32) -> Result<i32> {
        let log = Command::new("ffmpeg")
            .args(["-hide_banner", "-i"])
            .arg(out)
            .args(["-af", "silencedetect=n=-40dB:d=0.3", "-f", "null", "-"])
            .output()?
            .stderr;
        let words = audio::word_times(out, &self.audio).unwrap_or_else(|| {
            eprintln!("  [시트] 최종 영상 받아쓰기 실패 — 쉼만 찍는다");
            vec![]
        });
        let pauses = sync::pause_mids(&String::from_utf8_lossy(&log), duration(out)?);
        let sheet = self.video.join("lipsync-sheet.jpg");
        let mut args = vec![
            "sheet".into(),
            out.display().to_string(),
            sheet.display().to_string(),
        ];
        args.extend(
            sync::sheet_times(&words, &pauses)
                .iter()
                .map(|(t, k)| format!("{k}:{t:.2}")),
        );
        if let Some(summary) = lipsync(&args).filter(|s| s["text"].is_string() && sheet.is_file()) {
            println!(
                "  입 모양 시트 {} — {}",
                sheet.display(),
                show(&summary["text"])
            );
            job["lipsync_sheet"] = json!({"path":sheet});
            merge(&mut job["lipsync_sheet"], summary)?;
        } else {
            eprintln!(
                "입 모양 시트를 만들지 못했다 — 립싱크 검사 미실행으로 본다. 영상은 보내지 않는다."
            );
            job["lipsync_sheet"] = json!("미실행");
            status = 4;
        }
        if !bad.is_empty() {
            eprintln!(
                "립싱크 관문 실패 장면 {:?} — 영상은 보내지 않는다. 원인을 고치고 다시 만든다.",
                one_based(bad)
            );
            return Ok(3);
        }
        if status <= 1
            && let Some(caption) = &self.args.telegram
        {
            let (w, h) = match job["aspect"].as_str() {
                Some("9:16") => (1080, 1920),
                Some("16:9") => (1920, 1080),
                _ => (1080, 1080),
            };
            let default = format!("{} · {}", self.who, self.args.topic);
            job["telegram_message_id"] = api::telegram_video(
                self.cfg,
                out,
                if caption.is_empty() {
                    &default
                } else {
                    caption
                },
                w,
                h,
            )?;
            job["telegram_sheet_id"] = api::telegram_photo(
                self.cfg,
                &sheet,
                &format!(
                    "입 모양 시트 — {} (PAUSE=문장 사이 쉼·M/B/P=ㅁ·ㅂ·ㅍ 시작, 둘 다 입이 닫혀야 정상)",
                    show(&job["lipsync_sheet"]["text"])
                ),
            )?;
            println!(
                "[4/4] 텔레그램 전송 영상 {} · 시트 {}",
                job["telegram_message_id"], job["telegram_sheet_id"]
            );
        }
        Ok(status)
    }
}

fn one_based(bad: &[usize]) -> Vec<usize> {
    bad.iter().map(|i| i + 1).collect()
}
fn record_video(job: &mut Value, v: &Video, res: Value) -> Result<()> {
    merge(
        job,
        json!({"video_id":v.id,"video":v.file,"video_sec":v.seconds,"lipsync":res}),
    )
}
fn lipsync(args: &[String]) -> Option<Value> {
    helper("lipsync-check", args, 1800)
        .map_err(|e| eprintln!("[립싱크] {e}"))
        .ok()
}

pub fn run(a: Options) -> Result<i32> {
    let cfg = load_config()?;
    if let Some(mount) = cfg["require_mount"].as_str().filter(|s| !s.is_empty()) {
        ensure!(
            Path::new(mount).is_dir(),
            "저장 위치에 필요한 {mount} 가 연결돼 있지 않다(config.json require_mount)"
        );
    }
    let mut registry = read_json(&skill_dir().join("people.json"))?;
    merge(
        &mut registry,
        read_optional(&config_dir().join("people.json"))?,
    )?;
    let (who, p) = resolve_person(&registry, a.person.as_deref())?;
    let avatar = a
        .avatar
        .as_deref()
        .or_else(|| p["heygen_avatar"].as_str())
        .or_else(|| p["fallback_avatar"].as_str())
        .context("아바타 없음")?;
    let engine = a
        .engine
        .as_deref()
        .or_else(|| p["engine"].as_str())
        .context("렌더 엔진 없음")?;
    let aspect = a
        .aspect
        .as_deref()
        .or_else(|| p["aspect"].as_str())
        .unwrap_or("9:16");
    if !p["heygen_avatar"].is_string() && a.avatar.is_none() {
        eprintln!(
            "[알림] {who} 본인 HeyGen 아바타가 없어 대역({})을 쓴다",
            show(&p["fallback_avatar_name"])
        );
    }
    let fish = secret("FISH_AUDIO_API_KEY", &cfg);
    let key = secret("HEYGEN_API_KEY", &cfg);
    ensure!(
        fish.is_some() && (a.audio_only || key.is_some()),
        "FISH_AUDIO_API_KEY·HEYGEN_API_KEY 가 필요하다(환경변수 또는 config.json env_file)"
    );
    let lines =
        audio::split_sentences(&fs::read_to_string(&a.script).with_context(|| a.script.clone())?);
    ensure!(!lines.is_empty(), "원고가 비었다");
    for name in [a.topic.as_str(), engine, aspect] {
        ensure!(
            !name.contains(['/', '\\', '\n', '\r']),
            "파일 이름에 경로 구분자나 줄바꿈을 쓸 수 없다"
        );
    }
    let stamp = format!("{}-{}", Local::now().format("%Y-%m-%d"), a.topic);
    let work = Work {
        args: &a,
        cfg: &cfg,
        person: p,
        who,
        audio: Path::new(text(&cfg["output_audio_dir"])?).join(&stamp),
        video: Path::new(text(&cfg["output_video_dir"])?).join(&stamp),
        lines,
        key: key.as_deref().unwrap_or_default(),
        jev: secret("JEV_API_KEY", &cfg),
    };
    fs::create_dir_all(&work.audio)?;
    let mut script = fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(false)
        .open(work.audio.join("script.txt"))?;
    script
        .try_lock()
        .context("같은 작업을 이미 실행 중입니다")?;
    let rhythm = if a.no_rhythm {
        None
    } else {
        audio::rhythm_params(&cfg)
    };
    let input = json!([
        normalize::NORMALIZER_VERSION,
        who,
        p["fish_voice"],
        audio::fish_model(p),
        p["looks"],
        p["restyle_base"],
        avatar,
        a.avatar,
        engine,
        aspect,
        a.gap,
        a.no_check,
        rhythm,
        a.no_gestures,
        a.gesture_only,
        a.outfit,
        render::rest(&cfg),
        work.lines
    ]);
    let digest = Sha256::digest(serde_json::to_vec(&input)?);
    let state_path = work.video.join(format!(".render-{digest:x}.json"));
    let saved = if a.audio_only {
        None
    } else if state_path.try_exists()? {
        Some(read_json(&state_path)?)
    } else {
        let legacy = work.legacy_state(engine, aspect, avatar)?;
        if let Some(s) = &legacy {
            write_json(&state_path, s)?;
        }
        legacy
    };
    let resume = saved.is_some();
    let state = saved.unwrap_or(Value::Null);
    let mut job;
    let mut parts = vec![];
    let mut status;
    if resume {
        ensure!(
            state["video_id"].as_str().is_some_and(|s| !s.is_empty())
                && state["job"]["sentences"].is_array(),
            "렌더 접수 여부 불명 — 중복 과금 방지를 위해 HeyGen에서 접수 결과를 확인하세요 ({})",
            state_path.display()
        );
        job = state["job"].clone();
        ensure!(
            job["engine"] == engine
                && job["aspect"] == aspect
                && job["gap"] == a.gap
                && job["person"] == who
                && job["voice"] == p["fish_voice"]
                && job["sentences"]
                    .as_array()
                    .is_some_and(|rows| rows.len() == work.lines.len()
                        && rows.iter().enumerate().all(|(i, r)| r["i"] == i
                            && r["sec"].is_number()
                            && r["score"].is_number()))
                && (a.no_gestures || job["scenes"].as_array().is_some_and(|s| !s.is_empty())),
            "렌더 상태 파일이 손상되었거나 입력과 일치하지 않습니다 ({})",
            state_path.display()
        );
        status = weak(&job, !a.no_check);
    } else {
        script.set_len(0)?;
        writeln!(script, "{}", work.lines.join("\n"))?;
        println!(
            "[1/4] Fish 합성 — {who} · 문장 {}개 · 쉼 {:?}초",
            work.lines.len(),
            a.gap
        );
        ensure!(p["fish_voice"].is_string(), "fish_voice 없음");
        let report;
        (parts, report) = audio::make_audio(
            &work.lines,
            p,
            fish.as_deref().unwrap(),
            &work.audio,
            !a.no_check,
            rhythm,
        )?;
        let gaps = audio::sentence_gaps(&work.lines, a.gap);
        let audio = audio::build_track(&parts, &gaps, &work.audio, "vo.mp3", true, "tail")?;
        let secs = duration(&audio)?;
        job = json!({"person":who,"voice":p["fish_voice"],"avatar":avatar,"engine":engine,"aspect":aspect,"gap":a.gap,"gaps":gaps,"rest_prompt":render::rest(&cfg).is_some(),"audio":audio,"audio_sec":round(secs,2),"sentences":report});
        println!("음성 {secs:.1}초 → {}", audio.display());
        status = weak(&job, !a.no_check);
        write_json(&work.audio.join("job.json"), &job)?;
        if !a.audio_only {
            fs::create_dir_all(&work.video)?;
            work.prepare(&mut job, &parts, &render::gestures()?)?;
        }
    }
    if !a.audio_only {
        status = work.video(&mut job, &state_path, &state, status)?;
        if job["lipsync"] == "미실행" {
            return Ok(4);
        }
    }
    for wav in parts {
        fs::remove_file(wav)?;
    }
    let path = if a.audio_only {
        &work.audio
    } else {
        &work.video
    }
    .join("job.json");
    write_json(&path, &job)?;
    println!("기록 {}", path.display());
    Ok(status)
}
