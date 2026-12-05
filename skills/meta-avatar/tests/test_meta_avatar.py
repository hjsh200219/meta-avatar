"""meta_avatar.py 순수 함수 시험 — 문장 나누기·인물 찾기·받아쓰기 점수·정규화 연결."""
import json
import subprocess
from unittest import mock
import os
import re
import sys
import tempfile
import unittest

sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "scripts"))
import meta_avatar as m  # noqa: E402


class SplitSentences(unittest.TestCase):
    def test_one_per_line_kept(self):
        self.assertEqual(m.split_sentences("안녕하세요.\n반갑습니다.\n"), ["안녕하세요.", "반갑습니다."])

    def test_paragraph_split_on_end_marks(self):
        t = "세수하다가 턱선이 예전 같지 않다고 느낄 때 있지? 앞으로는 절대 그렇게 고르지 마. 그 이유 50초 안에 설명해줄게."
        self.assertEqual(m.split_sentences(t), [
            "세수하다가 턱선이 예전 같지 않다고 느낄 때 있지?",
            "앞으로는 절대 그렇게 고르지 마.",
            "그 이유 50초 안에 설명해줄게.",
        ])

    def test_decimal_point_not_split(self):
        self.assertEqual(m.split_sentences("버전 5.6이 나왔어. 좋아."), ["버전 5.6이 나왔어.", "좋아."])

    def test_blank_lines_dropped(self):
        self.assertEqual(m.split_sentences("\n\n가.\n\n나.\n"), ["가.", "나."])


class ResolvePerson(unittest.TestCase):
    def setUp(self):
        self.people = {
            "default": {"fish_voice": "v0"},
            "김민지": {"aliases": ["김민지 원장", "원장"], "fish_voice": "v1"},
        }

    def test_key(self):
        self.assertEqual(m.resolve_person(self.people, "김민지")[0], "김민지")

    def test_alias(self):
        self.assertEqual(m.resolve_person(self.people, "김민지 원장")[0], "김민지")

    def test_none_is_default(self):
        self.assertEqual(m.resolve_person(self.people, None)[0], "default")

    def test_unknown_raises(self):
        with self.assertRaises(KeyError):
            m.resolve_person(self.people, "홍길동")


class Score(unittest.TestCase):
    def test_same_ignores_space_and_punct(self):
        self.assertEqual(m.score("상담은 일 회 충분히 받아봐.", "상담은 일회 충분히 받아봐"), 1.0)

    def test_misread_lower(self):
        self.assertLess(m.score("상담은 일 회 충분히 받아봐.", "상담은 이를 충분히 받아봐."), 0.95)


class Normalize(unittest.TestCase):
    @unittest.skipUnless(os.path.isfile(m.NORMALIZER), "정규화기 없음")
    def test_numbers_spelled_out(self):
        out = m.normalize_texts(["상담은 1회 받아봐.", "24시간 안에", "30% 빨라."])
        self.assertEqual(out, ["상담은 일회 받아봐.", "스물네시간 안에", "삼십퍼센트 빨라."])

    @unittest.skipUnless(os.path.isfile(m.NORMALIZER), "정규화기 없음")
    def test_heard_digits_match_spelled_tts(self):
        # whisper 는 숫자로 적는다(3개·30%·24시간) — 제대로 읽었으면 통과해야 한다(2026-12-05 e2e 에서 0.75 로 오탐)
        tts = "숫자 세개와 삼십퍼센트, 그리고 스물네시간을 제대로 읽는지 들어 보세요."
        heard = "숫자 3개와 30% 그리고 24시간을 제대로 읽는지 들어보세요."
        self.assertGreaterEqual(m.heard_score(tts, heard), m.PASS)


class GroupScenes(unittest.TestCase):
    def test_groups_until_min_then_cuts(self):
        # 문장 길이(초) — 6초 이상 모이면 장면을 끊고, 12초를 넘기지 않는다
        self.assertEqual(m.group_scenes([3, 4, 2, 1.3, 3.8, 4.0, 1.4]), [[0, 1], [2, 3, 4], [5, 6]])

    def test_long_sentence_alone(self):
        self.assertEqual(m.group_scenes([13, 2, 2]), [[0], [1, 2]])

    def test_short_tail_merges_into_previous(self):
        # 마지막 장면이 너무 짧으면(3초 미만) 앞 장면에 붙인다
        self.assertEqual(m.group_scenes([4, 3, 1]), [[0, 1, 2]])

    def test_max_scenes_50(self):
        self.assertLessEqual(len(m.group_scenes([7] * 80)), 50)


class StudioBody(unittest.TestCase):
    def test_scene_shape(self):
        scenes = [{"asset": "a0", "gesture": "hook", "look": "L1"}, {"asset": "a1", "gesture": None, "look": "L2"}]
        b = m.studio_body(scenes, "heygen-avatar-6", "9:16", "t", {"hook": {"motion_prompt": "lean"}})
        self.assertEqual(b["type"], "studio")
        self.assertEqual(len(b["scenes"]), 2)
        i0, i1 = b["scenes"][0]["input"], b["scenes"][1]["input"]
        self.assertEqual((i0["avatar_id"], i0["audio_asset_id"], i0["motion_prompt"]), ("L1", "a0", "lean"))
        self.assertNotIn("motion_prompt", i1)
        self.assertEqual(i0["engine"], {"type": "heygen-avatar-6"})

    def test_rest_prompt_added(self):  # 12-05 A/B: 쉼 입 닫힘 35% → 51%, 말할 때 벌림 그대로
        scenes = [{"asset": "a0", "gesture": "hook", "look": "L1"}, {"asset": "a1", "gesture": None, "look": "L2"}]
        b = m.studio_body(scenes, "heygen-avatar-6", "9:16", "t", {"hook": {"motion_prompt": "lean"}}, rest="REST")
        i0, i1 = b["scenes"][0]["input"], b["scenes"][1]["input"]
        self.assertEqual((i0["motion_prompt"], i1["motion_prompt"]), ("lean REST", "REST"))
        self.assertLessEqual(len(m.REST_PROMPT) + max(len(v["motion_prompt"]) for v in m.load_gestures().values()), 1199)

    def test_rest_prompt_config(self):
        self.assertEqual(m.rest_prompt({}), m.REST_PROMPT)
        self.assertIsNone(m.rest_prompt({"rest_prompt": False}))
        self.assertEqual(m.rest_prompt({"rest_prompt": "x"}), "x")

    def test_single_video_body_has_rest_prompt(self):
        with mock.patch.object(m, "heygen_upload", return_value="as"), \
             mock.patch.object(m, "heygen", return_value={"data": {"video_id": "v"}}) as hg, \
             mock.patch.object(m, "wait_video", return_value=("o.mp4", 3.0)):
            m.make_video("k", "a.mp3", "AV", "heygen-avatar-6", "9:16", "t", "/tmp", motion_prompt="REST")
        self.assertEqual(hg.call_args[0][3]["motion_prompt"], "REST")


class PunchIn(unittest.TestCase):
    def test_odd_scenes_zoomed(self):
        # 장면 경계(초) [6.2, 13.6, 20.4], 전체 27.1 → 2·4번째 장면만 확대
        self.assertEqual(m.zoom_ranges([6.2, 13.6, 20.4], 27.1), [(6.2, 13.6), (20.4, 27.1)])

    def test_single_scene_no_zoom(self):
        self.assertEqual(m.zoom_ranges([], 10.0), [])

    def test_cut_snaps_to_biggest_frame_change(self):
        # 예상 6.0초 근처(±0.2초) 프레임 차이가 가장 큰 곳으로 맞춘다 — 25fps, 6.08초(152번 프레임)에 실제 컷
        diffs = [0.01] * 300
        diffs[152] = 0.9
        diffs[100] = 0.95  # 범위 밖의 큰 변화는 무시
        self.assertAlmostEqual(m.snap_cuts([6.0], diffs, 25)[0], 6.08, places=2)


class SheetTimes(unittest.TestCase):
    def test_bilabial_onsets_and_pauses(self):
        words = [{"word": " 안녕하세요.", "start": 0.3}, {"word": " 마을", "start": 1.0}, {"word": " 브랜드", "start": 2.0},
                 {"word": " 표정", "start": 3.0}, {"word": " 감사", "start": 4.0}, {"word": " 뿌리", "start": 5.0}]
        t = m.sheet_times(words, [1.5, 3.5])
        # ㅁ·ㅂ·ㅍ·ㅃ 시작(+20ms, 종류 b) + 쉼 가운데(종류 p), 시간순
        self.assertEqual(t, [(1.02, "b"), (1.5, "p"), (2.02, "b"), (3.02, "b"), (3.5, "p"), (5.02, "b")])

    def test_capped(self):
        words = [{"word": "마", "start": float(i)} for i in range(40)]
        self.assertLessEqual(len(m.sheet_times(words, [0.5] * 10, cap=18)), 18)


class Outfits(unittest.TestCase):
    def test_shape(self):
        o = m.load_outfits()
        self.assertIn("general", o)
        for k, prof in o.items():
            self.assertTrue(prof["ko"], k)
            self.assertGreaterEqual(len(prof["outfits"]), 2, k)
            for oid, v in prof["outfits"].items():
                self.assertTrue(v["ko"] and v["prompt"], oid)
                self.assertLessEqual(len(v["prompt"]), 1000, oid)  # HeyGen prompt 한도
                self.assertIn("facing the camera", v["prompt"], oid)  # 정면이어야 입을 맞춘다(12-05 실측)

    def test_cache_roundtrip(self):
        with tempfile.TemporaryDirectory() as d:
            path = os.path.join(d, "outfit-looks.json")
            self.assertIsNone(m.cache_get(path, "base1", "medical_knit"))
            m.cache_put(path, "base1", "medical_knit", "look9")
            self.assertEqual(m.cache_get(path, "base1", "medical_knit"), "look9")
            self.assertIsNone(m.cache_get(path, "base2", "medical_knit"))


class SilenceRanges(unittest.TestCase):
    def test_parse_and_shrink(self):
        log = ("[silencedetect @ 0x1] silence_start: 1.10\n[silencedetect @ 0x1] silence_end: 1.60 | silence_duration: 0.50\n"
               "[silencedetect @ 0x1] silence_start: 6.00\n[silencedetect @ 0x1] silence_end: 6.20 | silence_duration: 0.20\n"
               "[silencedetect @ 0x1] silence_start: 9.00\n")
        # 양끝 0.04초를 안쪽으로 줄이고, 줄인 뒤 0.15초 미만은 버린다. 끝나지 않은 마지막 무음은 영상 끝(10.0)까지
        self.assertEqual(m.silence_ranges(log, 10.0), [(1.14, 1.56), (9.04, 10.0)])


class BilabialWindows(unittest.TestCase):
    def test_onset_and_coda(self):
        # 「만든」: 만 초성 ㅁ → 음절 시작 앞 0.08~뒤 0.10 · 「합쳐」: 합 받침 ㅂ → 음절 끝 앞 0.10~뒤 0.08
        words = [{"word": " 합쳐", "start": 4.04, "end": 4.36}, {"word": " 만든", "start": 4.60, "end": 4.92}]
        self.assertEqual(m.bilabial_windows(words), [(4.10, 4.28), (4.52, 4.70)])

    def test_close_windows_merge_and_no_hangul_ignored(self):
        # 「밤비」: 밤 초성 ㅁ·받침 ㅁ, 비 초성 ㅂ — 서로 붙은 창은 하나로. 숫자·영문은 건너뛴다
        words = [{"word": " 밤비", "start": 1.0, "end": 1.4}, {"word": " PC 30", "start": 2.0, "end": 2.4}]
        self.assertEqual(m.bilabial_windows(words), [(0.92, 1.30)])

    def test_empty(self):
        self.assertEqual(m.bilabial_windows([]), [])


class SyncDelay(unittest.TestCase):
    # SyncNet offset 음수 = 소리가 늦음(입이 먼저). HeyGen 은 -1~-3 프레임(12-05 실측) → 영상을 그만큼 늦춘다
    def test_median_of_confident(self):
        self.assertEqual(m.sync_delay([(-2, 7.1), (-2, 7.6)]), (2, "SyncNet"))

    def test_low_confidence_dropped(self):
        self.assertEqual(m.sync_delay([(-3, 6.4), (-1, 2.0)]), (3, "SyncNet"))

    def test_no_measure_uses_default(self):
        self.assertEqual(m.sync_delay([]), (2, "기본값"))

    def test_video_late_or_huge_is_clamped(self):
        self.assertEqual(m.sync_delay([(1, 6.0)]), (0, "SyncNet"))
        self.assertEqual(m.sync_delay([(-9, 6.0)]), (5, "SyncNet"))


class PhraseRhythm(unittest.TestCase):
    # 사람은 말 덩어리 끝 음절을 늘인다 — 주제·연결 어미·쉼표 뒤와 문장 끝 단어만 늘인다(12-05 실측 nPVI 25 → 35)
    def test_phrase_final_rules(self):
        words = ["목소리는", "피시", "오디오가", "원고를", "읽어", "만들었고,", "화면", "속", "아바타는", "헤이젠이",
                 "그", "음성에", "맞춰", "입", "모양과", "표정을", "움직였습니다."]
        got = [i for i, f in enumerate(m.phrase_final(words)) if f]
        self.assertEqual(got, [0, 5, 8, 16])

    def test_short_sentence_only_last(self):
        self.assertEqual(m.phrase_final(["안녕하세요."]), [True])
        self.assertEqual(m.phrase_final(["끝까지", "봐", "주셔서", "감사합니다."]), [False, False, True, True])

    def test_nouns_with_ending_letters_not_final(self):
        # 화면·광고·정도 는 명사 — 「하면·했고·없이도」 같은 활용형만 끊는다
        self.assertEqual(m.phrase_final(["화면", "광고", "정도", "이렇게", "하면,", "끝."]),
                         [False, False, False, False, True, True])
        self.assertEqual(m.phrase_final(["녹음", "없이도", "만들", "수", "있습니다."]), [False, True, False, False, True])
        self.assertEqual(m.phrase_final(["문서", "독서", "고를", "수", "있어서", "좋습니다."]),
                         [False, False, False, False, True, True])

    def test_adnominal_not_final(self):
        # 「만들 수 있는 방법」의 「있는」은 꾸미는 말이라 끊지 않는다
        self.assertEqual(m.phrase_final(["만들", "수", "있는", "방법이", "많습니다."]), [False, False, False, False, True])

    def test_phrase_commas(self):
        # 합성 전에 말 덩어리 끝에 쉼표 — Fish 가 그 자리에서 숨을 고른다(이미 쉼표·문장 끝이면 그대로)
        self.assertEqual(m.phrase_commas("이렇게 하면 촬영이나 녹음 없이도, 원고만으로 만들 수 있습니다."),
                         "이렇게 하면, 촬영이나 녹음 없이도, 원고만으로 만들 수 있습니다.")
        self.assertEqual(m.phrase_commas("브랜드에 맞는 조합을 찾기도 쉽습니다."), "브랜드에 맞는 조합을 찾기도 쉽습니다.")

    def test_rhythm_params(self):
        self.assertEqual(m.rhythm_params({}), (1.10, 0.07))
        self.assertIsNone(m.rhythm_params({"rhythm": False}))
        self.assertEqual(m.rhythm_params({"rhythm": {"slow": 1.2}}), (1.2, 0.07))

    def test_filter_shape(self):
        fc = m.rhythm_filter([0.0, 1.0, 2.0, 3.0], [False, True, True], slow=1.10)
        self.assertEqual(fc.count("atempo=0.9091"), 2)   # 구 끝 둘을 10% 늘인다
        self.assertEqual(fc.count("anoisesrc"), 1)        # 쉼 목록이 없으면 문장 끝이 아닌 구 끝 뒤에만 짧은 쉼
        self.assertIn("concat=n=4:v=0:a=1", fc)


class FishModel(unittest.TestCase):
    def test_person_override_or_default(self):
        self.assertEqual(m.fish_model({"fish_model": "s3-pro"}), "s3-pro")
        self.assertEqual(m.fish_model({}), m.FISH_MODEL)


class AstraReview(unittest.TestCase):
    """2026-12-05 Astra 리뷰 지적 재현."""

    def test_adjective_adnominal_not_final(self):  # 지적 9
        self.assertEqual(m.phrase_final(["좋은", "방법을", "작은", "차이로", "찾습니다."]), [False] * 4 + [True])

    def test_delay_in_seconds(self):  # 지적 2 — 원본 fps 와 무관하게 SyncNet 25fps 프레임을 초로
        self.assertEqual(m.delay_filter(2), "tpad=start_duration=0.080:start_mode=clone")

    def test_splice_runs_mouth_script(self):  # 지적 7 의 재현 시험은 tests/test_splice_mouth.py 로 옮겼다(입 주변 덧씌우기)
        done = subprocess.CompletedProcess([], 0, '{"windows_used": 2, "frames_blended": 9}\n', "")
        with mock.patch.object(m.subprocess, "run", return_value=done) as run_:
            info = m.splice_bilabial("r.mp4", "o.mp4", [(0.5, 0.7)], "x.mp4")
        self.assertEqual(info["frames_blended"], 9)
        self.assertIn(m.SPLICE, run_.call_args[0][0])

    def test_word_times_failure_ignores_stale_file(self):  # 지적 4
        d = tempfile.mkdtemp()
        json.dump({"segments": [{"words": [{"word": "옛", "start": 0, "end": 1}]}]}, open(os.path.join(d, "_words.json"), "w"))
        with mock.patch.object(m.subprocess, "run", return_value=subprocess.CompletedProcess([], 1, "", "boom")):
            self.assertIsNone(m.word_times("x.mp3", d))

    def test_measure_sync_timeout_falls_back(self):  # 지적 5
        d = tempfile.mkdtemp()
        os.makedirs(os.path.join(d, "pyenv", "bin"))
        os.makedirs(os.path.join(d, "repo", "checkpoints", "auxiliary"))
        open(os.path.join(d, "pyenv", "bin", "python"), "w").close()
        open(os.path.join(d, "repo", "checkpoints", "auxiliary", "syncnet_v2.model"), "w").close()
        with mock.patch.object(m.subprocess, "run", side_effect=subprocess.TimeoutExpired("x", 1)):
            self.assertEqual(m.measure_sync({"latentsync": {"dir": d}}, "v.mp4"), [])

    def test_relip_skips_when_no_bilabial_or_no_transcript(self):  # 지적 3
        for words, why in (([{"word": "안녕하세요.", "start": 0.0, "end": 0.7}], "입술소리 없음"), (None, "받아쓰기 실패")):
            with mock.patch.object(m, "word_times", return_value=words), \
                 mock.patch.object(m.subprocess, "run") as run_:
                out, info = m.relipsync({}, "v.mp4", tempfile.mkdtemp())
            self.assertEqual(out, "v.mp4")
            self.assertIn(why, info["skipped"])
            run_.assert_not_called()  # LatentSync 추론을 돌리지 않는다

    def test_relip_failure_keeps_original(self):  # 지적 6
        with mock.patch.object(m, "relipsync", side_effect=subprocess.CalledProcessError(1, "x")):
            out, info = m.try_relip({}, "v.mp4", tempfile.mkdtemp())
        self.assertEqual(out, "v.mp4")
        self.assertIn("error", info)

    def test_pause_mids_from_final_track(self):  # 지적 1 — 시트 쉼은 최종 영상 트랙의 무음 가운데
        log = ("silence_start: 0.00\nsilence_end: 0.28\nsilence_start: 1.50\nsilence_end: 2.00\n"
               "silence_start: 3.00\nsilence_end: 3.10\nsilence_start: 5.40\n")
        self.assertEqual(m.pause_mids(log, 6.0), [1.75])  # 시작·끝 무음과 0.3초 미만은 뺀다


class NaturalReview(unittest.TestCase):
    """2026-12-05 Astra·Fable 자연스러움 검토 재현."""

    @staticmethod
    def env(n, quiet=()):
        # 10ms 마다 dBFS — 기본은 말소리(-15dB), quiet 범위(프레임 번호)는 -60dB
        e = [-15.0] * n
        for a, b in quiet:
            for i in range(a, b):
                e[i] = -60.0
        return e

    def test_cut_moves_to_existing_pause_and_skips_extra_pause(self):  # Fable 5 — 모음 한가운데 자르기
        # 받아쓰기 경계 0.45초는 말소리 한가운데, 실제 쉼은 0.60~0.75초(Fish 가 이미 0.15초 쉼)
        cuts, pauses = m.refine_cuts(self.env(120, [(60, 75)]), [0.0, 0.45, 1.2], [True, True])
        self.assertAlmostEqual(cuts[1], 0.675, places=2)
        self.assertEqual(pauses, [0.0, 0.0])  # 이미 쉬었으니 더 넣지 않는다

    def test_short_dip_gets_micro_pause(self):
        cuts, pauses = m.refine_cuts(self.env(120, [(50, 53)]), [0.0, 0.45, 1.2], [True, True])
        self.assertAlmostEqual(cuts[1], 0.515, places=2)
        self.assertEqual(pauses, [m.MICRO_PAUSE, 0.0])

    def test_no_quiet_point_only_lengthens(self):
        cuts, pauses = m.refine_cuts(self.env(120), [0.0, 0.45, 1.2], [True, True])
        self.assertEqual(pauses, [0.0, 0.0])  # 소리 큰 곳에 쉼을 박지 않는다

    def test_non_final_boundary_no_pause(self):
        _, pauses = m.refine_cuts(self.env(120, [(50, 53)]), [0.0, 0.45, 1.2], [False, True])
        self.assertEqual(pauses, [0.0, 0.0])

    def test_filter_pause_is_room_tone_with_fades(self):  # Fable 6 — 디지털 0 대신 배경음, 이음매 페이드
        fc = m.rhythm_filter([0.0, 1.0, 2.0, 3.0], [False, True, True], slow=1.10, pauses=[0.0, 0.07, 0.0])
        self.assertEqual(fc.count("atempo=0.9091"), 2)
        self.assertEqual(fc.count("anoisesrc"), 1)
        self.assertNotIn("aevalsrc", fc)
        self.assertEqual(fc.count("afade=t=out"), 1)
        self.assertEqual(fc.count("afade=t=in"), 1)
        self.assertIn("concat=n=4:v=0:a=1", fc)

    def test_silence_is_room_tone(self):
        d = tempfile.mkdtemp()
        p = os.path.join(d, "s.wav")
        m.silence(p, 0.5)
        log = subprocess.run(["ffmpeg", "-hide_banner", "-i", p, "-af", "astats", "-f", "null", "-"],
                             capture_output=True, text=True).stderr
        rms = float(re.search(r"RMS level dB: (-?[\d.]+)", log).group(1))
        self.assertTrue(-70 < rms < -58, rms)  # Fish 자체 쉼(-61~-66dB) 수준
        self.assertAlmostEqual(m.duration(p), 0.5, places=2)

    def test_sentence_gaps_vary_by_meaning(self):  # Astra 2·Fable 4 — 고정 0.45초 대신
        s = ["안녕하세요.", "이 영상은 헤이젠 아바타와 피시 오디오 음성을 합쳐 만든 삼십 초 샘플입니다.",
             "왜 이렇게 만들었을까요?", "목소리와 얼굴을 각각 고를 수 있어서, 브랜드에 맞는 조합을 찾기도 쉽습니다.",
             "끝까지 봐 주셔서 감사합니다."]
        g = m.sentence_gaps(s, 0.45)
        self.assertEqual(len(g), 4)
        self.assertGreater(g[2], g[1])          # 질문 뒤는 길게(답을 기다리는 틈)
        self.assertLess(g[0], 0.45)             # 짧은 인사 뒤는 짧게
        self.assertTrue(all(0.3 <= x <= 0.8 for x in g), g)
        self.assertGreater(len(set(g)), 2)      # 모두 같지 않다
        self.assertEqual(m.sentence_gaps(s, 0.45), g)  # 같은 원고는 같은 결과(재현성)

    def test_build_track_per_boundary_gaps(self):
        d = tempfile.mkdtemp()
        parts = []
        for i in range(3):
            p = os.path.join(d, f"p{i}.wav")
            subprocess.run(["ffmpeg", "-v", "error", "-y", "-f", "lavfi", "-i", "sine=f=440:r=44100:d=0.5", "-ac", "1", p],
                           check=True)
            parts.append(p)
        out = m.build_track(parts, [0.2, 0.6], d, "t.mp3")
        self.assertAlmostEqual(m.duration(out), m.LEAD + 1.5 + 0.8 + m.TAIL, delta=0.06)
        cwd = os.getcwd()
        try:  # 상대 경로 작업 폴더도 된다
            os.chdir(os.path.dirname(d))
            rel = os.path.basename(d)
            m.build_track([os.path.join(rel, os.path.basename(p)) for p in parts], 0.3, rel, "r.mp3")
        finally:
            os.chdir(cwd)

    def test_loudness_gains_to_median(self):  # Fable 8 — 문장 간 음량 차
        self.assertEqual(m.level_gains([-12.0, -14.0, -13.0]), [-1.0, 1.0, 0.0])
        self.assertEqual(m.level_gains([-13.0, -13.4]), [0.0, 0.0])  # 0.5dB 미만은 건드리지 않는다

    def test_merge_windows(self):
        self.assertEqual(m.merge_windows([(1.0, 1.2), (1.25, 1.4), (2.0, 2.2)], 0.1), [(1.0, 1.4), (2.0, 2.2)])

    def test_open_events_only(self):  # HeyGen 이 이미 닫은 입술소리는 덮지 않는다(12-05: 25곳 중 24곳 이미 닫힘)
        ev = [(1.0, 1.2), (1.25, 1.4), (3.0, 3.2)]
        self.assertEqual(m.open_events(ev, [0.004, 0.03, None]), [(1.25, 1.4), (3.0, 3.2)])
        self.assertEqual(m.open_events(ev, None), ev)  # 잴 수 없으면 모두 보정(보수적)

    def test_relip_skips_inference_when_all_closed(self):
        words = [{"word": "마음", "start": 1.0, "end": 1.4}]
        with mock.patch.object(m, "word_times", return_value=words), \
             mock.patch.object(m, "speech_silences", return_value=[]), \
             mock.patch.object(m, "event_apertures", return_value=[0.003, 0.004]), \
             mock.patch.object(m.subprocess, "run") as run_:
            out, info = m.relipsync({}, "v.mp4", tempfile.mkdtemp())
        self.assertEqual(out, "v.mp4")
        self.assertIn("이미 닫음", info["skipped"])
        run_.assert_not_called()

    def test_windows_clipped_to_speech(self):  # Fable 2 — 쉼을 덮는 창이 쉼 닫힘을 망친다(여성판 2/5 → 0/5)
        win = [(6.28, 6.46), (7.0, 7.2), (9.9, 10.3)]
        sil = [(5.90, 6.59), (10.1, 10.6)]
        self.assertEqual(m.clip_to_speech(win, sil), [(7.0, 7.2), (9.9, 10.14)])


class GestureFile(unittest.TestCase):
    def test_shape(self):
        g = m.load_gestures()
        self.assertGreaterEqual(len(g), 4)
        for k, v in g.items():
            self.assertTrue(v["ko"] and v["motion_prompt"], k)
            self.assertLessEqual(len(v["motion_prompt"]), 1200, k)


class PeopleFile(unittest.TestCase):
    def test_registry_shape(self):
        people = json.load(open(m.PEOPLE))
        self.assertIn("default", people)
        for key, p in people.items():
            self.assertTrue(p.get("fish_voice"), key)
            self.assertTrue(p.get("heygen_avatar") or p.get("fallback_avatar"), key)
            self.assertIn(p.get("engine"), m.ENGINES, key)


if __name__ == "__main__":
    unittest.main()
