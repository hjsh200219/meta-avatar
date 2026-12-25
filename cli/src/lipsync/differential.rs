use super::*;

#[test]
#[ignore = "기준 커밋과 Python NumPy 필요 — docs/rust-port.md"]
fn judge_matches_legacy_patterns() {
    let script = r#"
import json, subprocess, types, sys
import numpy as np
m=types.ModuleType('legacy')
exec(subprocess.check_output(['git','show','1012242f6c0539f4412c6d966c0ad887ed261c22:skills/meta-avatar/scripts/lipsync_check.py']),m.__dict__)
out=[]
for seed in range(250):
    n=50+seed
    rms=[1000+300*np.sin(i+seed) if (i%38)<25 else 5 for i in range(n)]
    ap=[float('nan') if (i+seed)%23==0 else (0.06+0.02*np.sin(i+seed) if rms[i]>100 else 0.005) for i in range(n)]
    if seed%7==0: ap=[float('nan') if i<n//2 else 0.05 for i in range(n)]
    out.append(m.judge(ap,rms))
print(json.dumps(out,ensure_ascii=False,allow_nan=False))
"#;
    let expected: Value = serde_json::from_slice(
        &output(Command::new("python3").args(["-c", script]))
            .expect("기준 커밋과 Python NumPy를 확인하세요. docs/rust-port.md 참고"),
    )
    .unwrap();
    for seed in 0..250 {
        let n = 50 + seed;
        let rms: Vec<_> = (0..n)
            .map(|i| {
                if i % 38 < 25 {
                    1000.0 + 300.0 * ((i + seed) as f64).sin()
                } else {
                    5.0
                }
            })
            .collect();
        let ap: Vec<_> = (0..n)
            .map(|i| {
                if seed % 7 == 0 {
                    if i < n / 2 { f64::NAN } else { 0.05 }
                } else if (i + seed) % 23 == 0 {
                    f64::NAN
                } else if rms[i] > 100.0 {
                    0.06 + 0.02 * ((i + seed) as f64).sin()
                } else {
                    0.005
                }
            })
            .collect();
        assert_eq!(judge(&ap, &rms), expected[seed], "seed {seed}");
    }
}
