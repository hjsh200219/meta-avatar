use anyhow::{Context, Result, bail, ensure};
pub const ENGINES: [&str; 5] = [
    "avatar_iii",
    "avatar_iv",
    "avatar_v",
    "heygen-avatar-6",
    "heygen-avatar-6-turbo",
];

#[derive(Default)]
pub struct Options {
    pub script: String,
    pub topic: String,
    pub person: Option<String>,
    pub engine: Option<String>,
    pub avatar: Option<String>,
    pub aspect: Option<String>,
    pub gap: f64,
    pub no_check: bool,
    pub no_rhythm: bool,
    pub audio_only: bool,
    pub no_gestures: bool,
    pub outfit: String,
    pub gesture_only: Option<String>,
    pub relipsync: Option<String>,
    pub telegram: Option<String>,
}
const USAGE: &str = "usage: meta-avatar [-h] --script SCRIPT --topic TOPIC [--person PERSON]
                   [--engine {avatar_iii,avatar_iv,avatar_v,heygen-avatar-6,heygen-avatar-6-turbo}]
                   [--avatar AVATAR] [--aspect ASPECT] [--gap GAP]
                   [--no-check] [--no-rhythm] [--audio-only]
                   [--no-gestures] [--outfit OUTFIT]
                   [--gesture-only GESTURE_ONLY]
                   [--relipsync {none,latentsync}] [--telegram 설명]";
pub fn error(msg: &str) -> i32 {
    eprintln!("{USAGE}\nmeta-avatar: error: {msg}");
    2
}
pub fn help() {
    println!("{USAGE}\n\n원고 → Fish 목소리 → HeyGen 아바타 영상. 설정은 $META_AVATAR_HOME/config.json을 읽습니다.
  --person 이름·별칭 (기본 default)    --avatar HeyGen look ID
  --aspect 9:16, 16:9, 1:1          --gap 문장 사이 기준 쉼(기본 0.45초)
  --no-check 받아쓰기 대조 끔         --no-rhythm 말 덩어리 끝 늘이기 끔
  --no-gestures 단일 렌더             --audio-only 음성만 합성
  --outfit auto, none, 복장 ID       --gesture-only 장면 번호(쉼표 구분)
  --relipsync none, latentsync      --telegram 영상과 시트를 보낼 때 쓸 설명

보조 명령
  tts-normalize TEXT | --self-test
  jev < request.json
  lipsync-check check VIDEO START-END ...
  lipsync-check face IMAGE
  lipsync-check sheet VIDEO OUT.jpg b:TIME p:TIME ...
  splice-mouth ORIGINAL RELIP OUT WINDOWS_JSON
  splice-mouth apertures VIDEO WINDOWS_JSON
  syncnet-offset VIDEO [START ...]");
}

pub fn parse(args: &[String]) -> Result<Options> {
    let mut a = Options {
        gap: 0.45,
        outfit: "auto".into(),
        ..Options::default()
    };
    let mut it = args.iter().peekable();
    let mut unknown = vec![];
    while let Some(arg) = it.next() {
        let (name, value) = arg
            .split_once('=')
            .map_or((arg.as_str(), None), |(n, v)| (n, Some(v)));
        let mut take = || -> Result<String> {
            if let Some(v) = value {
                return Ok(v.into());
            }
            ensure!(
                it.peek()
                    .is_some_and(|s| !s.starts_with('-') || s.parse::<f64>().is_ok()),
                "argument {name}: expected one argument"
            );
            Ok(it.next().unwrap().clone())
        };
        match name {
            "--script" => a.script = take()?,
            "--topic" => a.topic = take()?,
            "--person" => a.person = Some(take()?),
            "--engine" => {
                let s = take()?;
                ensure!(
                    ENGINES.contains(&s.as_str()),
                    "argument --engine: invalid choice: '{s}' (choose from '{}')",
                    ENGINES.join("', '")
                );
                a.engine = Some(s)
            }
            "--avatar" => a.avatar = Some(take()?),
            "--aspect" => a.aspect = Some(take()?),
            "--gap" => {
                let s = take()?;
                a.gap = s
                    .parse()
                    .with_context(|| format!("argument --gap: invalid float value: '{s}'"))?;
                ensure!(
                    a.gap.is_finite(),
                    "argument --gap: invalid float value: '{s}'"
                );
            }
            "--outfit" => a.outfit = take()?,
            "--gesture-only" => a.gesture_only = Some(take()?),
            "--relipsync" => {
                let s = take()?;
                ensure!(
                    matches!(s.as_str(), "none" | "latentsync"),
                    "argument --relipsync: invalid choice: '{s}' (choose from 'none', 'latentsync')"
                );
                a.relipsync = Some(s)
            }
            "--telegram" => a.telegram = Some(take()?),
            "--no-check" | "--no-rhythm" | "--audio-only" | "--no-gestures" if value.is_some() => {
                bail!(
                    "argument {name}: ignored explicit argument '{}'",
                    value.unwrap()
                )
            }
            "--no-check" => a.no_check = true,
            "--no-rhythm" => a.no_rhythm = true,
            "--audio-only" => a.audio_only = true,
            "--no-gestures" => a.no_gestures = true,
            _ => unknown.push(arg.as_str()),
        }
    }
    let mut missing = vec![];
    if a.script.is_empty() {
        missing.push("--script");
    }
    if a.topic.is_empty() {
        missing.push("--topic");
    }
    ensure!(
        missing.is_empty(),
        "the following arguments are required: {}",
        missing.join(", ")
    );
    ensure!(
        unknown.is_empty(),
        "unrecognized arguments: {}",
        unknown.join(" ")
    );
    Ok(a)
}
