#!/usr/bin/env python3
"""렌더된 아바타 영상의 립싱크를 구간마다 검사한다 — meta_avatar.py 가 렌더 뒤 반드시 부른다(2026-12-05 사용자
「영상 제작 후 립싱크를 확인하는 과정을 꼭 고치도록 설정」).

방법: mediapipe FaceLandmarker 로 프레임마다 입술 안쪽(13·14) 간격을 얼굴 길이(10·152)로 나눠 입 벌림을 재고,
음성 크기(RMS)와 0.2초 평활 뒤 비교한다.
  - 정면 얼굴 비율 < 0.8 → 실패(측면·가림 — 코가 두 눈 사이 가운데 40% 밖이면 정면 아님, 12-05 Astra 지적 뒤 검출→정면)
  - 말/쉼 입 벌림 비 < 1.1 → 경고(쉬는 동안 입을 더 벌리거나 비슷하다)
  - 평활 상관 < 0.1 → 경고(참고값 — 시차는 SyncNet 으로 따로 잰다, r 0.03~0.16 으로 약하다)
합격선 근거(2026-12-05 실측, 전체 구간): 쉼 넣은 Casey A 1.20·0.15 / 쉼 없는 v1 1.40·0.21 / 정밀 립싱크 C 0.92·0.05(나빠 보임) /
측면 섞인 제스처 판 검출 65%.

관문은 정면 얼굴 비율만이다. 말/쉼 비·상관은 장면마다 흔들리고 사용자가 거절한 판이 더 높게 나와(12-05 실측)
경고로만 남긴다. 사람이 보는 증거는 `sheet` 가 만드는 입 모양 시트(ㅁ·ㅂ·ㅍ 시작·문장 사이 쉼)다.

실행: uv run --python 3.12 --with mediapipe --with numpy --with opencv-python-headless python -I lipsync_check.py
        check VIDEO 0-6.2 6.2-13.6 …        → JSON 한 줄(구간별 detect·ratio·corr·pass·warn)
        sheet VIDEO OUT.jpg 1.2 3.4 …       → 시각마다(±1프레임 중 가장 닫힌 프레임) 입 주변을 잘라 한 장으로
모델: ~/.cache/meta-avatar/face_landmarker.task(없으면 내려받는다, Google 공개 모델 3.7MB)
"""
import json
import os
import subprocess
import sys
import urllib.request

import numpy as np

FPS = 25
MODEL = os.path.expanduser("~/.cache/meta-avatar/face_landmarker.task")
MODEL_URL = "https://storage.googleapis.com/mediapipe-models/face_landmarker/face_landmarker/float16/1/face_landmarker.task"
MIN_DETECT, MIN_RATIO, MIN_CORR = 0.8, 1.1, 0.1


def landmarker():
    if not os.path.isfile(MODEL):
        os.makedirs(os.path.dirname(MODEL), exist_ok=True)
        urllib.request.urlretrieve(MODEL_URL, MODEL)
    import mediapipe as mp
    from mediapipe.tasks.python import BaseOptions, vision
    opts = vision.FaceLandmarkerOptions(base_options=BaseOptions(model_asset_path=MODEL),
                                        running_mode=vision.RunningMode.IMAGE, num_faces=1)
    return mp, vision.FaceLandmarker.create_from_options(opts)


def size(path):
    out = subprocess.run(["ffprobe", "-v", "error", "-select_streams", "v:0", "-show_entries", "stream=width,height",
                          "-of", "csv=p=0", path], capture_output=True, text=True, check=True).stdout.strip()
    w, h = map(int, out.split(",")[:2])
    return w, h


def is_frontal(p):
    """코(1)가 두 눈 바깥쪽(33·263) 사이 가운데 40% 안에 있으면 정면."""
    lo, hi = sorted((p[33].x, p[263].x))
    return lo + (hi - lo) * 0.3 <= p[1].x <= lo + (hi - lo) * 0.7


def aperture(mp, lm, path, t0, t1, frontal_only=False):
    w, h = size(path)
    W = 360 if w <= h else 640
    H = int(round(h * W / w / 2) * 2)  # 화면 비율을 지킨다(가로 영상을 세로로 줄이면 얼굴을 못 찾는다)
    raw = subprocess.run(["ffmpeg", "-v", "error", "-ss", str(t0), "-t", str(t1 - t0), "-i", path, "-vf",
                          f"fps={FPS},scale={W}:{H}", "-pix_fmt", "rgb24", "-f", "rawvideo", "-"],
                         capture_output=True, check=True).stdout
    frames = np.frombuffer(raw, np.uint8).reshape(-1, H, W, 3)
    out = []
    for im in frames:
        r = lm.detect(mp.Image(image_format=mp.ImageFormat.SRGB, data=np.ascontiguousarray(im)))
        if not r.face_landmarks:
            out.append(np.nan)
            continue
        p = r.face_landmarks[0]
        if frontal_only and not is_frontal(p):  # 관문은 얼굴 검출이 아니라 정면 비율(12-05 Astra 지적)
            out.append(np.nan)
            continue
        out.append(abs(p[14].y - p[13].y) / (abs(p[152].y - p[10].y) or 1))
    return np.array(out)


def loudness(path, t0, t1):
    a = subprocess.run(["ffmpeg", "-v", "error", "-ss", str(t0), "-t", str(t1 - t0), "-i", path, "-ac", "1", "-ar", "16000",
                        "-f", "s16le", "-"], capture_output=True, check=True).stdout
    a = np.frombuffer(a, np.int16).astype(float)
    hop = 16000 // FPS
    return np.array([np.sqrt((a[i * hop:(i + 1) * hop] ** 2).mean()) for i in range(len(a) // hop)])


def smooth(x, k=5):
    return np.convolve(x, np.ones(k) / k, mode="same")


def judge(ap, rms):
    """구간 하나의 판정 — 순수 함수(시험 대상)."""
    n = min(len(ap), len(rms))
    ap, rms = np.asarray(ap[:n], float), np.asarray(rms[:n], float)
    ok = ~np.isnan(ap)
    det = float(ok.mean()) if n else 0.0
    res = {"detect": round(det, 2), "ratio": None, "corr": None, "pass": False, "reason": "", "warn": ""}
    if det < MIN_DETECT:
        res["reason"] = f"정면 얼굴 {det:.0%} — 측면·가림(정면 아바타로 바꾼다)"
        return res
    a, r = smooth(np.where(ok, ap, np.nanmean(ap))), smooth(rms)
    speech = r > 0.25 * np.percentile(r, 95)
    corr = float(np.corrcoef(a, r)[0, 1]) if a.std() > 0 and r.std() > 0 else 0.0
    ratio = float(a[speech].mean() / max(a[~speech].mean(), 1e-6)) if (~speech).sum() >= 5 else None
    res.update(corr=round(corr, 2), ratio=None if ratio is None else round(ratio, 2))
    bad = []
    if ratio is not None and ratio < MIN_RATIO:
        bad.append(f"쉬는 동안 입이 닫히지 않음(말/쉼 {ratio:.2f} < {MIN_RATIO})")
    if corr < MIN_CORR:
        bad.append(f"입 벌림–소리 상관 낮음(참고값 {corr:.2f} — 시차는 SyncNet 으로 따로 잰다)")
    res["pass"], res["warn"] = True, " · ".join(bad)  # 관문은 검출률뿐 — 나머지는 경고(12-05 판단 근거는 머리말)
    return res


CLOSED = 0.012  # 입술 안쪽 간격 / 얼굴 길이 — 이보다 작으면 닫힘


def summarize(cells):
    """칸마다 닫힘 여부를 세어 요약 — 쉼(p)·입술소리(b) 따로. 얼굴을 못 찾은 칸(aperture None)은 닫히지 않은 것으로 센다."""
    def count(kind):
        c = [x for x in cells if x["kind"] == kind]
        return sum(1 for x in c if x["aperture"] is not None and x["aperture"] < CLOSED), len(c)
    pc, pt = count("p")
    bc, bt = count("b")
    return {"pause_closed": pc, "pause_total": pt, "bilabial_closed": bc, "bilabial_total": bt,
            "text": f"쉼 닫힘 {pc}/{pt} · ㅁ·ㅂ·ㅍ 닫힘 {bc}/{bt}"}


def sheet(path, out, items, cell=(200, 140), per_row=6):
    """시각마다 프레임을 꺼내 입 주변(입꼬리 61·291, 코밑 2, 턱 152 기준)을 잘라 격자 한 장으로 만든다.
    items: [(종류 p|b, 시각)]. 칸마다 종류·시각·닫힘(입술 안쪽 간격)을 적는다."""
    import cv2
    mp, lm = landmarker()
    cells, info = [], []
    for kind, t in items:
        best = None  # ±1프레임(40ms) 안에서 가장 닫힌 프레임 — 한 프레임 어긋남은 사람이 구별하지 못한다(12-05 Fable)
        for dt in (-1.0 / FPS, 0.0, 1.0 / FPS):
            raw = subprocess.run(["ffmpeg", "-v", "error", "-ss", f"{max(0.0, t + dt):.3f}", "-i", path, "-frames:v", "1",
                                  "-f", "image2pipe", "-vcodec", "png", "-"], capture_output=True, check=True).stdout
            im_ = cv2.cvtColor(cv2.imdecode(np.frombuffer(raw, np.uint8), cv2.IMREAD_COLOR), cv2.COLOR_BGR2RGB)
            r_ = lm.detect(mp.Image(image_format=mp.ImageFormat.SRGB, data=np.ascontiguousarray(im_)))
            ap_ = None
            if r_.face_landmarks:
                q = r_.face_landmarks[0]
                ap_ = abs(q[14].y - q[13].y) / (abs(q[152].y - q[10].y) or 1)
            if best is None or (ap_ is not None and (best[2] is None or ap_ < best[2])):
                best = (im_, r_, ap_)
        im, r, ap = best
        h, w = im.shape[:2]
        if r.face_landmarks:
            p = r.face_landmarks[0]
            x0, x1 = p[61].x * w, p[291].x * w
            y0, y1 = p[2].y * h, p[152].y * h
            pad = (x1 - x0) * 0.35
            box = [int(max(0, x0 - pad)), int(max(0, y0)), int(min(w, x1 + pad)), int(min(h, y1))]
            crop = im[box[1]:box[3], box[0]:box[2]]
        else:
            crop = np.zeros((cell[1], cell[0], 3), np.uint8)  # 얼굴 없음 = 검은 칸(측면·가림)
        c = cv2.resize(crop, cell)
        closed = ap is not None and ap < CLOSED
        label = f"{'PAUSE' if kind == 'p' else 'M/B/P'} {t:.1f}s {'CLOSED' if closed else 'OPEN'}"
        cv2.rectangle(c, (0, 0), (cell[0], 22), (0, 0, 0), -1)
        cv2.putText(c, label, (4, 16), cv2.FONT_HERSHEY_SIMPLEX, 0.45, (90, 220, 90) if closed else (255, 120, 120), 1, cv2.LINE_AA)
        cells.append(c)
        info.append({"kind": kind, "t": t, "aperture": None if ap is None else round(ap, 4)})
    while len(cells) % per_row:
        cells.append(np.full((cell[1], cell[0], 3), 255, np.uint8))
    rows = [np.hstack(cells[i:i + per_row]) for i in range(0, len(cells), per_row)]
    cv2.imwrite(out, cv2.cvtColor(np.vstack(rows), cv2.COLOR_RGB2BGR))
    return {**summarize(info), "cells": info}


def face(image):
    """그림 한 장에 얼굴이 잡히는지 — 복장 아바타 미리보기 확인용. 코가 두 눈 사이에 있으면 정면으로 본다."""
    import cv2
    mp, lm = landmarker()
    im = cv2.imdecode(np.fromfile(image, np.uint8), cv2.IMREAD_COLOR)
    if im is None:
        return {"face": False, "reason": "그림을 읽지 못함"}
    im = cv2.cvtColor(im, cv2.COLOR_BGR2RGB)
    r = lm.detect(mp.Image(image_format=mp.ImageFormat.SRGB, data=np.ascontiguousarray(im)))
    if not r.face_landmarks:
        return {"face": False, "reason": "얼굴 없음"}
    p = r.face_landmarks[0]
    frontal = is_frontal(p)
    return {"face": bool(frontal), "reason": "" if frontal else "측면 얼굴"}


def main():
    if sys.argv[1] == "face":
        print(json.dumps(face(sys.argv[2]), ensure_ascii=False))
        return
    if sys.argv[1] == "sheet":
        items = [(x.split(":")[0], float(x.split(":")[1])) if ":" in x else ("b", float(x)) for x in sys.argv[4:]]
        print(json.dumps(sheet(sys.argv[2], sys.argv[3], items), ensure_ascii=False))
        return
    if sys.argv[1] == "check":
        sys.argv.pop(1)
    path, segs = sys.argv[1], sys.argv[2:]
    mp, lm = landmarker()
    out = []
    for seg in segs:
        t0, t1 = map(float, seg.split("-"))
        r = judge(aperture(mp, lm, path, t0, t1, frontal_only=True), loudness(path, t0, t1))
        r["range"] = [t0, t1]
        out.append(r)
    print(json.dumps(out, ensure_ascii=False))


if __name__ == "__main__":
    main()
