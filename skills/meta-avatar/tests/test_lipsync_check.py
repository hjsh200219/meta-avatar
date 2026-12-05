"""lipsync_check.judge 시험 — numpy 가 필요하다: uv run --with numpy --with mediapipe python -m unittest tests/test_lipsync_check.py"""
import os
import sys
import unittest

import numpy as np

sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "scripts"))
import lipsync_check as lc  # noqa: E402


def speech_pattern(n=200):
    # 25fps 8초: 1초 말하고 0.5초 쉬기를 반복
    rms = np.zeros(n)
    for i in range(n):
        rms[i] = 1000.0 + 300 * np.sin(i) if (i % 38) < 25 else 5.0
    return rms


class Judge(unittest.TestCase):
    def test_good_sync_passes(self):
        rms = speech_pattern()
        ap = np.where(rms > 100, 0.06 + 0.02 * np.sin(np.arange(200)), 0.005)
        r = lc.judge(ap, rms)
        self.assertTrue(r["pass"], r)

    def test_mouth_open_in_pauses_warns(self):
        rms = speech_pattern()
        ap = np.where(rms > 100, 0.02, 0.06)  # 쉬는 동안 더 벌림(정밀 립싱크 C 와 같은 증상)
        r = lc.judge(ap, rms)
        self.assertTrue(r["pass"])  # 관문은 검출률뿐 — 입 벌림 비는 경고로만(12-05 판단)
        self.assertIn("쉬는 동안", r["warn"])

    def test_side_face_fails(self):
        rms = speech_pattern()
        ap = np.full(200, np.nan)
        ap[:100] = 0.05  # 절반만 얼굴 검출(측면 장면)
        r = lc.judge(ap, rms)
        self.assertFalse(r["pass"])
        self.assertIn("측면", r["reason"])


class SheetSummary(unittest.TestCase):
    def test_counts_closed_by_kind(self):
        cells = [{"kind": "p", "aperture": 0.002}, {"kind": "p", "aperture": 0.04}, {"kind": "b", "aperture": 0.001},
                 {"kind": "b", "aperture": None}, {"kind": "b", "aperture": 0.03}]
        s = lc.summarize(cells)
        self.assertEqual((s["pause_closed"], s["pause_total"], s["bilabial_closed"], s["bilabial_total"]), (1, 2, 1, 3))
        self.assertIn("쉼 닫힘 1/2", s["text"])


if __name__ == "__main__":
    unittest.main()


class Frontal(unittest.TestCase):  # Astra 지적 8 — 관문은 얼굴 검출이 아니라 정면
    def pts(self, nose_x):
        from types import SimpleNamespace as P
        p = [P(x=0.5, y=0.5) for _ in range(300)]
        p[33], p[263], p[1] = P(x=0.3, y=0.4), P(x=0.7, y=0.4), P(x=nose_x, y=0.5)
        return p

    def test_frontal_and_side(self):
        self.assertTrue(lc.is_frontal(self.pts(0.5)))
        self.assertFalse(lc.is_frontal(self.pts(0.35)))

    def test_corr_warning_is_reference_only(self):
        rms = speech_pattern()
        r = lc.judge(np.full(200, 0.03), rms)
        self.assertNotIn("따라가지 않음", r["warn"])
