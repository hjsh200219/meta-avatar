//! 신뢰하지 않는 호출 폴더에서 설정·실행 파일을 가져오지 않는지 확인한다.
#![cfg(unix)]

use serde_json::json;
use std::{
    fs,
    os::unix::fs::{PermissionsExt, symlink},
    path::Path,
    process::Command,
};

fn executable(path: &Path, body: &str) {
    fs::write(path, format!("#!/bin/sh\n{body}\n")).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

fn caller(root: &Path) -> Command {
    let cwd = root.join("shared");
    let trusted = root.join("tools");
    let config = root.join("config");
    for p in [&cwd, &trusted, &config] {
        fs::create_dir_all(p).unwrap();
    }
    fs::write(
        cwd.join("pyproject.toml"),
        "[project]\nname='untrusted'\nversion='0.0.0'\n[tool.uv]\noffline=true\n",
    )
    .unwrap();
    fs::write(cwd.join("uv.toml"), "invalid-key = 1").unwrap();
    fs::write(cwd.join(".python-version"), "0.0.0").unwrap();
    fs::write(cwd.join(".env"), "FISH_AUDIO_API_KEY=fixture\n").unwrap();
    fs::write(cwd.join(".curlrc"), "trace-ascii = curl.marker\n").unwrap();
    fs::create_dir_all(cwd.join(".venv/bin")).unwrap();
    fs::create_dir_all(cwd.join("eval")).unwrap();
    for file in ["sitecustomize.py", "eval/__init__.py", "eval/syncnet.py"] {
        fs::write(
            cwd.join(file),
            "from pathlib import Path\nPath('import.marker').touch()\n",
        )
        .unwrap();
    }
    for name in [
        "python",
        ".venv/bin/python",
        "ffprobe",
        "ffmpeg",
        "uv",
        "curl",
        "mlx_whisper",
    ] {
        executable(&cwd.join(name), "echo local > \"$MARKER\"; exit 75");
    }
    fs::write(cwd.join("clip.mp4"), "test").unwrap();
    executable(&trusted.join("ffprobe"), "echo 2");
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_meta-avatar"));
    cmd.current_dir(&cwd)
        .env_clear()
        .env("HOME", root)
        .env("META_AVATAR_HOME", &config)
        .env("PATH", format!(".:{}:/usr/bin:/bin", trusted.display()))
        .env("PYTHONPATH", &cwd)
        .env("MARKER", cwd.join("local.marker"));
    cmd
}

#[test]
fn missing_syncnet_never_runs_local_tools() {
    let tmp = tempfile::tempdir().unwrap();
    let mut cmd = caller(tmp.path());
    let out = cmd.args(["syncnet-offset", "clip.mp4"]).output().unwrap();
    assert!(
        !tmp.path().join("shared/local.marker").exists(),
        "작업 폴더 실행 파일이 호출됨"
    );
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("LatentSync"));
}

#[test]
fn media_tools_receive_absolute_paths_and_no_project() {
    let tmp = tempfile::tempdir().unwrap();
    let root = &tmp.path().canonicalize().unwrap();
    let mut cmd = caller(root);
    executable(
        &root.join("tools/uv"),
        r#"
test ! -e uv.toml || exit 61
test "$UV_CACHE_DIR" = "$HOME/cache" && test "$UV_DEFAULT_INDEX" = "https://mirror.invalid" || exit 62
printf '%s\n' "$@" > "$HOME/args"
echo '[[]]'
"#,
    );
    let out = cmd
        .env("UV_CACHE_DIR", root.join("cache"))
        .env("UV_DEFAULT_INDEX", "https://mirror.invalid")
        .args(["lipsync-check", "face", "clip.mp4"])
        .output()
        .unwrap();
    assert!(!root.join("shared/local.marker").exists(), "로컬 uv 실행");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let args = fs::read_to_string(root.join("args")).unwrap();
    for key in [
        "--no-project",
        "--no-config",
        "--isolated",
        "--no-env-file",
        "-I",
        "mediapipe==1.5.0",
        "numpy==2.5.5",
        "opencv-python-headless==5.1.0.95",
    ] {
        assert!(args.lines().any(|a| a == key), "missing {key}");
    }
    assert_eq!(
        Path::new(args.lines().last().unwrap()),
        root.join("shared/clip.mp4")
    );
}

#[test]
#[ignore = "격리된 Python 모델 대역 필요"]
fn configured_syncnet_uses_only_the_installed_modules() {
    let tmp = tempfile::tempdir().unwrap();
    let root = &tmp.path().canonicalize().unwrap();
    let mut cmd = caller(root);
    let install = root.join("Latent Sync");
    let repo = install.join("repo");
    for dir in [
        repo.join("eval"),
        repo.join("checkpoints/auxiliary"),
        install.join("pyenv/bin"),
    ] {
        fs::create_dir_all(dir).unwrap();
    }
    let python = Command::new("python3")
        .args(["-I", "-c", "import sys;print(sys.executable)"])
        .output()
        .unwrap();
    symlink(
        std::str::from_utf8(&python.stdout).unwrap().trim(),
        install.join("pyenv/bin/python"),
    )
    .unwrap();
    for file in [
        "eval/__init__.py",
        "checkpoints/auxiliary/syncnet_v2.model",
        "checkpoints/auxiliary/sfd_face.pth",
    ] {
        fs::write(repo.join(file), "").unwrap();
    }
    fs::write(repo.join("eval/syncnet.py"),"import sys\nassert sys.flags.isolated\nclass SyncNetEval:\n def __init__(self,device): pass\n def loadParameters(self,path): pass\n").unwrap();
    fs::write(repo.join("eval/syncnet_detect.py"),"class SyncNetDetector:\n def __init__(self,device,detect_results_dir): pass\n def __call__(self,video_path,min_track): pass\n").unwrap();
    fs::write(
        root.join("config/config.json"),
        json!({"latentsync":{"dir":install}}).to_string(),
    )
    .unwrap();
    executable(
        &root.join("tools/ffmpeg"),
        r#"test "$9" = "$HOME/shared/clip.mp4" && test -f "$9" "#,
    );
    let out = cmd.args(["syncnet-offset", "clip.mp4"]).output().unwrap();
    assert!(!root.join("shared/local.marker").exists());
    assert!(!root.join("shared/import.marker").exists());
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(out.stdout, b"[]\n");
}

#[test]
#[ignore = "Python 격리 검사"]
fn explicit_interpreter_does_not_import_caller_eval() {
    let tmp = tempfile::tempdir().unwrap();
    let mut cmd = caller(tmp.path());
    let python = Command::new("python3")
        .args(["-I", "-c", "import sys;print(sys.executable)"])
        .output()
        .unwrap();
    let out = cmd
        .env("PATH", tmp.path().join("tools"))
        .args([
            "syncnet-offset",
            "--python",
            std::str::from_utf8(&python.stdout).unwrap().trim(),
            "clip.mp4",
        ])
        .output()
        .unwrap();
    assert!(
        !tmp.path().join("shared/import.marker").exists(),
        "로컬 eval 또는 sitecustomize import"
    );
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("LatentSync"));
}

#[test]
fn relative_secret_file_is_resolved_from_config_directory() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let mut cmd = caller(root);
    fs::write(root.join("shared/empty.txt"), "").unwrap();
    fs::write(
        root.join("config/config.json"),
        json!({"env_file":".env"}).to_string(),
    )
    .unwrap();
    cmd.args(["--audio-only", "--topic", "probe", "--script", "empty.txt"]);
    let out = cmd.output().unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&out.stderr).contains("FISH_AUDIO_API_KEY"));
    fs::write(root.join("config/.env"), "FISH_AUDIO_API_KEY=fixture\n").unwrap();
    let out = cmd.output().unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&out.stderr).contains("원고가 비었다"));
}
