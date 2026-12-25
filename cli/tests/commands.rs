use std::process::Command;

#[test]
fn required_arguments() {
    let result = Command::new(env!("CARGO_BIN_EXE_meta-avatar"))
        .output()
        .unwrap();
    assert_eq!(result.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&result.stderr).contains("--script"));
}

#[test]
fn normalization() {
    let result = Command::new(env!("CARGO_BIN_EXE_meta-avatar"))
        .args(["tts-normalize", "--self-test"])
        .output()
        .unwrap();
    assert!(result.status.success());
    assert!(String::from_utf8_lossy(&result.stdout).contains("23/23 통과"));
}

#[test]
fn documented_commands_are_accepted() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap();
    let home = tempfile::tempdir().unwrap();
    let bin = env!("CARGO_BIN_EXE_meta-avatar");
    for path in [
        "README.md",
        "skills/meta-avatar/SKILL.md",
        "skills/meta-avatar/references/korean-tts-reading.md",
    ] {
        let doc = std::fs::read_to_string(root.join(path)).unwrap();
        let mut count = 0;
        for line in doc.lines() {
            let Some((_, args)) = line.split_once("bin/meta-avatar ") else {
                continue;
            };
            let words = args.split_whitespace().collect::<Vec<_>>();
            let out = Command::new(bin)
                .args(&words)
                .env_clear()
                .env("HOME", home.path())
                .env("META_AVATAR_HOME", home.path())
                .output()
                .unwrap();
            if words.contains(&"--script") {
                assert_eq!(out.status.code(), Some(1), "{line}");
                assert!(
                    String::from_utf8_lossy(&out.stderr).contains("FISH_AUDIO_API_KEY"),
                    "{line}"
                );
            } else {
                assert!(out.status.success(), "{line}");
            }
            count += 1;
        }
        assert!(count > 0, "실행 예가 없습니다. {path}");
        assert!(!doc.contains("python3 ") && !doc.contains("meta_avatar.py"));
    }
}

#[test]
fn versions_agree() {
    let version = env!("CARGO_PKG_VERSION");
    for file in ["plugin", "marketplace"] {
        let data = std::fs::read_to_string(format!("../.claude-plugin/{file}.json")).unwrap();
        let manifest: serde_json::Value = serde_json::from_str(&data).unwrap();
        let plugin = if file == "plugin" {
            &manifest
        } else {
            &manifest["plugins"][0]
        };
        assert_eq!(plugin["name"], "meta-avatar");
        assert_eq!(plugin["version"], version, "{file}.json");
    }
}
