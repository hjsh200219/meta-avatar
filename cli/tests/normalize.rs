#[path = "../src/normalize.rs"]
mod normalize;

use serde_json::{Value, json};
use std::{
    io::Write,
    process::{Command, Stdio},
};

const BASE: &str = "1012242f6c0539f4412c6d966c0ad887ed261c22";

fn legacy_sources() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    for file in ["korean-numbers.mjs", "tts-normalize.mjs"] {
        let source = Command::new("git")
            .args(["show", &format!("{BASE}:skills/meta-avatar/scripts/{file}")])
            .output()
            .unwrap();
        assert!(source.status.success());
        let mut bytes = source.stdout;
        if file == "tts-normalize.mjs" {
            bytes.extend_from_slice(b"\nexport const testFixtures = FIXTURES;\n");
        }
        std::fs::write(dir.path().join(file), bytes).unwrap();
    }
    dir
}

fn oracle(inputs: &[String]) -> (Vec<Value>, Vec<Value>) {
    let dir = legacy_sources();
    let script = "const fs=require('fs');import(process.env.ORACLE).then(m=>console.log(JSON.stringify({results:JSON.parse(fs.readFileSync(0,'utf8')).map(m.normalize),fixtures:m.testFixtures})))";
    let mut child = Command::new("node")
        .args(["-e", script])
        .env("ORACLE", dir.path().join("tts-normalize.mjs"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(serde_json::to_string(inputs).unwrap().as_bytes())
        .unwrap();
    let result = child.wait_with_output().unwrap();
    assert!(result.status.success());
    let result: Value = serde_json::from_slice(&result.stdout).unwrap();
    (
        result["results"].as_array().unwrap().clone(),
        result["fixtures"].as_array().unwrap().clone(),
    )
}

#[test]
#[ignore = "기준 커밋, Node, Python 필요"]
fn all_legacy_fixtures_and_generated_inputs_match() {
    let units = [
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
        "개",
        "명",
        "번",
        "장",
        "살",
        "마리",
        "가지",
        "대",
        "권",
        "벌",
        "병",
        "잔",
        "그루",
        "켤레",
        "채",
        "편",
        "곳",
        "군데",
        "사람",
        "시",
        "건",
        "줄",
        "쪽",
        "시간",
        "달",
        "홉",
        "일",
        "사과",
    ];
    let mut inputs = Vec::new();
    for unit in units {
        for n in [
            "0",
            "1",
            "2",
            "3",
            "4",
            "5",
            "9",
            "10",
            "11",
            "20",
            "21",
            "24",
            "29",
            "30",
            "99",
            "100",
            "101",
            "999",
            "1000",
            "10000",
            "100000000",
            "1,234",
            "600,000",
            "0.15",
            "1.70",
            "-3",
        ] {
            for tail in ["", "으로", "과 비교"] {
                inputs.push(format!("값 {n}{unit}{tail}."));
            }
        }
    }
    for h in 0..=29 {
        for m in [0, 1, 9, 10, 30, 59, 99] {
            inputs.push(format!("{h:02}:{m:02}에 {h}:{m} 기준"));
        }
    }
    for n in [
        "0",
        "1",
        "2",
        "9",
        "20",
        "30",
        "99",
        "100",
        "0.15",
        "1.7",
        "5,000",
        "600,000",
        "123456789012345",
    ] {
        for pattern in [
            "$N",
            "±N초",
            "N%",
            "N~5편",
            "N ~ 20",
            "Nk",
            "NM",
            "NB",
            "vN.0",
            "GPT-N.6",
            "N:9",
            "N개→N명",
            "N개≤N개≥N개×N개÷N개",
        ] {
            inputs.push(pattern.replace('N', n));
        }
    }
    for value in [
        "Claude가",
        "claude가",
        "ChatGPT와 GPT-5.6",
        "MCP와 RAG",
        "API_URL",
        "aClaude",
        "가Claude는",
        "ClaudeAPI",
        "SaaS",
        "saas",
        "B2B",
        "v1.2.03",
        "V21.05",
        "입력/출력/사과",
        "하지만 일단 열심히 천천히 사실을 확인했다.",
        "한 되는 7홉이다.",
        "  한   줄\t\t두  줄\n끝  ",
        "",
        "https://sample.invalid/v1.2",
        "3-5",
        "$",
        "→",
        "±",
        "v1.2a",
        "Claude-1.2",
        "claude-1.2",
        "99:999",
        "5개맛",
        "3시간",
        "2000년 1월 20일",
    ] {
        inputs.push(value.into());
    }
    for whitespace in [
        "\u{0085}", "\u{00a0}", "\u{1680}", "\u{2000}", "\u{2028}", "\u{202f}", "\u{3000}",
        "\u{feff}",
    ] {
        for core in [
            "5개", "$5", "3~5편", "1:20", "v1.2", "Claude", "3 × 5", "가/나",
        ] {
            inputs.push(format!("{whitespace}{core}{whitespace}"));
        }
    }
    for digit in ["١", "۲", "५", "９"] {
        inputs.push(format!("{digit}개 {digit}% ${digit} v{digit}.0"));
    }
    for name in ["ſlack", "ſaaS", "Vercel", "claude", "KST"] {
        inputs.push(name.into());
    }
    for n in [
        "9999999999999999",
        "100000000000000000000",
        "9999999999999999999999999999999999",
    ] {
        inputs.push(format!("{n}원"));
    }
    for digits in [30, 50, 100, 309, 340] {
        inputs.push(format!("{}원", "9".repeat(digits)));
    }
    let (_, fixtures) = oracle(&[]);
    assert_eq!(fixtures.len(), 21);
    for fixture in fixtures {
        inputs.push(fixture[1].as_str().unwrap().into());
    }
    // 옛 음성 시험에서 사용하는 한글 문자열을 전부 가져온다.
    let literals = Command::new("python3")
        .args([
            "-B",
            "-c",
            r#"
import ast,json,subprocess,sys
source=subprocess.check_output(["git","show",sys.argv[1]])
print(json.dumps(sorted({x.value for x in ast.walk(ast.parse(source)) if isinstance(x,ast.Constant)
    and isinstance(x.value,str) and any("가"<=c<="힣" for c in x.value)})))
"#,
            &format!("{BASE}:skills/meta-avatar/tests/test_meta_avatar.py"),
        ])
        .output()
        .unwrap();
    assert!(literals.status.success());
    let lines: Vec<String> = serde_json::from_slice(&literals.stdout).unwrap();
    assert_eq!(lines.len(), 99);
    inputs.extend(lines);
    for day in 1..=366 {
        let d = chrono::NaiveDate::from_yo_opt(2040, day).unwrap();
        inputs.push(d.format("%Y년 %-m월 %-d일, %Y-%m-%d, %Y.%m.%d").to_string());
    }
    assert_eq!(inputs.len(), 5188);
    let (expected, _) = oracle(&inputs);
    assert_eq!(inputs.len(), expected.len());
    let mut mismatches = Vec::new();
    for (input, expected) in inputs.iter().zip(&expected) {
        let actual = normalize::normalize(input);
        if actual != *expected {
            mismatches.push(json!({"input":input,"expected":expected,"actual":actual}));
        }
    }
    assert!(
        mismatches.is_empty(),
        "{} / {} differences\n{}",
        mismatches.len(),
        inputs.len(),
        serde_json::to_string_pretty(&mismatches.iter().take(20).collect::<Vec<_>>()).unwrap()
    );
    eprintln!(
        "normalization differential {} inputs, 0 differences",
        inputs.len()
    );
}

#[test]
#[ignore = "기준 커밋, Node, Python 필요"]
fn legacy_cli_matches() {
    assert_eq!(normalize::cli(&["--self-test".into()]).unwrap(), 0);
    if let Some(binary) = option_env!("CARGO_BIN_EXE_meta-avatar") {
        let dir = legacy_sources();
        for args in [
            vec!["--self-test"],
            vec![],
            vec!["Claude가 3~5편을", "09:00에"],
            vec!["한 되는 7홉이다.", "$50,", "±0.15초"],
        ] {
            let old = Command::new("node")
                .arg(dir.path().join("tts-normalize.mjs"))
                .args(&args)
                .output()
                .unwrap();
            let new = Command::new(binary)
                .arg("tts-normalize")
                .args(&args)
                .output()
                .unwrap();
            assert_eq!(new.status.code(), old.status.code(), "{args:?}");
            assert_eq!(new.stdout, old.stdout, "{args:?}");
            assert_eq!(new.stderr, old.stderr, "{args:?}");
        }
    }
}
