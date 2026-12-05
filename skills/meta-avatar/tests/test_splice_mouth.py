"""splice_mouth 시험 — numpy 가 필요하다:
uv run -q --python 3.12 --with mediapipe --with numpy --with opencv-python-headless python -m unittest tests/test_splice_mouth.py"""
import os
import subprocess
import sys
import tempfile
import unittest

import numpy as np

sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "scripts"))
import splice_mouth as sm  # noqa: E402


class FrameAlpha(unittest.TestCase):
    def test_edges_half_inside_full(self):  # Fable 1 — 창 첫·끝 프레임은 반만 섞어 튐을 줄인다
        a = sm.frame_alpha(20, [(0.2, 0.4)], 25)  # 프레임 5~9
        self.assertEqual(list(a[4:11]), [0, 0.5, 1, 1, 1, 0.5, 0])

    def test_short_window_no_half(self):
        a = sm.frame_alpha(10, [(0.2, 0.28)], 25)  # 두 프레임
        self.assertEqual(list(a[4:8]), [0, 1, 1, 0])


class ColorMatch(unittest.TestCase):
    def test_global_shift_removed(self):  # Fable 1 — LatentSync 출력이 전체로 어둡다(-3.8)
        rng = np.random.default_rng(0)
        a = rng.uniform(20, 230, (40, 30, 3)).astype(np.float32)
        b = a * 0.96 - 3.0
        far = np.ones((40, 30), bool)
        self.assertLess(np.abs(sm.color_match(b, a, far) - a).max(), 0.5)


class MouthMask(unittest.TestCase):
    def test_center_one_far_zero(self):
        m = sm.mouth_mask((200, 100), cx=50, cy=120, fl=100)
        self.assertAlmostEqual(float(m[120, 50]), 1.0, places=2)
        self.assertEqual(float(m[10, 50]), 0.0)       # 이마
        self.assertEqual(float(m[120, 2]), 0.0)       # 얼굴 옆
        self.assertTrue(0 < float(m[120, 78]) < 1)    # 가장자리는 부드럽게


class NoFaceKeepsOriginal(unittest.TestCase):
    def test_overlay_never_without_face(self):  # 얼굴을 못 찾으면 원본 — 그리고 보정본이 끝난 뒤 마지막 프레임 반복 금지
        d = tempfile.mkdtemp()
        orig, relip, out = (os.path.join(d, n) for n in ("o.mp4", "r.mp4", "x.mp4"))
        subprocess.run(["ffmpeg", "-v", "error", "-y", "-f", "lavfi", "-i", "color=red:s=32x32:r=25:d=2", "-f", "lavfi",
                        "-i", "anullsrc=r=44100:cl=mono", "-t", "2", "-c:v", "libx264", "-pix_fmt", "yuv420p", orig], check=True)
        subprocess.run(["ffmpeg", "-v", "error", "-y", "-f", "lavfi", "-i", "color=blue:s=32x32:r=25:d=1",
                        "-c:v", "libx264", "-pix_fmt", "yuv420p", relip], check=True)
        info = sm.splice(orig, relip, out, [(0.5, 1.8)])
        self.assertEqual(info["frames_blended"], 0)
        self.assertEqual(sm.apertures(orig, [(0.5, 0.9)]), [None])  # 얼굴 없음
        raw = subprocess.run(["ffmpeg", "-v", "error", "-ss", "0.7", "-i", out, "-frames:v", "1", "-vf", "scale=1:1",
                              "-f", "rawvideo", "-pix_fmt", "rgb24", "-"], capture_output=True, check=True).stdout
        self.assertGreater(raw[0], raw[2])
        probe = subprocess.run(["ffprobe", "-v", "error", "-show_entries", "stream=codec_type", "-of", "csv=p=0", out],
                               capture_output=True, text=True).stdout.split()
        self.assertIn("audio", probe)


class KeepsBrightness(unittest.TestCase):
    def test_untouched_frames_same_luma(self):  # RGB 왕복은 Y 를 1.6 낮췄다(12-05 실측) — 섞지 않은 프레임은 그대로
        d = tempfile.mkdtemp()
        orig, out = os.path.join(d, "o.mp4"), os.path.join(d, "x.mp4")
        subprocess.run(["ffmpeg", "-v", "error", "-y", "-f", "lavfi", "-i", "testsrc2=s=64x64:r=25:d=1", "-c:v", "libx264",
                        "-pix_fmt", "yuv420p", "-colorspace", "bt709", "-color_primaries", "bt709", "-color_trc", "bt709",
                        "-color_range", "tv", orig], check=True)
        sm.splice(orig, orig, out, [])

        def y(p):
            raw = subprocess.run(["ffmpeg", "-v", "error", "-i", p, "-pix_fmt", "yuv420p", "-f", "rawvideo", "-"],
                                 capture_output=True, check=True).stdout
            return np.frombuffer(raw, np.uint8).reshape(-1, 64 * 64 * 3 // 2)[:, :64 * 64].astype(float).mean()
        self.assertLess(abs(y(orig) - y(out)), 0.3)


if __name__ == "__main__":
    unittest.main()
