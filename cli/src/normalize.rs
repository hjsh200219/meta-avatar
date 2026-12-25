//! 한국어 읽기 정규화. 규칙 순서와 ASCII 낱말 경계는 기존 정규화기의 계약이다.
use fancy_regex::{Captures, Regex};
use serde_json::{Value, json};
use std::sync::OnceLock;

pub const NORMALIZER_VERSION: u32 = 2;
const SINO: [&str; 10] = ["영", "일", "이", "삼", "사", "오", "육", "칠", "팔", "구"];
const NATIVE_ATTR: [&str; 11] = [
    "", "한", "두", "세", "네", "다섯", "여섯", "일곱", "여덟", "아홉", "열",
];
const NATIVE_TENS: [&str; 10] = [
    "", "열", "스물", "서른", "마흔", "쉰", "예순", "일흔", "여든", "아흔",
];
const PARTICLES: &str = "을를이가은는에의로으와과도만씩째부터까지라나짜";
const SINO_COUNTERS: [&str; 26] = [
    "퍼센트",
    "프로",
    "달러",
    "원",
    "엔",
    "유로",
    "년",
    "개월",
    "주",
    "분",
    "초",
    "배",
    "층",
    "도",
    "회",
    "위",
    "인분",
    "미터",
    "킬로",
    "그램",
    "퍼센트포인트",
    "만",
    "억",
    "자",
    "토큰",
    "페이지",
];
const NATIVE_COUNTERS: [&str; 25] = [
    "개", "명", "번", "장", "살", "마리", "가지", "대", "권", "벌", "병", "잔", "그루", "켤레",
    "채", "편", "곳", "군데", "사람", "시", "건", "줄", "쪽", "시간", "달",
];
const ABBR: [(&str, &str); 16] = [
    ("MCP", "엠씨피"),
    ("RAG", "랙"),
    ("SDK", "에스디케이"),
    ("SaaS", "사스"),
    ("B2B", "비투비"),
    ("B2C", "비투씨"),
    ("SEO", "에스이오"),
    ("LLM", "엘엘엠"),
    ("CLI", "씨엘아이"),
    ("IDE", "아이디이"),
    ("KST", "케이에스티"),
    ("RPA", "알피에이"),
    ("GPT", "지피티"),
    ("API", "에이피아이"),
    ("UI", "유아이"),
    ("UX", "유엑스"),
];
const PRON: [(&str, &str); 12] = [
    ("ChatGPT", "챗지피티"),
    ("Claude", "클로드"),
    ("Anthropic", "앤스로픽"),
    ("OpenAI", "오픈에이아이"),
    ("Gemini", "제미나이"),
    ("Copilot", "코파일럿"),
    ("Cursor", "커서"),
    ("Vercel", "버셀"),
    ("Supabase", "수파베이스"),
    ("Notion", "노션"),
    ("Slack", "슬랙"),
    ("Figma", "피그마"),
];

fn under10000(mut x: f64) -> String {
    let mut out = String::new();
    for (unit, size) in [("천", 1000.0), ("백", 100.0), ("십", 10.0)] {
        let digit = ((x / size).floor() % 10.0) as usize;
        if digit > 0 {
            if digit != 1 {
                out.push_str(SINO[digit]);
            }
            out.push_str(unit);
        }
    }
    x %= 10.0;
    if x != 0.0 {
        out.push_str(SINO[x as usize]);
    }
    out
}

fn sino_read(n: f64) -> String {
    if !n.is_finite() {
        return String::new();
    }
    if n == 0.0 {
        return "영".into();
    }
    if n < 0.0 {
        return format!("마이너스 {}", sino_read(-n));
    }
    let mut out = String::new();
    let mut rest = n;
    for (group, value) in [("조", 1e12), ("억", 1e8), ("만", 1e4)] {
        let quotient = (rest / value).floor();
        if quotient != 0.0 {
            out.push_str(&under10000(quotient));
            out.push_str(group);
            rest -= quotient * value;
        }
    }
    if rest != 0.0 {
        out.push_str(&under10000(rest));
    }
    out
}

fn native_read(n: f64) -> Option<String> {
    if n.fract() != 0.0 || !(1.0..=99.0).contains(&n) {
        return None;
    }
    let n = n as usize;
    let (tens, ones) = (n / 10, n % 10);
    if tens == 0 {
        return Some(NATIVE_ATTR[ones].into());
    }
    let prefix = if n == 20 { "스무" } else { NATIVE_TENS[tens] };
    Some(if ones == 0 {
        prefix.into()
    } else {
        format!("{prefix}{}", NATIVE_ATTR[ones])
    })
}

fn known_counter(counter: &str) -> bool {
    SINO_COUNTERS.contains(&counter) || NATIVE_COUNTERS.contains(&counter)
}
fn number(raw: &str) -> f64 {
    raw.replace(',', "").parse().unwrap_or(f64::NAN)
}
fn read_decimal(integer: &str, fraction: &str) -> String {
    format!(
        "{} 점 {}",
        sino_read(number(integer)),
        fraction
            .chars()
            .map(|d| sino_read(d.to_digit(10).unwrap_or(0) as f64))
            .collect::<String>()
    )
}
fn read_number(raw: &str) -> String {
    let raw = raw.replace(',', "");
    if let Some((integer, fraction)) = raw.split_once('.') {
        read_decimal(integer, fraction)
    } else {
        sino_read(number(&raw))
    }
}
fn read_quantity(raw: &str, counter: &str) -> String {
    let value = if raw.contains('.') {
        read_number(raw)
    } else if NATIVE_COUNTERS.contains(&counter) {
        native_read(number(raw)).unwrap_or_else(|| read_number(raw))
    } else {
        read_number(raw)
    };
    format!("{value}{counter}")
}

struct Rule {
    id: &'static str,
    re: Regex,
}
fn re(pattern: &str) -> Regex {
    // ECMAScript \b uses ASCII word characters even beside Hangul.
    let pattern = pattern.replace(r"[\d,]", "[0-9,]").replace(r"\d", "[0-9]")
        .replace(r"\s", r"[\t\n\x0B\x0C\r \u{00A0}\u{1680}\u{2000}-\u{200A}\u{2028}\u{2029}\u{202F}\u{205F}\u{3000}\u{FEFF}]")
        .replace(r"\b", r"(?:(?<![A-Za-z0-9_])(?=[A-Za-z0-9_])|(?<=[A-Za-z0-9_])(?![A-Za-z0-9_]))");
    Regex::new(&pattern).expect("constant normalization pattern")
}
fn rules() -> &'static [Rule] {
    static RULES: OnceLock<Vec<Rule>> = OnceLock::new();
    RULES.get_or_init(|| {
        let mut counters = SINO_COUNTERS
            .into_iter()
            .chain(NATIVE_COUNTERS)
            .collect::<Vec<_>>();
        counters.sort_by_key(|x| std::cmp::Reverse(x.chars().count()));
        let counters = counters.join("|");
        let mut pron = PRON.iter().map(|x| x.0).collect::<Vec<_>>();
        pron.sort_by_key(|x| std::cmp::Reverse(x.len()));
        let mut out = Vec::new();
        let mut push = |id, pattern: &str| {
            out.push(Rule {
                id,
                re: re(pattern),
            })
        };
        push("N-3a", r"(?i)\bv(\d+)\.(\d+)(?:\.(\d+))?\b");
        push("N-3b", r"\b([A-Za-z][A-Za-z0-9]*)-(\d+)\.(\d+)\b");
        push("N-15", &format!(r"(?i)\b({})\b", pron.join("|")));
        push(
            "N-11",
            &format!(
                r"\b({})\b",
                ABBR.iter().map(|x| x.0).collect::<Vec<_>>().join("|")
            ),
        );
        push("N-5", r"\b(\d{1,2}):(\d{2})\b");
        push("N-4", r"\b(\d+)\s?:\s?(\d+)\b");
        push("N-1", r"\$\s?(\d[\d,]*(?:\.\d+)?)");
        push("N-8", r"\b(\d+(?:\.\d+)?)\s?([kKmMbB])\b");
        push(
            "N-6",
            &format!(r"(\d[\d,]*)\s?~\s?(\d[\d,]*)\s?({counters})?"),
        );
        push("N-9a", r"±\s?(\d[\d,]*(?:\.\d+)?)");
        push("N-9b", r"\s?≤\s?");
        push("N-9c", r"\s?≥\s?");
        push("N-9d", r"\s?×\s?");
        push("N-9e", r"\s?÷\s?");
        push("N-7", r"\s?(?:→|=>|➔)\s?");
        push("N-10", r"([가-힣])/([가-힣])");
        push(
            "N-Q",
            &format!(r"(\d[\d,]*(?:\.\d+)?)\s?({counters})(?:(?![가-힣])|(?=[{PARTICLES}]))"),
        );
        push("N-2", r"(\d[\d,]*(?:\.\d+)?)\s?%");
        out
    })
}
fn group<'a>(c: &'a Captures<'_>, n: usize) -> &'a str {
    c.get(n).map_or("", |m| m.as_str())
}
fn transform(id: &str, c: &Captures<'_>) -> String {
    let (m, a, b) = (group(c, 0), group(c, 1), group(c, 2));
    match id {
        "N-3a" => format!(
            "버전 {}{}",
            read_decimal(a, b),
            c.get(3).map_or(String::new(), |v| format!(
                " 점 {}",
                sino_read(number(v.as_str()))
            ))
        ),
        "N-3b" => {
            let upper = a.to_uppercase();
            let name = ABBR
                .iter()
                .find(|x| x.0 == upper)
                .or_else(|| PRON.iter().find(|x| x.0 == a))
                .map_or(a, |x| x.1);
            format!("{name} {}", read_decimal(b, group(c, 3)))
        }
        "N-15" => PRON
            .iter()
            .find(|x| x.0.eq_ignore_ascii_case(m))
            .map_or(m, |x| x.1)
            .into(),
        "N-11" => ABBR.iter().find(|x| x.0 == a).map_or(m, |x| x.1).into(),
        "N-5" => {
            let hours = read_quantity(a, "시");
            if number(b) == 0.0 {
                hours
            } else {
                format!("{hours} {}분", sino_read(number(b)))
            }
        }
        "N-4" => format!("{} 대 {}", sino_read(number(a)), sino_read(number(b))),
        "N-1" => format!("{}달러", read_number(a)),
        "N-8" => {
            let mult = match b.to_ascii_lowercase().as_str() {
                "k" => 1e3,
                "m" => 1e6,
                _ => 1e9,
            };
            let value = number(a) * mult;
            if value.is_finite() && value.fract() == 0.0 {
                sino_read(value)
            } else {
                m.into()
            }
        }
        "N-6" => {
            let counter = group(c, 3);
            if counter.is_empty() {
                format!("{}에서 {}", read_number(a), read_number(b))
            } else {
                format!(
                    "{}에서 {}",
                    read_quantity(a, counter),
                    read_quantity(b, counter)
                )
            }
        }
        "N-9a" => format!("플러스마이너스 {}", read_number(a)),
        "N-9b" => " 이하 ".into(),
        "N-9c" => " 이상 ".into(),
        "N-9d" => " 곱하기 ".into(),
        "N-9e" => " 나누기 ".into(),
        "N-7" => ", ".into(),
        "N-10" => format!("{a}, {b}"),
        "N-Q" => read_quantity(a, b),
        "N-2" => format!("{}퍼센트", read_number(a)),
        _ => unreachable!(),
    }
}

pub fn normalize(input: &str) -> Value {
    let mut text = input.to_owned();
    let mut changes = Vec::new();
    let mut warnings = Vec::new();
    for rule in rules() {
        let mut out = String::new();
        let mut end = 0;
        for captures in rule.re.captures_iter(&text) {
            let captures = captures.expect("bounded normalization regex");
            let m = captures.get(0).unwrap();
            out.push_str(&text[end..m.start()]);
            let replacement = transform(rule.id, &captures);
            if replacement != m.as_str() {
                changes.push(json!({"id":rule.id,"from":m.as_str(),"to":replacement}));
            }
            out.push_str(&replacement);
            end = m.end();
        }
        out.push_str(&text[end..]);
        text = out;
    }
    static UNKNOWN: OnceLock<Regex> = OnceLock::new();
    for captures in UNKNOWN
        .get_or_init(|| re(r"(\d[\d,]*(?:\.\d+)?)\s?([가-힣]{1,4})"))
        .captures_iter(&text)
    {
        let captures = captures.expect("bounded unknown counter regex");
        if !known_counter(group(&captures, 2)) {
            warnings.push(format!(
                "N-14 단위 사전 미등재 \"{}{}\" — 원문 보존",
                group(&captures, 1),
                group(&captures, 2)
            ));
        }
    }
    static RESIDUAL: OnceLock<Vec<(&str, Regex)>> = OnceLock::new();
    for (id, pattern) in RESIDUAL.get_or_init(|| {
        [
            ("통화", r"\$"),
            ("퍼센트", r"%"),
            ("화살표", r"→|=>|➔"),
            ("물결범위", r"\d\s?~\s?\d"),
            ("수학기호", r"[±≤≥×÷]"),
            ("하이픈숫자", r"\d-\d|[A-Za-z]-\d"),
            ("콜론숫자", r"\d\s?:\s?\d"),
        ]
        .into_iter()
        .map(|(id, pattern)| (id, re(pattern)))
        .collect()
    }) {
        if pattern.is_match(&text).unwrap_or(false) {
            warnings.push(format!("VO-NORM 잔존 기호({id}) — TTS 오독 위험"));
        }
    }
    static SPACES: OnceLock<regex::Regex> = OnceLock::new();
    let text = SPACES
        .get_or_init(|| regex::Regex::new(r"[ \t]{2,}").unwrap())
        .replace_all(&text, " ");
    json!({"text":text.trim_matches(|c: char| matches!(c, '\t'|'\n'|'\u{000B}'|'\u{000C}'|'\r'|' '|'\u{00A0}'|'\u{1680}'|'\u{2000}'..='\u{200A}'|'\u{2028}'|'\u{2029}'|'\u{202F}'|'\u{205F}'|'\u{3000}'|'\u{FEFF}')),"changes":changes,"warnings":warnings})
}

const FIXTURES: [(&str, &str, &str); 21] = [
    ("N-1  통화", "출력은 $50, 입력은 $10입니다.", "오십달러"),
    ("N-2  퍼센트", "최대 30% 인상", "삼십퍼센트"),
    ("N-3  버전", "v21.0 기준", "버전 이십일 점 영"),
    ("N-3  모델", "GPT-5.6과 비교", "지피티 오 점 육"),
    ("N-4  비율", "16:9 세로 영상", "십육 대 구"),
    ("N-5  시각", "09:00에 시작", "아홉시"),
    ("N-5  시각+분", "3시 30분에", "세시 삼십분"),
    ("N-6  범위", "3~5편을 낸다", "세편에서 다섯편"),
    ("N-7  화살표", "초안 → 발행", "초안, 발행"),
    ("N-8  K단위", "70k 토큰", "칠만"),
    ("N-8  M단위", "1.4M 컨텍스트", "백사십만"),
    ("N-9  ±", "오차는 ±0.15초", "플러스마이너스 영 점 일오"),
    ("N-10 슬래시", "입력/출력 단가", "입력, 출력"),
    ("N-11 약어", "MCP 서버와 RAG 파이프라인", "엠씨피"),
    ("N-12 배수", "1.7배로 늘었다", "일 점 칠배"),
    ("N-13 고유어", "카드 5개와 3번의 시도", "다섯개"),
    ("N-Q  천단위", "600,000자를 쓴다", "육십만자"),
    ("AC27 한자어", "5% 인상", "오퍼센트"),
    ("AC27 고유어", "5개 항목", "다섯개"),
    ("N-15 고유명사", "Claude가 영상을 본다", "클로드"),
    ("N-15 긴것우선", "ChatGPT와 GPT-5.6", "챗지피티"),
];
fn json_string(s: &str) -> String {
    serde_json::to_string(s).unwrap()
}
fn self_test() -> i32 {
    let mut passed = 0;
    for (name, src, expected) in FIXTURES {
        let r = normalize(src);
        let text = r["text"].as_str().unwrap();
        let ok = text.contains(expected);
        passed += usize::from(ok);
        let name = format!(
            "{name}{}",
            " ".repeat(14_usize.saturating_sub(name.encode_utf16().count()))
        );
        println!(
            "  {} {name} {src}  →  {text}{}",
            if ok { "✓" } else { "✗" },
            if ok {
                String::new()
            } else {
                format!("   (기대 \"{expected}\")")
            }
        );
    }
    let unknown = normalize("한 되는 7홉이다.");
    let ok = unknown["text"].as_str().unwrap().contains("7홉")
        && unknown["warnings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|w| w.as_str().unwrap().starts_with("N-14"));
    passed += usize::from(ok);
    println!(
        "  {} AC28 fail-open  \"7홉\" → {} · 경고 {}건",
        if ok { "✓" } else { "✗" },
        json_string(unknown["text"].as_str().unwrap()),
        unknown["warnings"].as_array().unwrap().len()
    );
    let plain = "하지만 일단 열심히 천천히 사실을 확인했다.";
    let normalized = normalize(plain);
    let ok = normalized["text"] == plain;
    passed += usize::from(ok);
    println!(
        "  {} 오탐방지        {}",
        if ok { "✓" } else { "✗" },
        json_string(normalized["text"].as_str().unwrap())
    );
    println!("\n{passed}/23 통과");
    if passed == 23 { 0 } else { 1 }
}

pub fn cli(args: &[String]) -> anyhow::Result<i32> {
    // Version participates in callers' cache keys and stays unchanged for a behavior-preserving port.
    let _version = NORMALIZER_VERSION;
    if args.first().is_some_and(|a| a == "--self-test") {
        return Ok(self_test());
    }
    if args.is_empty() {
        eprintln!("usage: node tts-normalize.mjs \"텍스트\" | --self-test");
        return Ok(1);
    }
    let source = args.join(" ");
    let r = normalize(&source);
    println!("원문  : {source}");
    println!("정규화: {}", r["text"].as_str().unwrap());
    for change in r["changes"].as_array().unwrap() {
        println!(
            "  {:6} {} → {}",
            change["id"].as_str().unwrap(),
            json_string(change["from"].as_str().unwrap()),
            json_string(change["to"].as_str().unwrap())
        );
    }
    for warning in r["warnings"].as_array().unwrap() {
        println!("  ! {}", warning.as_str().unwrap());
    }
    Ok(0)
}
