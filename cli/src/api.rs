use anyhow::{Context, Result, bail, ensure};
use serde_json::{Map, Value, json};
use std::{
    fs,
    io::{self, Read, Write},
    path::Path,
    process::Command,
    time::Duration,
};

const JEV_URL: &str = "https://api.typesafe.ai/v1/systemone";
const MODEL: &str = "jev-latest";

fn endpoint(url: &str) -> Result<String> {
    #[cfg(debug_assertions)]
    if let Ok(base) = std::env::var("META_AVATAR_TEST_SERVER") {
        let authority = base
            .strip_prefix("http://127.0.0.1:")
            .context("시험 서버는 http://127.0.0.1:PORT 형식이어야 한다")?;
        ensure!(
            authority.parse::<u16>().is_ok(),
            "시험 서버 포트가 올바르지 않다"
        );
        let tail = url.split_once("://").map(|(_, v)| v).unwrap_or(url);
        let path = tail.find('/').map(|i| &tail[i..]).unwrap_or("/");
        return Ok(format!("{base}{path}"));
    }
    Ok(url.to_owned())
}

fn request(
    url: &str,
    method: &str,
    headers: &[(&str, String)],
    body: Option<&[u8]>,
    timeout: Duration,
) -> Result<(u16, Vec<u8>)> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .timeout_connect(Some(timeout))
        .timeout_per_read(Some(timeout))
        .timeout_per_write(Some(timeout))
        .build()
        .into();
    let mut builder = ureq::http::Request::builder().method(method).uri(url);
    for (name, value) in headers {
        builder = builder.header(*name, value);
    }
    let req = builder.body(body.unwrap_or_default())?;
    let mut response = agent.run(req)?;
    let status = response.status().as_u16();
    let mut data = Vec::new();
    response.body_mut().as_reader().read_to_end(&mut data)?;
    Ok((status, data))
}

pub fn download(url: &str, out: &Path) -> Result<()> {
    let (status, data) = request(&endpoint(url)?, "GET", &[], None, Duration::from_secs(300))?;
    ensure!(status < 400, "다운로드 HTTP {status}");
    fs::write(out, data)?;
    Ok(())
}

fn fish_at(url: &str, key: &str, voice: &str, text: &str, out: &Path, model: &str) -> Result<()> {
    let body = serde_json::to_vec(
        &json!({"text":text,"reference_id":voice,"format":"mp3","prosody":{"speed":1.0}}),
    )?;
    let (status, data) = request(
        url,
        "POST",
        &[
            ("Authorization", format!("Bearer {key}")),
            ("Content-Type", "application/json".into()),
            ("model", model.into()),
        ],
        Some(&body),
        Duration::from_secs(180),
    )?;
    ensure!(status < 400, "Fish HTTP {status}");
    ensure!(
        data.len() >= 2000,
        "Fish 응답이 너무 작다({}B): {text}",
        data.len()
    );
    fs::write(out, data)?;
    Ok(())
}
pub fn fish_tts(key: &str, voice: &str, text: &str, out: &Path, model: &str) -> Result<()> {
    fish_at(
        &endpoint("https://api.fish.audio/v1/tts")?,
        key,
        voice,
        text,
        out,
        model,
    )
}

fn heygen_at(
    base: &str,
    key: &str,
    method: &str,
    path: &str,
    body: Option<&Value>,
) -> Result<Value> {
    let data = body.map(serde_json::to_vec).transpose()?;
    let (status, response) = request(
        &format!("{base}{path}"),
        method,
        &[
            ("X-Api-Key", key.into()),
            ("Content-Type", "application/json".into()),
        ],
        data.as_deref(),
        Duration::from_secs(120),
    )?;
    if status >= 400 {
        bail!(
            "HeyGen {method} {path} {status}: {}",
            String::from_utf8_lossy(&response)
                .chars()
                .take(400)
                .collect::<String>()
                .replace(key, "<API_KEY>")
        );
    }
    Ok(serde_json::from_slice(&response)?)
}
pub fn heygen(key: &str, method: &str, path: &str, body: Option<&Value>) -> Result<Value> {
    let url = endpoint(&format!("https://api.heygen.com{path}"))?;
    let base = url.strip_suffix(path).unwrap_or(&url);
    heygen_at(base, key, method, path, body)
}

pub fn heygen_upload(key: &str, path: &Path) -> Result<String> {
    upload_at(&endpoint("https://api.heygen.com/v3/assets")?, key, path)
}
fn upload_at(url: &str, key: &str, path: &Path) -> Result<String> {
    let mut headers = tempfile::NamedTempFile::new()?;
    writeln!(headers, "X-Api-Key: {key}")?;
    let output = Command::new("curl")
        .args(["-s", "-X", "POST", "-H"])
        .arg(format!("@{}", headers.path().display()))
        .arg("-F")
        .arg(format!("file=@{};type=audio/mpeg", path.display()))
        .arg(url)
        .output()?;
    ensure!(output.status.success(), "HeyGen 업로드 curl 실패");
    let data: Value = serde_json::from_slice(&output.stdout)?;
    if data.get("data").is_none_or(Value::is_null) {
        bail!(
            "HeyGen 업로드 실패: {}",
            String::from_utf8_lossy(&output.stdout)
                .chars()
                .take(300)
                .collect::<String>()
                .replace(key, "<API_KEY>")
        );
    }
    Ok(data["data"]["asset_id"]
        .as_str()
        .context("HeyGen asset_id 없음")?
        .into())
}

fn telegram_creds(cfg: &Value) -> Result<(String, String)> {
    let tg = &cfg["telegram"];
    let tok = crate::secret("TELEGRAM_BOT_TOKEN", tg).filter(|s| !s.is_empty());
    let chat = std::env::var("TELEGRAM_CHAT_ID")
        .ok()
        .filter(|s| !s.is_empty())
        .or_else(|| {
            tg.get("chat_id").filter(|v| !v.is_null()).map(|v| {
                v.as_str()
                    .map(str::to_owned)
                    .unwrap_or_else(|| v.to_string())
            })
        });
    match (tok, chat) {
        (Some(t), Some(c)) => Ok((t, c)),
        _ => bail!(
            "텔레그램 설정 없음 — TELEGRAM_BOT_TOKEN·TELEGRAM_CHAT_ID 또는 config.json telegram.env_file·chat_id"
        ),
    }
}
#[allow(clippy::too_many_arguments)]
fn telegram_send(
    tok: &str,
    chat: &str,
    method: &str,
    field: &str,
    path: &Path,
    mime: &str,
    caption: &str,
    extra: &[String],
) -> Result<Value> {
    telegram_send_at(
        &endpoint(&format!("https://api.telegram.org/bot{tok}/{method}"))?,
        tok,
        chat,
        method,
        field,
        path,
        mime,
        caption,
        extra,
    )
}
#[allow(clippy::too_many_arguments)]
fn telegram_send_at(
    url: &str,
    tok: &str,
    chat: &str,
    method: &str,
    field: &str,
    path: &Path,
    mime: &str,
    caption: &str,
    extra: &[String],
) -> Result<Value> {
    let mut config = tempfile::NamedTempFile::new()?;
    // curl 설정 구문이 새 줄이나 따옴표를 해석하지 않도록 막는다.
    ensure!(
        !tok.chars().any(|c| c == '"' || c == '\\' || c.is_control()),
        "TELEGRAM_BOT_TOKEN 형식이 올바르지 않다"
    );
    writeln!(config, "url = \"{}\"", url)?;
    let output = Command::new("curl")
        .args(["-s", "--max-time", "300", "-K"])
        .arg(config.path())
        .arg("-F")
        .arg(format!("chat_id={chat}"))
        .arg("-F")
        .arg(format!("{field}=@{};type={mime}", path.display()))
        .args(extra)
        .arg("--form-string")
        .arg(format!("caption={caption}"))
        .output()?;
    ensure!(
        output.status.success(),
        "텔레그램 {method} curl 실패(코드 {})",
        output.status.code().unwrap_or(-1)
    );
    let data: Value = serde_json::from_slice(&output.stdout)?;
    ensure!(
        data["ok"].as_bool() == Some(true),
        "텔레그램 {method} 실패: {}",
        data["description"]
            .as_str()
            .unwrap_or("None")
            .replace(tok, "<TELEGRAM_BOT_TOKEN>")
    );
    Ok(data["result"]["message_id"].clone())
}
pub fn telegram_video(cfg: &Value, path: &Path, caption: &str, w: u32, h: u32) -> Result<Value> {
    let (tok, chat) = telegram_creds(cfg)?;
    let small = path.to_string_lossy().replace(".mp4", ".tg.mp4");
    let output = Command::new("ffmpeg")
        .args(["-v", "error", "-y", "-i"])
        .arg(path)
        .args([
            "-c:v",
            "libx264",
            "-crf",
            "25",
            "-preset",
            "medium",
            "-pix_fmt",
            "yuv420p",
            "-movflags",
            "+faststart",
            "-c:a",
            "aac",
            "-b:a",
            "128k",
        ])
        .arg(&small)
        .output()?;
    ensure!(
        output.status.success(),
        "ffmpeg 실패: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let result = telegram_send(
        &tok,
        &chat,
        "sendVideo",
        "video",
        Path::new(&small),
        "video/mp4",
        caption,
        &[
            "-F".into(),
            format!("width={w}"),
            "-F".into(),
            format!("height={h}"),
            "-F".into(),
            "supports_streaming=true".into(),
        ],
    );
    fs::remove_file(small)?;
    result
}
pub fn telegram_photo(cfg: &Value, path: &Path, caption: &str) -> Result<Value> {
    let (tok, chat) = telegram_creds(cfg)?;
    telegram_send(
        &tok,
        &chat,
        "sendPhoto",
        "photo",
        path,
        "image/jpeg",
        caption,
        &[],
    )
}

fn valid_key(raw: &str) -> Result<&str> {
    let key = raw.trim();
    ensure!(!key.is_empty(), "JEV_API_KEY 가 비어 있다");
    ensure!(
        key.bytes().all(|b| b.is_ascii() && !b.is_ascii_control()),
        "JEV_API_KEY 에 헤더로 쓸 수 없는 문자가 있다(길이 {}). 붙여넣기 중 개행·공백이 끼었는지 확인하라 — 값은 로그에 싣지 않는다",
        key.chars().count()
    );
    Ok(key)
}
fn scrub(msg: &str, key: &str) -> String {
    let mut s = msg.replace(key, "<JEV_API_KEY>");
    for chunk in [
        key.chars().take(12).collect::<String>(),
        key.chars()
            .rev()
            .take(12)
            .collect::<String>()
            .chars()
            .rev()
            .collect(),
    ] {
        if chunk.chars().count() >= 8 {
            s = s.replace(&chunk, "<JEV_API_KEY>")
        }
    }
    s
}
fn defang(state: &Value) -> Value {
    match state {
        Value::String(s) => json!(s.replace('/', "∕").replace("${", "$ {")),
        Value::Array(a) => Value::Array(a.iter().map(defang).collect()),
        Value::Object(m) => Value::Object(m.iter().map(|(k, v)| (k.clone(), defang(v))).collect()),
        _ => state.clone(),
    }
}
fn load_jev_key() -> Result<String> {
    if let Ok(key) = std::env::var("JEV_API_KEY")
        && !key.trim().is_empty()
    {
        return Ok(key.trim().into());
    }
    let path = crate::skill_dir().join(".env");
    if let Ok(text) = fs::read_to_string(path) {
        for line in text.lines() {
            if let Some(value) = line.trim().strip_prefix("JEV_API_KEY=") {
                return Ok(value.trim().trim_matches(['\'', '"']).into());
            }
        }
    }
    bail!("JEV_API_KEY 없음 (환경변수 또는 .env)")
}
#[allow(clippy::too_many_arguments)]
fn ask_at(
    url: &str,
    state: &Value,
    questions: &Value,
    model: &str,
    timeout: Duration,
    key: &str,
    assets: Option<&Value>,
    sleep: &mut dyn FnMut(Duration),
) -> Result<Value> {
    if questions.as_object().is_some_and(Map::is_empty) {
        return Ok(json!({}));
    }
    let key = valid_key(key)?;
    let mut state = state.clone();
    let mut defanged = false;
    let mut last = String::new();
    for attempt in 0..3 {
        let mut body = json!({"state":state,"model":model,"questions":questions});
        let mut headers = vec![
            ("Authorization", format!("Bearer {key}")),
            ("Content-Type", "application/json".into()),
            ("User-Agent", "jev-client/1.0 (+https://typesafe.ai)".into()),
        ];
        if let Some(assets) = assets.filter(|v| !v.is_null() && **v != json!({})) {
            body["assets"] = assets.clone();
            headers.push(("TypeSafe-Danger-Zone-Images", "true".into()));
        }
        let result = request(
            url,
            "POST",
            &headers,
            Some(&serde_json::to_vec(&body)?),
            timeout,
        );
        match result {
            Ok((status, response)) => {
                if status >= 400 {
                    let detail = String::from_utf8_lossy(&response)
                        .chars()
                        .take(400)
                        .collect::<String>();
                    if status == 403 && detail.trim_start().starts_with('<') && !defanged {
                        state = defang(&state);
                        defanged = true;
                        continue;
                    }
                    last = scrub(&format!("HTTP {status}: {detail}"), key);
                    if ![429, 529].contains(&status) || attempt == 2 {
                        bail!("{last}");
                    }
                } else {
                    match serde_json::from_slice::<Value>(&response) {
                        Ok(payload) => {
                            return Ok(payload
                                .get("answers")
                                .filter(|v| !v.is_null())
                                .cloned()
                                .unwrap_or_else(|| json!({})));
                        }
                        Err(e) => last = scrub(&format!("JSONDecodeError: {e}"), key),
                    }
                }
            }
            Err(e) => last = scrub(&e.to_string(), key),
        }
        if attempt == 2 {
            bail!("{last}");
        }
        sleep(Duration::from_secs_f64(1.5 * 2f64.powi(attempt)));
    }
    bail!(
        "{}",
        if last.is_empty() {
            "알 수 없는 실패"
        } else {
            &last
        }
    )
}
fn ask(
    state: &Value,
    questions: &Value,
    model: &str,
    timeout: Duration,
    key: Option<&str>,
    assets: Option<&Value>,
) -> Result<Value> {
    if questions.as_object().is_some_and(Map::is_empty) {
        return Ok(json!({}));
    }
    let key = key
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .map(Ok)
        .unwrap_or_else(load_jev_key)?;
    ask_at(
        &endpoint(JEV_URL)?,
        state,
        questions,
        model,
        timeout,
        &key,
        assets,
        &mut std::thread::sleep,
    )
}
fn choice_of(answers: &Value, key: &str) -> (Option<String>, f64) {
    let a = &answers[key];
    if a["type"] != "choice" {
        return (None, 0.0);
    };
    let Some(choice) = a.get("choice") else {
        return (None, 0.0);
    };
    let confidence = match a.get("confidence") {
        None | Some(Value::Null) => 0.0,
        Some(Value::String(s)) => match s.parse() {
            Ok(v) => v,
            Err(_) => return (None, 0.0),
        },
        Some(v) => match v.as_f64() {
            Some(v) => v,
            None => return (None, 0.0),
        },
    };
    (
        Some(
            choice
                .as_str()
                .map(str::to_owned)
                .unwrap_or_else(|| choice.to_string()),
        ),
        confidence,
    )
}

pub fn pick_gestures(
    texts: &[String],
    script: &str,
    gestures: &Value,
    key: Option<&str>,
) -> Vec<(String, f64)> {
    let result = (|| -> Result<Vec<(String, f64)>> {
        let criteria: Map<String, Value> = gestures
            .as_object()
            .context("gestures 형식")?
            .iter()
            .map(|(k, v)| (k.clone(), v["ko"].clone()))
            .collect();
        let questions:Map<String,Value>=texts.iter().enumerate().map(|(i,_)|(format!("scene_{i}"),json!({"type":"choice","criteria":criteria,"instructions":format!("쇼츠 원고의 장면 {}(아래 「장면들」의 {}번째)을 말할 때 화자의 몸짓으로 가장 알맞은 것은?",i+1,i+1)}))).collect();
        let answers = ask(
            &json!({"전체 원고":script,"장면들":texts.iter().enumerate().map(|(i,t)|format!("{}. {t}",i+1)).collect::<Vec<_>>()}),
            &Value::Object(questions),
            MODEL,
            Duration::from_secs(60),
            key,
            None,
        )?;
        Ok(texts
            .iter()
            .enumerate()
            .map(|(i, _)| {
                let (g, c) = choice_of(&answers, &format!("scene_{i}"));
                (
                    g.filter(|g| gestures.get(g).is_some())
                        .unwrap_or_else(|| "explain".into()),
                    crate::round(c, 2),
                )
            })
            .collect())
    })();
    match result {
        Ok(v) => v,
        Err(e) => {
            eprintln!("[제스처] Jev 판정 실패 — 모든 장면 explain: {e}");
            vec![("explain".into(), 0.0); texts.len()]
        }
    }
}
pub fn pick_outfit(script: &str, outfits: &Value, key: Option<&str>) -> Option<Value> {
    let result = (|| -> Result<Option<Value>> {
        let criteria: Map<String, Value> = outfits
            .as_object()
            .context("outfits 형식")?
            .iter()
            .map(|(k, v)| (k.clone(), v["ko"].clone()))
            .collect();
        let ans = ask(
            &json!({"원고":script}),
            &json!({"job":{"type":"choice","criteria":criteria,"instructions":"이 쇼츠 원고를 말하는 화자의 직업으로 가장 알맞은 것은?"}}),
            MODEL,
            Duration::from_secs(60),
            key,
            None,
        )?;
        let (prof, c1) = choice_of(&ans, "job");
        let Some(prof) = prof.filter(|v| outfits.get(v).is_some()) else {
            return Ok(None);
        };
        let opts = &outfits[&prof]["outfits"];
        let criteria: Map<String, Value> = opts
            .as_object()
            .context("복장 목록")?
            .iter()
            .map(|(k, v)| (k.clone(), v["ko"].clone()))
            .collect();
        let ans = ask(
            &json!({"원고":script,"직업":outfits[&prof]["ko"]}),
            &json!({"outfit":{"type":"choice","criteria":criteria,"instructions":"이 원고의 내용·말투에 맞춰, 최근 한국 출근룩 흐름을 따르되 지나치게 전형적이지 않은 복장으로 가장 알맞은 것은?"}}),
            MODEL,
            Duration::from_secs(60),
            key,
            None,
        )?;
        let (oid, c2) = choice_of(&ans, "outfit");
        let Some(oid) = oid.filter(|v| opts.get(v).is_some()) else {
            return Ok(None);
        };
        Ok(Some(
            json!({"profession":prof,"outfit":oid,"job_conf":crate::round(c1,2),"outfit_conf":crate::round(c2,2),"prompt":opts[&oid]["prompt"],"ko":opts[&oid]["ko"]}),
        ))
    })();
    match result {
        Ok(v) => v,
        Err(e) => {
            eprintln!("[복장] Jev 판정 실패 — 기준 아바타 그대로: {e}");
            None
        }
    }
}

pub fn jev_cli(args: &[String], key: Option<&str>) -> Result<Value> {
    if !args.is_empty() {
        bail!(
            "usage: meta-avatar jev < request.json (state, questions, model?, timeout_s?, assets?)"
        );
    }
    let mut input = String::new();
    io::stdin().read_to_string(&mut input)?;
    let body: Value = serde_json::from_str(&input)?;
    ensure!(body["questions"].is_object(), "questions 는 객체여야 한다");
    ask(
        &body["state"],
        &body["questions"],
        body["model"].as_str().unwrap_or(MODEL),
        Duration::from_secs_f64(body["timeout_s"].as_f64().unwrap_or(60.0)),
        key,
        body.get("assets"),
    )
}

#[cfg(test)]
#[path = "api/tests.rs"]
mod tests;
