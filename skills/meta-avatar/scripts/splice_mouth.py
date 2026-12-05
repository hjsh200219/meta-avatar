#!/usr/bin/env python3
"""LatentSync 보정본을 입 주변에만, 입술을 닫아야 하는 짧은 창에서만 원본(HeyGen) 위에 덧씌운다.

2026-12-05 Fable 검토 실측(남성판 창 27개):
  - 화면 전체를 갈아 끼우면 창마다 프레임 평균 밝기가 -3.75 떨어지고(LatentSync 출력이 전체로 어둡다),
    이마 선명도 0.69배·전환 프레임 변화 1.73배 — 0.2초마다 얼굴이 깜빡인다.
  - 입 주변 타원 마스크 + 얼굴 밖 색 맞추기 + 창 첫·끝 프레임 반 섞기로 밝기 차 +0.02, 전환 변화 1.00,
    ㅁ·ㅂ·ㅍ 닫힘 유지(시제품).
  - 원본이 이미 닫은 입술소리는 덮지 않는다 — `apertures` 로 재서 호출부가 뺀다(덮을수록 이음매가 늘어난다).
얼굴을 못 찾은 프레임과 보정본이 끝난 뒤 프레임은 원본 그대로다(마지막 프레임 반복 금지 — 12-05 Astra 지적).

실행: uv run --python 3.12 --with mediapipe --with numpy --with opencv-python-headless python -I splice_mouth.py
        ORIGINAL RELIP OUT '[[a,b],...]'   → JSON 한 줄(창 수·섞은 프레임)
        apertures VIDEO '[[a,b],...]'      → 창마다 최소 입 벌림 JSON 목록
"""
import json
import os
import subprocess
import sys

import numpy as np

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from lipsync_check import landmarker  # noqa: E402

DET_W = 360  # 얼굴 찾기용 축소 폭


def frame_alpha(n, windows, fps):
    """프레임마다 보정본 비중 — 창 안 1, 세 프레임 이상인 창의 첫·끝 프레임 0.5, 밖 0."""
    a = np.zeros(n, np.float32)
    for s, e in windows:
        i0, i1 = int(np.ceil(s * fps - 1e-6)), min(n, int(np.ceil(e * fps - 1e-6)))
        if i1 <= i0:
            continue
        a[i0:i1] = np.maximum(a[i0:i1], 1.0)
        if i1 - i0 >= 3:
            a[i0] = a[i1 - 1] = 0.5
    return a


def mouth_mask(shape, cx, cy, fl):
    """입 중심 (cx, cy)·얼굴 길이 fl(픽셀)로 타원 마스크 — 안쪽 1, 가장자리로 부드럽게 0(Fable 시제품 값)."""
    h, w = shape
    yy, xx = np.mgrid[0:h, 0:w].astype(np.float32)
    d = np.sqrt(((xx - cx) / (0.30 * fl)) ** 2 + ((yy - cy) / (0.19 * fl)) ** 2)
    return np.clip((1.25 - d) / 0.5, 0, 1)


def color_fit(b, a, far):
    """채널마다 (기울기, 절편) — 얼굴에서 먼 화소(far)에서 보정본 b 를 원본 a 에 맞추는 선형 보정."""
    out = []
    for c in range(3):
        x, y = b[..., c][far], a[..., c][far]
        out.append(tuple(np.polyfit(x, y, 1)) if x.size >= 10 and x.std() > 1e-3 else (1.0, 0.0))
    return out


def color_match(b, a, far, fit=None):
    """보정본 b 의 색을 원본 a 에 맞춘다(fit 을 주면 그 계수로 — 성긴 격자에서 구한 계수를 전체에 쓸 때)."""
    out = b.copy()
    for c, (g, o) in enumerate(fit or color_fit(b, a, far)):
        out[..., c] = g * b[..., c] + o
    return out


def probe(path):
    out = subprocess.run(["ffprobe", "-v", "error", "-select_streams", "v:0", "-show_entries",
                          "stream=width,height,r_frame_rate,color_space", "-of", "json", path],
                         capture_output=True, text=True, check=True).stdout
    st = json.loads(out)["streams"][0]
    num, den = map(int, st["r_frame_rate"].split("/"))
    return st["width"], st["height"], num / den, st.get("color_space") or "bt709"


def reader(path, w, h, fps):
    """YUV 4:4:4 평면으로 읽는다 — RGB 로 풀었다 다시 묶으면 색 행렬이 어긋나 화면 전체 밝기가 1.6 떨어진다
    (12-05 실측: 원본 Y 88.55 → RGB 왕복 86.93, YUV 4:4:4 왕복 88.56)."""
    return subprocess.Popen(["ffmpeg", "-v", "error", "-i", path, "-vf", f"fps={fps},scale={w}:{h}", "-pix_fmt", "yuv444p",
                             "-f", "rawvideo", "-"], stdout=subprocess.PIPE)


def read_frame(proc, size):
    buf = proc.stdout.read(size)
    return buf if len(buf) == size else None


def geometry(original, alpha, w, h, fps):
    """창 프레임마다 (입 중심 x·y, 얼굴 길이, 입 벌림) — 원본을 줄여 얼굴을 찾는다. 얼굴 없으면 None."""
    import mediapipe as mp_
    mp, lm = landmarker()
    dh = int(round(h * DET_W / w / 2) * 2)
    p = subprocess.Popen(["ffmpeg", "-v", "error", "-i", original, "-vf", f"fps={fps},scale={DET_W}:{dh}",
                          "-pix_fmt", "rgb24", "-f", "rawvideo", "-"], stdout=subprocess.PIPE)
    geo, i = {}, 0
    while True:
        buf = read_frame(p, DET_W * dh * 3)
        if buf is None:
            break
        if i < len(alpha) and alpha[i] > 0:
            im = np.frombuffer(buf, np.uint8).reshape(dh, DET_W, 3)
            r = lm.detect(mp.Image(image_format=mp_.ImageFormat.SRGB, data=np.ascontiguousarray(im)))
            if r.face_landmarks:
                q = r.face_landmarks[0]
                fl = abs(q[152].y - q[10].y)
                geo[i] = (q[1].x * w, (q[1].y + 0.21 * fl) * h, fl * h, abs(q[14].y - q[13].y) / (fl or 1))
        i += 1
    p.wait()
    return geo


def count_frames(path):
    out = subprocess.run(["ffprobe", "-v", "error", "-count_packets", "-select_streams", "v:0", "-show_entries",
                          "stream=nb_read_packets", "-of", "csv=p=0", path], capture_output=True, text=True, check=True)
    return int(out.stdout.strip().split(",")[0])


def splice(original, relip, out, windows):
    w, h, fps, matrix = probe(original)
    n = count_frames(original)
    alpha = frame_alpha(n, windows, fps)
    geo = geometry(original, alpha, w, h, fps)
    used = windows  # 이미 닫은 입술소리는 호출부(meta_avatar.open_events)가 뺐다

    # 입력·출력 양쪽에 같은 색 정보를 달아야 ffmpeg 가 몰래 색 행렬을 바꾸지 않는다
    tag = ["-colorspace", matrix, "-color_primaries", matrix, "-color_trc", matrix, "-color_range", "tv"] \
        if matrix == "bt709" else []
    wr = subprocess.Popen(["ffmpeg", "-v", "error", "-y", "-f", "rawvideo", "-pix_fmt", "yuv444p", "-s", f"{w}x{h}",
                           "-r", str(fps), *tag, "-i", "-", "-i", original, "-map", "0:v", "-map", "1:a?",
                           "-c:v", "libx264", "-crf", "18", "-preset", "medium", "-pix_fmt", "yuv420p", *tag,
                           "-c:a", "copy", out], stdin=subprocess.PIPE)
    ra, rb = reader(original, w, h, fps), reader(relip, w, h, fps)
    size, blended, i = w * h * 3, 0, 0
    sub = (slice(None, None, 7), slice(None, None, 7))
    while True:
        fa = read_frame(ra, size)
        if fa is None:
            break
        fb = read_frame(rb, size)  # 보정본이 끝나면 None — 그 뒤는 원본
        if i < n and alpha[i] > 0 and fb is not None and i in geo:
            cx, cy, fl, _ = geo[i]
            a = np.moveaxis(np.frombuffer(fa, np.uint8).reshape(3, h, w), 0, -1).astype(np.float32)  # Y·U·V 채널
            b = np.moveaxis(np.frombuffer(fb, np.uint8).reshape(3, h, w), 0, -1).astype(np.float32)
            m = mouth_mask((h, w), cx, cy, fl)
            yy, xx = np.mgrid[0:h, 0:w][(slice(None),) + sub].astype(np.float32)
            far = np.sqrt(((xx - cx) / (0.30 * fl)) ** 2 + ((yy - cy) / (0.19 * fl)) ** 2) > 2.0
            b = color_match(b, a, None, fit=color_fit(b[sub], a[sub], far))  # 계수는 성긴 격자에서
            mm = (m * alpha[i])[..., None]
            mix = np.clip(a * (1 - mm) + b * mm + 0.5, 0, 255).astype(np.uint8)
            wr.stdin.write(np.ascontiguousarray(np.moveaxis(mix, -1, 0)).tobytes())
            blended += 1
        else:
            wr.stdin.write(fa)
        i += 1
    for p in (ra, rb):
        p.stdout.close()
        p.wait()
    wr.stdin.close()
    if wr.wait():
        raise RuntimeError("splice_mouth: 인코딩 실패")
    return {"windows_used": len(used), "frames_blended": blended}


def apertures(video, events):
    """입술소리 창마다 원본의 최소 입 벌림(얼굴 없으면 None)."""
    w, h, fps, _ = probe(video)
    n = count_frames(video)
    geo = geometry(video, frame_alpha(n, events, fps), w, h, fps)
    out = []
    for s, e in events:
        aps = [geo[i][3] for i in range(int(np.ceil(s * fps - 1e-6)), min(n, int(np.ceil(e * fps - 1e-6)))) if i in geo]
        out.append(round(min(aps), 4) if aps else None)
    return out


def main():
    if sys.argv[1] == "apertures":
        print(json.dumps(apertures(sys.argv[2], [tuple(x) for x in json.loads(sys.argv[3])])))
        return
    orig, relip, out, win = sys.argv[1:5]
    print(json.dumps(splice(orig, relip, out, [tuple(x) for x in json.loads(win)]), ensure_ascii=False))


if __name__ == "__main__":
    main()
