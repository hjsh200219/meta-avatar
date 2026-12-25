use super::*;
use std::process::Command;
fn ff(args: &[&str], path: &Path) {
    let mut c = Command::new("ffmpeg");
    c.args(["-v", "error", "-y"]).args(args).arg(path);
    output(&mut c).unwrap();
}
#[test]
#[ignore = "ffmpeg와 ffprobe 필요"]
fn no_face_preserves_original_audio_and_tail() {
    let d = tempfile::tempdir().unwrap();
    let orig = d.path().join("o.mp4");
    let relip = d.path().join("r.mp4");
    let out = d.path().join("x.mp4");
    ff(
        &[
            "-f",
            "lavfi",
            "-i",
            "color=red:s=32x32:r=25:d=2",
            "-f",
            "lavfi",
            "-i",
            "anullsrc=r=44100:cl=mono",
            "-t",
            "2",
            "-c:v",
            "libx264",
            "-pix_fmt",
            "yuv420p",
        ],
        &orig,
    );
    ff(
        &[
            "-f",
            "lavfi",
            "-i",
            "color=blue:s=32x32:r=25:d=1",
            "-c:v",
            "libx264",
            "-pix_fmt",
            "yuv420p",
        ],
        &relip,
    );
    let info = probe(&orig).unwrap();
    let alpha = frame_alpha(count_frames(&orig).unwrap(), &[(0.5, 1.8)], 25.0);
    assert_eq!(
        splice_frames(
            &orig,
            &relip,
            &out,
            &[(0.5, 1.8)],
            &Geometry::new(),
            info,
            &alpha
        )
        .unwrap()["frames_blended"],
        0
    );
    for at in ["0.7", "1.5"] {
        let raw = output(
            Command::new("ffmpeg")
                .args(["-v", "error", "-ss", at, "-i"])
                .arg(&out)
                .args([
                    "-frames:v",
                    "1",
                    "-vf",
                    "scale=1:1",
                    "-f",
                    "rawvideo",
                    "-pix_fmt",
                    "rgb24",
                    "-",
                ]),
        )
        .unwrap();
        assert!(raw[0] > raw[2]);
    }
    let raw = output(
        Command::new("ffprobe")
            .args([
                "-v",
                "error",
                "-show_entries",
                "stream=codec_type",
                "-of",
                "csv=p=0",
            ])
            .arg(&out),
    )
    .unwrap();
    assert!(
        String::from_utf8(raw)
            .unwrap()
            .split_whitespace()
            .any(|s| s == "audio")
    );
}
#[test]
#[ignore = "ffmpeg와 ffprobe 필요"]
fn untouched_frames_keep_luma() {
    let d = tempfile::tempdir().unwrap();
    let orig = d.path().join("o.mp4");
    let out = d.path().join("x.mp4");
    ff(
        &[
            "-f",
            "lavfi",
            "-i",
            "testsrc2=s=64x64:r=25:d=1",
            "-c:v",
            "libx264",
            "-pix_fmt",
            "yuv420p",
            "-colorspace",
            "bt709",
            "-color_primaries",
            "bt709",
            "-color_trc",
            "bt709",
            "-color_range",
            "tv",
        ],
        &orig,
    );
    let info = probe(&orig).unwrap();
    let alpha = frame_alpha(count_frames(&orig).unwrap(), &[], 25.0);
    splice_frames(&orig, &orig, &out, &[], &Geometry::new(), info, &alpha).unwrap();
    let luma = |p: &Path| {
        let raw = output(
            Command::new("ffmpeg")
                .args(["-v", "error", "-i"])
                .arg(p)
                .args(["-pix_fmt", "yuv420p", "-f", "rawvideo", "-"]),
        )
        .unwrap();
        let y: Vec<_> = raw
            .as_chunks::<{ 64 * 64 * 3 / 2 }>()
            .0
            .iter()
            .flat_map(|frame| frame[..64 * 64].iter().copied())
            .collect();
        y.iter().map(|v| f64::from(*v)).sum::<f64>() / y.len() as f64
    };
    assert!((luma(&orig) - luma(&out)).abs() < 0.3);
}
#[test]
#[ignore = "기준 커밋과 Python NumPy 필요 — docs/rust-port.md"]
fn compositing_matches_numpy() {
    let script = r#"
import json, subprocess, types, sys
import numpy as np
lc=types.ModuleType('lipsync_check')
exec(subprocess.check_output(['git','show','1012242f6c0539f4412c6d966c0ad887ed261c22:skills/meta-avatar/scripts/lipsync_check.py']),lc.__dict__)
sys.modules['lipsync_check']=lc
sm=types.ModuleType('splice_mouth');sm.__file__='splice_mouth.py'
exec(subprocess.check_output(['git','show','1012242f6c0539f4412c6d966c0ad887ed261c22:skills/meta-avatar/scripts/splice_mouth.py']),sm.__dict__)
w,h=40,30
n=w*h
outputs=[]
for seed in range(100):
    aa=np.array([(i*37+seed*53)%256 for i in range(n*3)],np.uint8)
    bb=np.array([(i*23+seed*31)%256 for i in range(n*3)],np.uint8)
    a=np.moveaxis(aa.reshape(3,h,w),0,-1).astype(np.float32)
    b=np.moveaxis(bb.reshape(3,h,w),0,-1).astype(np.float32)
    cx,cy,fl=20.123+seed*0.011,20.227-seed*0.009,13.919+seed*0.013
    mask=sm.mouth_mask((h,w),cx,cy,fl)
    yy,xx=np.mgrid[0:h,0:w][(slice(None),slice(None,None,7),slice(None,None,7))].astype(np.float32)
    far=np.sqrt(((xx-cx)/(0.30*fl))**2+((yy-cy)/(0.19*fl))**2)>2.0
    b=sm.color_match(b,a,None,fit=sm.color_fit(b[::7,::7],a[::7,::7],far))
    mm=(mask*0.5)[...,None]
    mix=np.clip(a*(1-mm)+b*mm+0.5,0,255).astype(np.uint8)
    outputs.append(np.ascontiguousarray(np.moveaxis(mix,-1,0)).ravel().tolist())
print(json.dumps(outputs))
"#;
    let expected: Vec<Vec<u8>> = serde_json::from_slice(
        &output(Command::new("python3").args(["-c", script]))
            .expect("기준 커밋과 Python NumPy를 확인하세요. docs/rust-port.md 참고"),
    )
    .unwrap();
    let (w, h) = (40, 30);
    for (seed, expected) in expected.iter().enumerate() {
        let a: Vec<_> = (0..w * h * 3)
            .map(|i| ((i * 37 + seed * 53) % 256) as u8)
            .collect();
        let b: Vec<_> = (0..w * h * 3)
            .map(|i| ((i * 23 + seed * 31) % 256) as u8)
            .collect();
        let actual = blend(
            &a,
            &b,
            w,
            h,
            [
                20.123 + seed as f64 * 0.011,
                20.227 - seed as f64 * 0.009,
                13.919 + seed as f64 * 0.013,
                0.03,
            ],
            0.5,
        );
        assert_eq!(&actual, expected, "seed {seed}");
    }
}
