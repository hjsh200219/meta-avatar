"""SyncNet 으로 영상·소리 시차(프레임, 25fps)를 잰다 — LatentSync 환경의 python 으로, LatentSync repo 를 작업 폴더로 실행.

사용: python syncnet_offset.py <영상> [시작초 ...]   (기본 1초·가운데에서 8초씩)
출력 마지막 줄: JSON [[offset, conf], ...] — offset 음수면 소리가 늦다(입이 먼저 움직인다).
가중치: checkpoints/auxiliary/syncnet_v2.model · sfd_face.pth (ByteDance/LatentSync-1.5 auxiliary/)."""
import json
import os
import shutil
import subprocess
import sys
import tempfile

sys.path.insert(0, os.getcwd())
from eval.syncnet import SyncNetEval  # noqa: E402
from eval.syncnet_detect import SyncNetDetector  # noqa: E402


def main():
    video = sys.argv[1]
    dur = float(subprocess.run(["ffprobe", "-v", "error", "-show_entries", "format=duration", "-of", "csv=p=0", video],
                               capture_output=True, text=True, check=True).stdout)
    starts = [float(x) for x in sys.argv[2:]] or sorted({1.0, max(1.0, dur / 2 - 4)})
    net = SyncNetEval(device="cpu")
    net.loadParameters("checkpoints/auxiliary/syncnet_v2.model")
    out = []
    tmp = tempfile.mkdtemp(prefix="syncnet-")
    try:
        for i, s in enumerate(starts):
            clip = os.path.join(tmp, f"c{i}.mp4")
            subprocess.run(["ffmpeg", "-v", "error", "-y", "-ss", str(s), "-t", "8", "-i", video, "-vf",
                            "scale='if(gt(iw,ih),960,540)':-2", "-r", "25", "-c:v", "libx264", "-crf", "16", "-c:a", "aac",
                            clip], check=True)
            res = os.path.join(tmp, f"d{i}")
            SyncNetDetector(device="cpu", detect_results_dir=res)(video_path=clip, min_track=50)
            crop = os.path.join(res, "crop")
            for c in sorted(os.listdir(crop)) if os.path.isdir(crop) else []:
                off, _, conf = net.evaluate(video_path=os.path.join(crop, c), temp_dir=os.path.join(tmp, f"t{i}"))
                out.append([int(off), round(float(conf), 2)])
    finally:
        shutil.rmtree(tmp, ignore_errors=True)
    print(json.dumps(out))


if __name__ == "__main__":
    main()
