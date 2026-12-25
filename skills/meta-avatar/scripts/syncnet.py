"""LatentSync 전용 모델 호출. 경로는 실행 인자, 요청과 결과는 숫자 배열이다."""
import contextlib
import json
import os
import sys

repo, work = sys.argv[1:]
if not sys.flags.isolated or not os.path.isabs(repo):
    raise RuntimeError("SyncNet requires isolated Python and an absolute repository path")
with contextlib.redirect_stdout(sys.stderr):
    sys.path.insert(0, repo)
    from eval.syncnet import SyncNetEval
    from eval.syncnet_detect import SyncNetDetector
    net = SyncNetEval(device="cpu")
    net.loadParameters(os.path.join(repo, "checkpoints/auxiliary/syncnet_v2.model"))
print(json.dumps([1]), flush=True)
for line in sys.stdin:
    op, i, *crop = json.loads(line)
    with contextlib.redirect_stdout(sys.stderr):
        if op == 0:
            SyncNetDetector(device="cpu", detect_results_dir=os.path.join(work, f"d{i}"))(
                video_path=os.path.join(work, f"c{i}.mp4"), min_track=50)
            answer = []
        else:
            offset, _, confidence = net.evaluate(
                video_path=os.path.join(work, f"e{i}-{crop[0]}.avi"), temp_dir=os.path.join(work, f"t{i}"))
            answer = [int(offset), float(confidence)]
    print(json.dumps(answer, allow_nan=False), flush=True)
