#!/usr/bin/env python3
"""원고 → 인물의 Fish 목소리 → HeyGen 아바타 영상(쇼츠). /meta-avatar 스킬의 실행기.

읽기 규칙: ../references/korean-tts-reading.md
  - 문장마다 tts-normalize.mjs 로 숫자·기호를 한글로 풀고, 문장마다 따로 합성해
    문장 사이 쉼(0.45초 기준, 문장 뜻·길이로 0.3~0.8초 · 시작 0.3·끝 0.6)으로 잇는다. 쉼은 작은 배경음.
  - 문장마다 mlx_whisper 로 다시 들어 원고와 맞지 않으면 최대 4번까지 다시 합성한다.
  - 렌더 뒤 lipsync_check.py 로 장면마다 얼굴(정면)을 검사하고 입 모양 시트를 만든다(건너뛸 수 없다).
설정: $META_AVATAR_HOME(기본 ~/.config/meta-avatar)/config.json · people.json — README 참고.

사용:
  meta_avatar.py --script 원고.txt --topic 주제-slug [--person 이름] [--engine E] [--avatar ID]
                 [--aspect 9:16] [--gap 0.45] [--no-check] [--no-gestures] [--audio-only] [--telegram "설명"]
"""
import argparse
import array
import datetime
import difflib
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import time
import urllib.error
import urllib.request
import wave
import zlib

HERE = os.path.dirname(os.path.abspath(__file__))
HOME = os.path.expanduser("~")
PEOPLE = os.path.join(HERE, "..", "people.json")          # 플러그인 기본 인물(공개 자산만)
GESTURES = os.path.join(HERE, "..", "gestures.json")
NORMALIZER = os.path.join(HERE, "tts-normalize.mjs")
LIPSYNC = os.path.join(HERE, "lipsync_check.py")
JEV_DIR = HERE
CONFIG_DIR = os.environ.get("META_AVATAR_HOME") or os.path.join(HOME, ".config", "meta-avatar")
ENGINES = {"heygen-avatar-6", "heygen-avatar-6-turbo", "avatar_v", "avatar_iv", "avatar_iii"}
FISH_MODEL = "s2.1-pro"
LEAD, TAIL, GAP = 0.3, 0.6, 0.45
SLOW, MICRO_PAUSE = 1.10, 0.07  # 말 덩어리 끝 늘이기 배율·그 뒤 짧은 쉼(12-05 사용자 「문장 안 간격이 너무 일정」)
ROOM_TONE = 0.0035  # 쉼을 채우는 분홍 잡음 진폭 — RMS 약 -63dB, Fish 자체 쉼(-61~-66dB) 수준(12-05 Fable: 디지털 0 은 배경음이 켜졌다 꺼짐)
QUIET_DB = -40.0    # 이보다 작으면 쉼(말소리 아님)
# 쉼에서 이를 보이며 웃는 문제(12-05 Astra·Fable 공통 1순위). 효과 미입증 — 16초 A/B 는 쉼 입 닫힘 35% → 51%였지만
# 31초 전체 판은 지시 없는 지난 판과 같다(닫힘 4% → 6%, 웃음 59% → 64%; 렌더마다 편차가 더 크다). 말할 때 입 벌림은
# 줄지 않아(0.050 → 0.051) 남겨 둔다. 설정 rest_prompt: false(끔)·문자열(바꿈).
REST_PROMPT = ("Keep a calm, neutral, attentive expression. During silent pauses between sentences, rest the lips gently "
               "closed with relaxed jaw — no smiling and no visible teeth. Speak with natural, clear articulation.")
PASS, TRIES = 0.85, 4
SCENE_MIN, SCENE_MAX, SCENE_TAIL_MIN, MAX_SCENES = 6.0, 12.0, 3.0, 50


def load_config():
    """사용자 설정 — 없으면 기본값. 개인 경로·채팅 ID·인물 등록부는 플러그인 밖 설정 폴더에 둔다."""
    cfg = {"output_audio_dir": os.path.join(HOME, "meta-avatar-output", "audio"),
           "output_video_dir": os.path.join(HOME, "meta-avatar-output", "video"),
           "require_mount": None, "env_file": None, "telegram": {}}
    p = os.path.join(CONFIG_DIR, "config.json")
    if os.path.isfile(p):
        cfg.update(json.load(open(p, encoding="utf-8")))
    for k in ("output_audio_dir", "output_video_dir", "env_file", "require_mount"):
        if cfg.get(k):
            cfg[k] = os.path.expanduser(cfg[k])
    return cfg


def load_people():
    """플러그인 기본(default) + 사용자 등록부(설정 폴더 people.json)를 합친다 — 사용자 쪽이 이긴다."""
    people = json.load(open(PEOPLE, encoding="utf-8"))
    p = os.path.join(CONFIG_DIR, "people.json")
    if os.path.isfile(p):
        people.update(json.load(open(p, encoding="utf-8")))
    return people


def secret(name, cfg, file_key="env_file"):
    """키는 환경변수 → 설정의 env 파일 순서로 찾는다(값을 출력하지 않는다)."""
    if os.environ.get(name):
        return os.environ[name]
    f = cfg.get(file_key) if isinstance(cfg, dict) else None
    return load_env(os.path.expanduser(f)).get(name) if f else None


# ---------- 순수 함수 ----------

def split_sentences(text):
    """한 줄에 한 문장이면 그대로, 문단이면 문장 끝 부호(. ? ! 。) 뒤 공백에서 나눈다. 소수점은 나누지 않는다."""
    out = []
    for line in text.splitlines():
        line = line.strip()
        if not line:
            continue
        out += [s.strip() for s in re.split(r"(?<=[.?!。？！])\s+", line) if s.strip()]
    return out


def group_scenes(secs, lo=SCENE_MIN, hi=SCENE_MAX):
    """문장 길이(초) 목록 → 장면별 문장 번호 묶음. lo 초 이상 모이면 끊고 hi 초를 넘기지 않는다.
    마지막 장면이 SCENE_TAIL_MIN 초 미만이면 앞 장면에 붙인다. HeyGen studio 장면 한도(50)를 넘으면 lo 를 늘린다."""
    groups, cur, tot = [], [], 0.0
    for i, d in enumerate(secs):
        if cur and tot + d > hi:
            groups.append(cur)
            cur, tot = [], 0.0
        cur.append(i)
        tot += d
        if tot >= lo:
            groups.append(cur)
            cur, tot = [], 0.0
    if cur:
        if groups and tot < SCENE_TAIL_MIN:
            groups[-1] += cur
        else:
            groups.append(cur)
    if len(groups) > MAX_SCENES:
        return group_scenes(secs, lo * 1.5, hi * 1.5)
    return groups


ZOOM = 1.12  # 펀치 인 배율 — 장면마다 번갈아 확대해 장면 경계의 자세 끊김을 의도한 컷처럼 보이게 한다


def zoom_ranges(cuts, total):
    """장면 경계 목록 → 확대할 구간(2·4·6…번째 장면)."""
    edges = [0.0] + list(cuts) + [total]
    return [(edges[i], edges[i + 1]) for i in range(1, len(edges) - 1, 2)]


def snap_cuts(expected, diffs, fps, window=0.2):
    """예상 경계(초)마다 ±window 안에서 프레임 차이가 가장 큰 프레임 시각으로 맞춘다.
    HeyGen 장면 조합은 장면마다 음성 끝을 약 25ms 자르므로 계산값과 실제 컷이 어긋난다(2026-12-05 실측)."""
    out = []
    for t in expected:
        lo, hi = max(1, int((t - window) * fps)), min(len(diffs) - 1, int((t + window) * fps))
        i = max(range(lo, hi + 1), key=lambda k: diffs[k]) if hi >= lo else int(t * fps)
        out.append(round(i / fps, 2))
    return out


BILABIAL = {6, 7, 8, 17}  # 초성 ㅁ ㅂ ㅃ ㅍ — 입술을 닫아야 하는 소리


def sheet_times(words, pauses, cap=18):
    """입 모양 시트에 넣을 시각: 단어 첫 글자 초성이 ㅁ·ㅂ·ㅃ·ㅍ 인 단어 시작(+20ms) + 문장 사이 쉼 가운데. 시간순, cap 개."""
    onsets = []
    for w in words:
        t = w.get("word", "").strip()
        if t and "가" <= t[0] <= "힣" and (ord(t[0]) - 0xAC00) // 588 in BILABIAL:
            onsets.append((round(float(w["start"]) + 0.02, 2), "b"))
    keep_p = [(round(p, 2), "p") for p in list(pauses)[: max(1, cap // 3)]]
    return sorted(onsets[: cap - len(keep_p)] + keep_p)


def load_gestures():
    return {k: v for k, v in json.load(open(GESTURES, encoding="utf-8")).items() if not k.startswith("_")}


def rest_prompt(cfg):
    v = cfg.get("rest_prompt", True)
    return None if v is False else v if isinstance(v, str) else REST_PROMPT


def studio_body(scenes, engine, aspect, title, gestures, rest=None):
    """scenes: [{asset, gesture, look}] → POST /v3/videos type studio 본문. 장면마다 음성·제스처·각도를 따로 준다.
    rest(쉼 표정 지시)는 제스처 지시 뒤에 붙이고, 제스처가 없는 장면에는 그것만 준다."""
    out = []
    for sc in scenes:
        inp = {"type": "avatar", "avatar_id": sc["look"], "audio_asset_id": sc["asset"], "engine": {"type": engine}}
        parts = ([gestures[sc["gesture"]]["motion_prompt"]] if sc.get("gesture") in gestures else []) + ([rest] if rest else [])
        if parts:
            inp["motion_prompt"] = " ".join(parts)
        out.append({"type": "avatar_video", "input": inp})
    return {"type": "studio", "title": title, "aspect_ratio": aspect, "resolution": "1080p", "scenes": out}


def resolve_person(people, name):
    if not name:
        return "default", people["default"]
    for key, p in people.items():
        if name == key or name in p.get("aliases", []):
            return key, p
    raise KeyError(f"people.json 에 없는 인물: {name} (등록: {', '.join(people)})")


def _plain(s):
    return re.sub(r"[\s\W_]", "", s.lower())


def score(expected, heard):
    return round(difflib.SequenceMatcher(None, _plain(expected), _plain(heard)).ratio(), 3)


def heard_score(tts, heard):
    """받아쓰기는 숫자로 적으므로(3개·30%) 같은 정규화기를 거친 뒤 비교한다."""
    return score(tts, normalize_texts([heard])[0]) if heard else 0.0


def normalize_texts(sentences):
    """tts-normalize.mjs 로 문장마다 정규화. 경고(사전 미등재 단위 등)는 stderr 로 알린다."""
    # 경로는 argv 가 아니라 env 로 넘긴다 — argv[1] 이 모듈 경로면 tts-normalize.mjs 가 자기 CLI 로 돌아 사용법만 찍는다
    js = ("import(process.env.TTS_NORMALIZER).then(m=>{const a=JSON.parse(require('fs').readFileSync(0,'utf8'));"
          "console.log(JSON.stringify(a.map(t=>m.normalize(t))))})")
    r = subprocess.run(["node", "-e", js], input=json.dumps(sentences), capture_output=True, text=True, check=True,
                       env={**os.environ, "TTS_NORMALIZER": NORMALIZER})
    res = json.loads(r.stdout)
    for s, x in zip(sentences, res):
        for w in x.get("warnings", []):
            print(f"[정규화 경고] {s} — {w}", file=sys.stderr)
    return [x["text"] for x in res]


# ---------- 외부 호출 ----------

def load_env(path):
    env = {}
    if os.path.isfile(path):
        for line in open(path, encoding="utf-8"):
            m = re.match(r"^\s*([A-Z0-9_]+)\s*=\s*(.*)$", line)
            if m:
                env[m.group(1)] = m.group(2).strip().strip("'\"")
    return env


def run(cmd, **kw):
    return subprocess.run(cmd, check=True, capture_output=True, text=True, **kw)


def duration(path):
    return float(run(["ffprobe", "-v", "error", "-show_entries", "format=duration", "-of", "csv=p=0", path]).stdout)


def fish_model(person):
    """인물별 Fish 모델(클론마다 닮음이 다르다 — 문정권 s3-pro 0.862·s2.1-pro 0.781), 없으면 기본."""
    return person.get("fish_model") or FISH_MODEL


def fish_tts(key, voice, text, out, model=FISH_MODEL):
    body = json.dumps({"text": text, "reference_id": voice, "format": "mp3", "prosody": {"speed": 1.0}}).encode()
    req = urllib.request.Request("https://api.fish.audio/v1/tts", data=body, headers={
        "Authorization": "Bearer " + key, "Content-Type": "application/json", "model": model})
    data = urllib.request.urlopen(req, timeout=180).read()
    if len(data) < 2000:
        raise RuntimeError(f"Fish 응답이 너무 작다({len(data)}B): {text}")
    open(out, "wb").write(data)


def whisper(path, work):
    name = os.path.splitext(os.path.basename(path))[0] + "_stt"
    subprocess.run(["mlx_whisper", path, "--model", "mlx-community/whisper-large-v3-turbo", "--language", "ko",
                    "--output-format", "txt", "--output-dir", work, "--output-name", name], capture_output=True)
    p = os.path.join(work, name + ".txt")
    return open(p, encoding="utf-8").read().strip() if os.path.isfile(p) else ""


def trim_to_wav(src, dst):
    af = ("silenceremove=start_periods=1:start_threshold=-45dB,areverse,"
          "silenceremove=start_periods=1:start_threshold=-45dB,areverse")
    run(["ffmpeg", "-v", "error", "-y", "-i", src, "-af", af, "-ar", "44100", "-ac", "1", dst])


def silence(path, sec):
    """쉼 파일 — 디지털 0 이 아니라 아주 작은 배경음(ROOM_TONE)으로 채운다."""
    run(["ffmpeg", "-v", "error", "-y", "-f", "lavfi", "-i", f"anoisesrc=d={sec}:c=pink:r=44100:a={ROOM_TONE}:seed=7",
         "-ac", "1", "-t", str(sec), path])


def wav_envelope(path, hop=0.01):
    """16비트 wav → hop 초마다 RMS(dBFS) 목록."""
    with wave.open(path) as w:
        sr, ch, raw = w.getframerate(), w.getnchannels(), w.readframes(w.getnframes())
    x = array.array("h", raw)[::ch]
    n = max(1, int(sr * hop))
    out = []
    for i in range(0, len(x) - n + 1, n):
        seg = x[i:i + n]
        ms = sum(v * v for v in seg) / n
        out.append(10 * __import__("math").log10(ms / 32768.0 ** 2) if ms > 0 else -120.0)
    return out


def speech_level(path):
    """말소리 구간(QUIET_DB 초과 프레임)의 평균 세기(dB)."""
    import math
    e = [v for v in wav_envelope(path) if v > QUIET_DB]
    if not e:
        return None
    return 10 * math.log10(sum(10 ** (v / 10) for v in e) / len(e))


def level_gains(levels, tol=0.5):
    """문장별 세기 → 중앙값에 맞출 이득(dB). tol 미만 차이는 0(12-05 Fable: 문장 간 2.5~4dB 차)."""
    ok = sorted(v for v in levels if v is not None)
    if not ok:
        return [0.0] * len(levels)
    mid = ok[len(ok) // 2] if len(ok) % 2 else (ok[len(ok) // 2 - 1] + ok[len(ok) // 2]) / 2
    return [0.0 if v is None or abs(mid - v) < tol else round(mid - v, 1) for v in levels]


def sentence_gaps(sentences, base=GAP):
    """문장 사이 쉼(초) — 고정값 대신 앞 문장 뜻·길이에 따라(12-05 Astra·Fable: 쉼 5개가 모두 0.450초).
    질문 뒤 길게(답을 기다리는 틈) · 짧은 인사·맞장구 뒤 짧게 · 길이에 비례해 긴 문장 뒤 길게, 원고로 정해지는 ±0.05초 흔들림
    (±0.03 은 긴 문장 셋이 0.52초로 몰렸다 — 12-05 전체 판)."""
    out = []
    for prev in sentences[:-1]:
        syl = sum(1 for c in prev if "가" <= c <= "힣")
        if prev.rstrip().endswith(("?", "？")):
            g = base + 0.2
        elif syl <= 6:
            g = base - 0.12
        else:  # 긴 문장일수록 숨을 더 쉰다 — 20음절 기준 음절당 0.004초(-0.05~+0.12)
            g = base + min(0.12, max(-0.05, 0.004 * (syl - 20)))
        g += (zlib.crc32(prev.encode("utf-8")) % 11 - 5) * 0.01
        out.append(round(min(0.8, max(0.3, g)), 2))
    return out


def heygen(key, method, path, body=None):
    req = urllib.request.Request("https://api.heygen.com" + path, method=method,
                                 data=json.dumps(body).encode() if body is not None else None,
                                 headers={"X-Api-Key": key, "Content-Type": "application/json"})
    try:
        return json.load(urllib.request.urlopen(req, timeout=120))
    except urllib.error.HTTPError as e:
        raise RuntimeError(f"HeyGen {method} {path} {e.code}: {e.read().decode()[:400]}")


def heygen_upload(key, path):
    with tempfile.NamedTemporaryFile("w", delete=False) as h:  # 키를 명령줄에 남기지 않는다
        h.write("X-Api-Key: " + key + "\n")
    try:
        r = run(["curl", "-s", "-X", "POST", "-H", "@" + h.name, "-F", f"file=@{path};type=audio/mpeg",
                 "https://api.heygen.com/v3/assets"])
    finally:
        os.unlink(h.name)
    d = json.loads(r.stdout)
    if not d.get("data"):
        raise RuntimeError(f"HeyGen 업로드 실패: {r.stdout[:300]}")
    return d["data"]["asset_id"]


def telegram_creds(cfg):
    tg = cfg.get("telegram") or {}
    tok = secret("TELEGRAM_BOT_TOKEN", tg)
    chat = os.environ.get("TELEGRAM_CHAT_ID") or tg.get("chat_id")
    if not tok or not chat:
        raise RuntimeError("텔레그램 설정 없음 — TELEGRAM_BOT_TOKEN·TELEGRAM_CHAT_ID 또는 config.json telegram.env_file·chat_id")
    return tok, str(chat)


def telegram_send(tok, chat, method, field, path, mime, caption, extra=()):
    """토큰이 든 URL 은 curl 설정 파일(-K)로 넘긴다 — 명령줄(ps·오류 메시지)에 남기지 않는다."""
    with tempfile.NamedTemporaryFile("w", delete=False) as cfgf:
        cfgf.write(f'url = "https://api.telegram.org/bot{tok}/{method}"\n')
    try:
        r = subprocess.run(["curl", "-s", "--max-time", "300", "-K", cfgf.name, "-F", f"chat_id={chat}",
                            "-F", f"{field}=@{path};type={mime}", *extra, "--form-string", f"caption={caption}"],
                           capture_output=True, text=True)
    finally:
        os.unlink(cfgf.name)
    if r.returncode:
        raise RuntimeError(f"텔레그램 {method} curl 실패(코드 {r.returncode})")
    d = json.loads(r.stdout)
    if not d.get("ok"):
        raise RuntimeError(f"텔레그램 {method} 실패: {d.get('description')}")
    return d["result"]["message_id"]


def telegram_video(cfg, path, caption, w, h):
    tok, chat = telegram_creds(cfg)
    small = path.replace(".mp4", ".tg.mp4")
    run(["ffmpeg", "-v", "error", "-y", "-i", path, "-c:v", "libx264", "-crf", "25", "-preset", "medium",
         "-pix_fmt", "yuv420p", "-movflags", "+faststart", "-c:a", "aac", "-b:a", "128k", small])
    try:
        return telegram_send(tok, chat, "sendVideo", "video", small, "video/mp4", caption,
                             ("-F", f"width={w}", "-F", f"height={h}", "-F", "supports_streaming=true"))
    finally:
        os.unlink(small)


def telegram_photo(cfg, path, caption):
    tok, chat = telegram_creds(cfg)
    return telegram_send(tok, chat, "sendPhoto", "photo", path, "image/jpeg", caption)


# ---------- 단계 ----------

def make_audio(sentences, voice, key, adir, gap, check, rhythm=(SLOW, MICRO_PAUSE), model=FISH_MODEL):
    tts = normalize_texts(sentences)
    json.dump([{"script": s, "tts": t} for s, t in zip(sentences, tts)],
              open(os.path.join(adir, "sentences.json"), "w"), ensure_ascii=False, indent=1)
    parts, report = [], []
    for i, t in enumerate(tts):
        mp3, best, heard = os.path.join(adir, f"s{i:02d}.mp3"), -1.0, ""
        for k in range(TRIES if check else 1):
            tmp = os.path.join(adir, f"s{i:02d}_try{k}.mp3")
            fish_tts(key, voice, phrase_commas(t) if rhythm else t, tmp, model)
            if not check:
                os.replace(tmp, mp3)
                break
            h = whisper(tmp, adir)
            sc = heard_score(t, h)
            if sc > best:
                best, heard = sc, h
                os.replace(tmp, mp3)
            else:
                os.unlink(tmp)
            if best >= PASS:
                break
        wav = os.path.join(adir, f"s{i:02d}.wav")
        trim_to_wav(mp3, wav)
        if rhythm:
            phrase_rhythm(wav, adir, *rhythm)
        parts.append(wav)
        report.append({"i": i, "tts": t, "heard": heard, "score": best, "sec": round(duration(wav), 2)})
        print(f"  {i:02d} {best if check else '-'} {t}")
    for wav, g, r in zip(parts, level_gains([speech_level(w) for w in parts]), report):
        if g:  # 문장마다 따로 합성해 세기가 2~4dB 뛴다 — 중앙값에 맞춘다
            tmp = wav.replace(".wav", "_lv.wav")
            run(["ffmpeg", "-v", "error", "-y", "-i", wav, "-af", f"volume={g}dB", tmp])
            os.replace(tmp, wav)
            r["gain_db"] = g
    return parts, report


# 화면·광고·정도·장면처럼 같은 글자로 끝나는 명사가 많아 면·고·서·도·며 는 활용형만 센다
PHRASE_ENDS = ("은", "는", "지만", "는데", "하면", "으면", "다면", "되면", "보면", "라면",
               "었고", "았고", "였고", "했고", "되고", "있고", "없고", "에서",
               "이도", "에도", "서도", "로도", "하며", "으며", "이며")
ADNOMINAL = ("있는", "없는", "하는", "되는", "않는", "맞는", "보는", "쓰는", "주는", "받는", "가는", "오는", "드는", "나는",
             # 형용사 관형형 「-은」(12-05 Astra 지적: 「좋은, 방법을」으로 끊었다)
             "좋은", "작은", "많은", "적은", "같은", "높은", "낮은", "넓은", "좁은", "짧은", "얇은", "깊은", "밝은", "젊은",
             "늦은", "맑은", "옅은", "굵은", "괜찮은", "싫은", "나은", "검은", "붉은", "알맞은")  # 꾸미는 말 — 뒤 명사와 붙여 읽는다


def _connective_seo(core):
    """「-아서/-어서」 와 줄인 꼴(해서·셔서·와서·워서): 서 앞 음절 모음이 ㅏ·ㅐ·ㅓ·ㅕ·ㅘ·ㅝ (독서·문서는 아님)."""
    if len(core) < 2 or not core.endswith("서") or not "가" <= core[-2] <= "힣":
        return False
    return (ord(core[-2]) - 0xAC00) % 588 // 28 in {0, 1, 4, 6, 9, 14}


def phrase_final(words):
    """단어마다 말 덩어리 끝인지. 문장 끝 단어·쉼표 단어는 늘 끝, 네 단어 이상 문장에서는 주제(은·는)·연결 어미
    (고·서·면·며·지만·는데)·도 로 끝나는 단어도 끝. 꾸미는 「있는·하는」류는 제외."""
    out = []
    for i, w in enumerate(words):
        t = w.strip()
        core = t.rstrip(",.?!")
        rule = len(words) >= 4 and (core.endswith(PHRASE_ENDS) or _connective_seo(core)) and not core.endswith(ADNOMINAL)
        out.append(i == len(words) - 1 or t.endswith(",") or rule)
    return out


def rhythm_params(cfg):
    """config.json rhythm: false(끔) · true/없음(기본 1.10배·0.07초) · {"slow": 1.15, "pause": 0.1}."""
    r = cfg.get("rhythm", True)
    if r is False:
        return None
    r = r if isinstance(r, dict) else {}
    return float(r.get("slow", SLOW)), float(r.get("pause", MICRO_PAUSE))


def phrase_commas(text):
    """말 덩어리 끝 단어 뒤에 쉼표를 넣은 합성용 글(마지막 단어·이미 문장부호로 끝나는 단어는 그대로)."""
    words = text.split()
    fin = phrase_final(words)
    return " ".join(w + "," if f and i < len(words) - 1 and w[-1:] not in ",.?!" else w
                    for i, (w, f) in enumerate(zip(words, fin)))


def refine_cuts(env, bounds, finals, hop=0.01, search=0.3, quiet=QUIET_DB, min_gap=0.08, pause=MICRO_PAUSE):
    """받아쓰기 단어 경계는 실제 쉼보다 0.08~0.45초 이르다(12-05 Fable: 쉼 16곳 중 14곳이 모음 한가운데).
    경계마다 ±search 초 안의 가장 조용한 곳으로 자르고, 구 끝 뒤 쉼은
      - 그곳이 이미 min_gap 초 이상 조용하면(Fish 가 쉼표에서 쉼) 넣지 않고
      - 조용한 곳(quiet dB 미만)이 없으면 넣지 않는다(늘이기만).
    (자를 시각 목록, 단어마다 뒤에 넣을 쉼 초) 반환."""
    n = len(finals)
    cuts, pauses = list(bounds), [0.0] * n
    for k in range(1, n):
        lo, hi = max(cuts[k - 1] + 0.05, bounds[k] - search), min(bounds[k + 1] - 0.05, bounds[k] + search)
        i0, i1 = max(0, int(round(lo / hop))), min(len(env), int(round(hi / hop)) + 1)
        if i1 <= i0:
            continue
        idx = min(range(i0, i1), key=lambda i: env[i])
        if env[idx] >= quiet:
            cuts[k] = round((idx + 0.5) * hop, 3)
            continue
        a, b = idx, idx + 1
        while a > i0 and env[a - 1] < quiet:
            a -= 1
        while b < i1 and env[b] < quiet:
            b += 1
        cuts[k] = round((a + b) / 2 * hop, 3)
        if finals[k - 1] and (b - a) * hop < min_gap:
            pauses[k - 1] = pause
    return cuts, pauses


def rhythm_filter(bounds, finals, slow=SLOW, pauses=None, fade=0.008):
    """단어 경계 bounds(len = 단어 수 + 1)로 자르고, 구 끝 단어는 slow 배로 늘이고(음높이 유지),
    pauses[k] 초의 배경음 쉼을 k 번째 단어 뒤에 넣어 잇는 ffmpeg filter_complex. 쉼 양옆 이음매는 fade 초 페이드.
    pauses 가 없으면 문장 끝이 아닌 구 끝 뒤에 MICRO_PAUSE."""
    n, chains, labels = len(finals), [], []
    if pauses is None:
        pauses = [MICRO_PAUSE if f and k < n - 1 else 0.0 for k, f in enumerate(finals)]
    heads = "".join(f"[i{k}]" for k in range(n))
    for k, fin in enumerate(finals):
        tempo = f",atempo={1 / slow:.4f}" if fin else ""
        seg = (bounds[k + 1] - bounds[k]) * (slow if fin else 1.0)
        fx = ""
        if k > 0 and pauses[k - 1] > 0:
            fx += f",afade=t=in:st=0:d={fade}"
        if pauses[k] > 0 and k < n - 1:
            fx += f",afade=t=out:st={max(0.0, seg - fade):.3f}:d={fade}"
        chains.append(f"[i{k}]atrim=start={bounds[k]:.3f}:end={bounds[k + 1]:.3f},asetpts=PTS-STARTPTS{tempo}{fx}[s{k}]")
        labels.append(f"[s{k}]")
        if pauses[k] > 0 and k < n - 1:
            chains.append(f"anoisesrc=d={pauses[k]}:c=pink:r=44100:a={ROOM_TONE}:seed={k},"
                          f"aformat=sample_rates=44100:channel_layouts=mono[z{k}]")
            labels.append(f"[z{k}]")
    return (f"[0:a]aformat=sample_rates=44100:channel_layouts=mono,asplit={n}{heads};" + ";".join(chains) + ";"
            + "".join(labels) + f"concat=n={len(labels)}:v=0:a=1[o]")


def phrase_rhythm(wav, work, slow=SLOW, pause=MICRO_PAUSE):
    """문장 wav 의 말 덩어리 끝을 늘인다 — Fish 는 단어 길이가 고르다(12-05 nPVI 25, 실제 앵커 44, 늘인 뒤 35).
    단어 경계는 받아쓰기 시각을 가장 조용한 곳으로 옮겨 쓴다(refine_cuts). 받아쓰기가 비면 그대로 둔다."""
    words = word_times(wav, work)
    if not words:
        return wav
    total = duration(wav)
    bounds = [0.0] + [(float(a["end"]) + float(b["start"])) / 2 for a, b in zip(words, words[1:])] + [total]
    finals = phrase_final([w["word"] for w in words])
    cuts, pauses = refine_cuts(wav_envelope(wav), bounds, finals, pause=pause)
    tmp = wav.replace(".wav", "_rhythm.wav")
    run(["ffmpeg", "-v", "error", "-y", "-i", wav, "-filter_complex",
         rhythm_filter(cuts, finals, slow, pauses), "-map", "[o]", tmp])
    os.replace(tmp, wav)
    return wav


def build_track(parts, gaps, adir, name, lead=True, end="tail"):
    """문장 wav 들을 [시작 쉼] 문장 (쉼) 문장 … [끝: tail 0.6초 | gap 쉼 | none] 으로 잇는다.
    gaps: 한 값(모든 경계 같음) 또는 경계마다 목록 — end="gap" 이면 마지막 값이 끝 쉼(len(parts)개)."""
    if not isinstance(gaps, (list, tuple)):
        gaps = [gaps] * len(parts)
    tmp = []

    def pad(sec):
        p = os.path.join(adir, f"_sil{len(tmp)}.wav")
        silence(p, sec)
        tmp.append(p)
        return p
    seq = [pad(LEAD)] if lead else []
    for i, p in enumerate(parts):
        seq.append(p)
        if i < len(parts) - 1:
            seq.append(pad(gaps[i]))
    if end == "tail":
        seq.append(pad(TAIL))
    elif end == "gap":
        seq.append(pad(gaps[len(parts) - 1]))
    lst = os.path.join(adir, "_list.txt")
    open(lst, "w").write("".join(f"file '{os.path.abspath(p)}'\n" for p in seq))  # 목록 기준 상대 경로 꼬임 방지
    out = os.path.join(adir, name)
    run(["ffmpeg", "-v", "error", "-y", "-f", "concat", "-safe", "0", "-i", lst, "-c:a", "libmp3lame", "-b:a", "192k", out])
    for p in tmp + [lst]:
        os.unlink(p)
    return out


def pick_gestures(texts, script, gestures):
    """장면 글마다 제스처를 Jev 가 고른다(닫힌 목록 choice). 실패하면 전부 explain — 영상은 계속 만든다."""
    try:
        sys.path.insert(0, JEV_DIR)
        import jev
        crit = {k: v["ko"] for k, v in gestures.items()}
        qs = {f"scene_{i}": {"type": "choice", "criteria": crit,
                             "instructions": f"쇼츠 원고의 장면 {i + 1}(아래 「장면들」의 {i + 1}번째)을 말할 때 화자의 몸짓으로 가장 알맞은 것은?"}
              for i in range(len(texts))}
        ans = jev.ask({"전체 원고": script, "장면들": [f"{i + 1}. {t}" for i, t in enumerate(texts)]}, qs)
        picks = [jev.choice_of(ans, f"scene_{i}") for i in range(len(texts))]
        return [(g if g in gestures else "explain", round(c, 2)) for g, c in picks]
    except Exception as e:  # noqa: BLE001 — 키 없음·네트워크·스키마
        print(f"[제스처] Jev 판정 실패 — 모든 장면 explain: {e}", file=sys.stderr)
        return [("explain", 0.0)] * len(texts)


def wait_video(key, vid, vdir, name):
    print(f"HeyGen video_id {vid} — 렌더 대기")
    for _ in range(180):
        d = heygen(key, "GET", f"/v3/videos/{vid}")["data"]
        if d["status"] in ("completed", "failed"):
            break
        time.sleep(10)
    if d["status"] != "completed":
        raise RuntimeError(f"HeyGen 렌더 실패: {d.get('failure_message') or d}")
    out = os.path.join(vdir, name)
    urllib.request.urlretrieve(d["video_url"], out)  # 원본 URL 은 기한이 있어 바로 받는다
    return out, d.get("duration")


def frame_diffs(path, fps=25):
    raw = run_bytes(["ffmpeg", "-v", "error", "-i", path, "-vf", f"fps={fps},scale=32:56,format=gray", "-f", "rawvideo", "-"])
    n = len(raw) // (32 * 56)
    fr = [raw[i * 1792:(i + 1) * 1792] for i in range(n)]
    return [0.0] + [sum(abs(a - b) for a, b in zip(fr[i], fr[i - 1])) / (1792 * 255) for i in range(1, n)]


def run_bytes(cmd):
    return subprocess.run(cmd, check=True, capture_output=True).stdout


def punch_in(src, ranges, dst):
    """짝수 번째 장면을 ZOOM 배 확대(얼굴 쪽, 위 25% 기준)해 겹친다. 소리는 그대로 복사."""
    if not ranges:
        os.replace(src, dst)
        return
    en = "+".join(f"between(t,{a:.3f},{b:.3f})" for a, b in ranges)
    fc = (f"[0:v]split[a][b];[b]scale=iw*{ZOOM}:ih*{ZOOM},crop=iw/{ZOOM}:ih/{ZOOM}:(iw-iw/{ZOOM})/2:(ih-ih/{ZOOM})*0.25[z];"
          f"[a][z]overlay=0:0:enable='{en}'[v]")
    run(["ffmpeg", "-v", "error", "-y", "-i", src, "-filter_complex", fc, "-map", "[v]", "-map", "0:a",
         "-c:v", "libx264", "-crf", "18", "-preset", "medium", "-pix_fmt", "yuv420p", "-c:a", "copy", dst])


OUTFITS = os.path.join(HERE, "..", "outfits.json")
OUTFIT_CACHE = os.path.join(CONFIG_DIR, "outfit-looks.json")


def load_outfits():
    return json.load(open(OUTFITS, encoding="utf-8"))["professions"]


def cache_get(path, base, outfit):
    if not os.path.isfile(path):
        return None
    return json.load(open(path, encoding="utf-8")).get(base, {}).get(outfit)


def cache_put(path, base, outfit, look):
    d = json.load(open(path, encoding="utf-8")) if os.path.isfile(path) else {}
    d.setdefault(base, {})[outfit] = look
    os.makedirs(os.path.dirname(path), exist_ok=True)
    json.dump(d, open(path, "w", encoding="utf-8"), ensure_ascii=False, indent=1)


def pick_outfit(script, outfits):
    """원고 → 직업(Jev choice) → 그 직업의 복장(Jev choice). 실패하면 None — 복장을 바꾸지 않고 기준 아바타로 만든다."""
    try:
        sys.path.insert(0, JEV_DIR)
        import jev
        q1 = {"job": {"type": "choice", "criteria": {k: v["ko"] for k, v in outfits.items()},
                      "instructions": "이 쇼츠 원고를 말하는 화자의 직업으로 가장 알맞은 것은?"}}
        prof, c1 = jev.choice_of(jev.ask({"원고": script}, q1), "job")
        if prof not in outfits:
            return None
        opts = outfits[prof]["outfits"]
        q2 = {"outfit": {"type": "choice", "criteria": {k: v["ko"] for k, v in opts.items()},
                         "instructions": "이 원고의 내용·말투에 맞춰, 최근 한국 출근룩 흐름을 따르되 지나치게 전형적이지 않은 복장으로 가장 알맞은 것은?"}}
        oid, c2 = jev.choice_of(jev.ask({"원고": script, "직업": outfits[prof]["ko"]}, q2), "outfit")
        if oid not in opts:
            return None
        return {"profession": prof, "outfit": oid, "job_conf": round(c1, 2), "outfit_conf": round(c2, 2),
                "prompt": opts[oid]["prompt"], "ko": opts[oid]["ko"]}
    except Exception as e:  # noqa: BLE001
        print(f"[복장] Jev 판정 실패 — 기준 아바타 그대로: {e}", file=sys.stderr)
        return None


def ensure_outfit_look(key, base, choice, aspect, work):
    """기준 아바타(내 계정 소유)에 복장을 입힌 look 을 만든다 — 같은 기준·복장은 캐시를 다시 쓴다.
    만든 뒤 미리보기에서 얼굴(정면)이 잡히지 않으면 쓰지 않는다(입을 못 맞춘다)."""
    hit = cache_get(OUTFIT_CACHE, base, choice["outfit"])
    if hit:
        return hit
    body = {"type": "prompt", "name": f"meta-avatar {choice['outfit']}", "avatar_id": base,
            "prompt": choice["prompt"], "aspect_ratio": aspect}
    look = heygen(key, "POST", "/v3/avatars", body)["data"]["avatar_item"]["id"]
    print(f"  복장 아바타 생성 {look} — 대기")
    for _ in range(90):
        d = heygen(key, "GET", f"/v3/avatars/looks/{look}")["data"]
        if d.get("status") != "processing":
            break
        time.sleep(10)
    if d.get("status") != "completed" or not d.get("preview_image_url"):
        raise RuntimeError(f"복장 아바타 생성 실패: {d.get('status')}")
    prev = os.path.join(work, f"outfit-{choice['outfit']}.webp")
    urllib.request.urlretrieve(d["preview_image_url"], prev)
    face = lipsync("face", prev)
    if face is None or not json.loads(face.strip().splitlines()[-1]).get("face"):
        raise RuntimeError(f"복장 아바타 미리보기에서 정면 얼굴을 찾지 못했다({prev}) — 다른 복장으로 다시")
    cache_put(OUTFIT_CACHE, base, choice["outfit"], look)
    return look


def make_scenes_video(key, scene_audio, gesture_names, looks, engine, aspect, title, vdir, gestures, tag="", rest=None):
    """장면마다 음성·제스처·아바타를 따로 준 studio 렌더 → 실제 컷 지점에 맞춘 펀치 인. (영상, 길이, 장면 구간) 반환."""
    scenes = [{"asset": heygen_upload(key, a), "gesture": g, "look": lk}
              for a, g, lk in zip(scene_audio, gesture_names, looks)]
    vid = heygen(key, "POST", "/v3/videos", studio_body(scenes, engine, aspect, title, gestures, rest))["data"]["video_id"]
    raw, dur = wait_video(key, vid, vdir, f"{engine}-{aspect.replace(':', 'x')}-gestures{tag}-raw.mp4")
    dur = float(dur or duration(raw))
    secs = [duration(a) for a in scene_audio]
    expected = [sum(secs[:j + 1]) for j in range(len(secs) - 1)]
    cuts = snap_cuts(expected, frame_diffs(raw), 25)
    out = raw.replace("-raw.mp4", ".mp4")
    punch_in(raw, zoom_ranges(cuts, dur), out)
    print(f"  장면 경계(실측) {cuts} — 짝수 장면 {ZOOM}배 펀치 인")
    edges = [0.0] + cuts + [dur]
    return vid, out, dur, [(edges[i], edges[i + 1]) for i in range(len(edges) - 1)]


def make_video(key, audio, avatar, engine, aspect, title, vdir, motion_prompt=None):
    asset = heygen_upload(key, audio)
    body = {"type": "avatar", "avatar_id": avatar, "engine": {"type": engine}, "audio_asset_id": asset, "title": title,
            "aspect_ratio": aspect, "resolution": "1080p", "fit": "cover"}
    if motion_prompt:
        body["motion_prompt"] = motion_prompt
    vid = heygen(key, "POST", "/v3/videos", body)["data"]["video_id"]
    out, dur = wait_video(key, vid, vdir, f"{engine}-{aspect.replace(':', 'x')}.mp4")
    return vid, out, float(dur or duration(out))


LIPSYNC_CMD = ["uv", "run", "-q", "--python", "3.12", "--with", "mediapipe", "--with", "numpy",
               "--with", "opencv-python-headless", "python", "-I"]


def lipsync(mode, *args):
    """립싱크 검사기 실행. 돌릴 수 없으면 None — 호출부가 「립싱크 검사 미실행」으로 멈춘다(건너뛰지 않는다)."""
    try:
        r = subprocess.run(LIPSYNC_CMD + [LIPSYNC, mode, *map(str, args)], capture_output=True, text=True, timeout=1800)
    except (OSError, subprocess.TimeoutExpired) as e:
        print(f"[립싱크] 실행 실패: {e}", file=sys.stderr)
        return None
    if r.returncode:
        print(f"[립싱크] 실행 실패(코드 {r.returncode}): {r.stderr.strip()[-400:]}", file=sys.stderr)
        return None
    return r.stdout


def silence_ranges(log, total, pad=0.04, min_len=0.15):
    """ffmpeg silencedetect 출력 → 무음 구간 [(시작, 끝)]. 양끝을 pad 만큼 안쪽으로 줄이고 짧은 것은 버린다."""
    out, start = [], None
    for line in log.splitlines():
        m_ = re.search(r"silence_start: ([\d.]+)", line)
        if m_:
            start = float(m_.group(1))
        m_ = re.search(r"silence_end: ([\d.]+)", line)
        if m_ and start is not None:
            a, b = round(start + pad, 2), round(float(m_.group(1)) - pad, 2)
            if b - a >= min_len:
                out.append((a, b))
            start = None
    if start is not None and total - (start + pad) >= min_len:
        out.append((round(start + pad, 2), round(total, 2)))
    return out


BILABIAL_CODA = {16, 17, 18, 10, 11}  # 받침 ㅁ ㅂ ㅄ ㄻ ㄼ — 음절 끝에서 입술을 닫는다


def bilabial_windows(words, pre=0.08, post=0.10, merge=0.1):
    """입술을 닫아야 하는 순간(초성 ㅁ·ㅂ·ㅃ·ㅍ 음절 시작, 받침 ㅁ·ㅂ 음절 끝) 둘레 창 [(시작, 끝)].
    음절 시각은 단어 시각을 글자 수로 나눠 어림한다. 간격이 merge 초 미만인 창은 잇는다(깜빡임 방지)."""
    win = []
    for w in words:
        syl = [c for c in w.get("word", "") if "가" <= c <= "힣"]
        if not syl:
            continue
        d = (float(w["end"]) - float(w["start"])) / len(syl)
        for i, c in enumerate(syl):
            code, s0 = ord(c) - 0xAC00, float(w["start"]) + i * d
            if code // 588 in BILABIAL:
                win.append((s0 - pre, s0 + post))
            if code % 28 in BILABIAL_CODA:
                win.append((s0 + d - post, s0 + d + pre))
    return merge_windows([(max(a, 0.0), b) for a, b in win], merge)


def merge_windows(win, merge=0.1):
    """간격이 merge 초 미만인 창은 잇는다(깜빡임 방지). merge=0 이면 겹치는 것만."""
    out = []
    for a, b in sorted(win):
        if out and a - out[-1][1] < merge:
            out[-1] = (out[-1][0], max(b, out[-1][1]))
        else:
            out.append((a, b))
    return [(round(a, 2), round(b, 2)) for a, b in out]


def open_events(events, apertures, closed=0.012):
    """원본이 이미 입을 닫은(최소 벌림 < closed) 입술소리는 뺀다 — 12-05 실측 남성 25곳 중 24곳, 여성 26곳 중 24곳을
    HeyGen 이 이미 닫았다(시트 한 프레임과 1프레임 어긋날 뿐). 덮을수록 이음매만 는다. 잴 수 없으면(None) 모두 남긴다."""
    if apertures is None:
        return list(events)
    return [e for e, ap in zip(events, apertures) if ap is None or ap >= closed]


def speech_silences(video):
    log = subprocess.run(["ffmpeg", "-hide_banner", "-i", video, "-af", "silencedetect=n=-40dB:d=0.15", "-f", "null", "-"],
                         capture_output=True, text=True).stderr
    return silence_ranges(log, duration(video), pad=0, min_len=0.15)


def event_apertures(video, events):
    """입술소리마다 원본의 최소 입 벌림(splice_mouth.py apertures). 돌릴 수 없으면 None."""
    try:
        r = subprocess.run(LIPSYNC_CMD + [SPLICE, "apertures", video, json.dumps(events)], capture_output=True, text=True,
                           timeout=900)
        return json.loads(r.stdout.strip().splitlines()[-1]) if r.returncode == 0 else None
    except (OSError, subprocess.TimeoutExpired, ValueError, IndexError):
        return None


def clip_to_speech(win, silences, margin=0.04):
    """창을 말하는 구간으로 자른다 — 받아쓰기 단어 시작이 쉼 안쪽으로 당겨져 창이 쉼을 덮으면, 쉼 동안
    보정본(LatentSync 는 무음에서 입을 연다)이 쓰여 쉼 닫힘이 나빠진다(12-05 Fable: 여성판 2/5 → 0/5).
    창 끝이 쉼 안에 있으면 쉼 시작+margin, 창 시작이 쉼 안에 있으면 쉼 끝-margin 으로. 한 프레임보다 짧아지면 버린다."""
    out = []
    for a, b in win:
        for s, e in silences:
            if s <= a <= e:
                a = max(a, e - margin)
            if s <= b <= e:
                b = min(b, s + margin)
        if b - a >= 0.04:
            out.append((round(a, 2), round(b, 2)))
    return out


SPLICE = os.path.join(HERE, "splice_mouth.py")


def splice_bilabial(relip, original, win, out):
    """원본(HeyGen) 화면 위에, 입술을 닫아야 하는 짧은 창 win 에서만 보정본의 입 주변을 덧씌운다. 소리는 원본 트랙.
    LatentSync 는 ㅁ·ㅂ·ㅍ 입술 닫힘은 잘 맞추지만 말하는 내내 입을 덜 벌리고 무음에서 입을 연다(12-05 실측:
    모음 평균 벌림 원본 0.045 → 보정 0.029, 실제 앵커 0.056) — 그래서 창만 쓴다.
    화면 전체를 갈아 끼우면 창마다 밝기가 떨어져 깜빡인다(12-05 Fable) — splice_mouth.py 가 입 주변 마스크·색 맞추기·
    원본이 이미 닫은 창 건너뛰기를 한다. 결과 기록(dict) 반환."""
    r = subprocess.run(LIPSYNC_CMD + [SPLICE, original, relip, out, json.dumps(win)], capture_output=True, text=True,
                       check=True)
    return json.loads(r.stdout.strip().splitlines()[-1])


def relipsync(cfg, video, work):
    """LatentSync(로컬)로 ㅁ·ㅂ·ㅍ 입 모양만 다시 맞춘다 — HeyGen 은 한국어 ㅁ·ㅂ·ㅍ 입술 닫힘이 약하다(12-05 실측 4/11 → 9/11).
    창은 추론 전에 영상 자신의 트랙으로 잰다 — 받아쓰기 실패·입술소리 없음이면 추론하지 않고 원본을 둔다.
    LatentSync 는 16kHz 모노를 붙이므로 결과에서 화면만 쓴다. 설정: config.json latentsync {dir, steps, guidance}.
    (영상, 기록) 반환."""
    words = word_times(video, work)
    if words is None:
        return video, {"skipped": "받아쓰기 실패 — 창을 잴 수 없어 보정 없이 원본"}
    events = bilabial_windows(words, merge=0.0)  # 입술소리 하나하나(겹치는 것만 합침)
    if not events:
        return video, {"skipped": "입술소리 없음 — 보정할 창이 없어 원본"}
    events = clip_to_speech(events, speech_silences(video))
    if not events:
        return video, {"skipped": "입술소리 창이 모두 쉼 안 — 원본"}
    opened = open_events(events, event_apertures(video, events))
    if not opened:
        return video, {"skipped": f"HeyGen 이 입술소리 {len(events)}곳을 모두 이미 닫음 — 보정(추론) 생략", "events": len(events)}
    win = merge_windows(opened, 0.1)
    ls = cfg.get("latentsync") or {}
    d = os.path.expanduser(ls.get("dir", "~/.local/share/latentsync-src"))
    py, repo = os.path.join(d, "pyenv", "bin", "python"), os.path.join(d, "repo")
    ckpt = os.path.join(repo, "checkpoints", "latentsync_unet.pt")
    if not (os.path.isfile(py) and os.path.isfile(ckpt)):
        raise RuntimeError(f"LatentSync 가 설치돼 있지 않다({d}) — README 「립싱크 보정」 설치 절차")
    wav = os.path.join(work, "_relip16k.wav")
    run(["ffmpeg", "-v", "error", "-y", "-i", video, "-vn", "-ac", "1", "-ar", "16000", wav])
    raw = video.replace(".mp4", "-relip-raw.mp4")
    t0 = time.time()
    try:
        subprocess.run([py, "-m", "scripts.inference", "--unet_config_path", "configs/unet/stage2.yaml",
                        "--inference_ckpt_path", ckpt, "--inference_steps", str(ls.get("steps", 10)),
                        "--guidance_scale", str(ls.get("guidance", 1.0)), "--video_path", video, "--audio_path", wav,
                        "--video_out_path", raw], cwd=repo, check=True, capture_output=True,
                       env={**os.environ, "PYTORCH_ENABLE_MPS_FALLBACK": "1"})
        out = video.replace(".mp4", "-relip.mp4")
        spliced = splice_bilabial(raw, video, win, out)
    finally:
        for f in (wav, raw):
            if os.path.isfile(f):
                os.unlink(f)
    return out, {"engine": "latentsync", "sec": round(time.time() - t0), "events": len(events), "open": len(opened),
                 "windows": len(win), **spliced}


def try_relip(cfg, video, work):
    """보정이 실패해도(프로세스 종료·메모리 부족·미설치) 원본으로 계속 간다 — 실패 이유를 기록에 남긴다."""
    try:
        return relipsync(cfg, video, work)
    except (subprocess.CalledProcessError, RuntimeError, OSError) as e:
        tail = (getattr(e, "stderr", b"") or b"")[-300:]
        tail = tail.decode("utf-8", "replace") if isinstance(tail, bytes) else str(tail)
        return video, {"error": f"{type(e).__name__}: {e} {tail}".strip()}


def pause_mids(log, total, min_len=0.3):
    """최종 영상 트랙의 silencedetect 출력 → 문장 사이 쉼 가운데 시각(시작·끝 무음과 min_len 미만은 뺀다)."""
    return [round((a + b) / 2, 2) for a, b in silence_ranges(log, total, pad=0, min_len=min_len)
            if a > 0.05 and b < total - 0.05]


SYNCNET = os.path.join(os.path.dirname(os.path.abspath(__file__)), "syncnet_offset.py")


def sync_delay(measures, default=2, min_conf=3.0, cap=5):
    """SyncNet [(offset, conf)] → 영상을 늦출 프레임 수와 근거. offset 음수 = 입이 소리보다 먼저.
    HeyGen 은 엔진·방식과 무관하게 -1~-3 프레임(12-05 실측 6편, 실제 앵커는 +1) — 잴 수 없으면 기본 2."""
    ok = sorted(o for o, c in measures if c >= min_conf)
    if not ok:
        return default, "기본값"
    med = ok[len(ok) // 2] if len(ok) % 2 else (ok[len(ok) // 2 - 1] + ok[len(ok) // 2]) / 2
    return max(0, min(cap, int(round(-med)))), "SyncNet"


def measure_sync(cfg, video):
    """LatentSync 환경의 SyncNet 으로 시차를 잰다. 환경·가중치가 없거나 실패하면 [] (호출부가 기본값을 쓴다)."""
    ls = cfg.get("latentsync") or {}
    d = os.path.expanduser(ls.get("dir", "~/.local/share/latentsync-src"))
    py, repo = os.path.join(d, "pyenv", "bin", "python"), os.path.join(d, "repo")
    if not (os.path.isfile(py) and os.path.isfile(os.path.join(repo, "checkpoints", "auxiliary", "syncnet_v2.model"))):
        print("  [싱크] SyncNet 가중치가 없어 기본값을 쓴다 — README 「립싱크 보정」 설치 절차", file=sys.stderr)
        return []
    try:
        r = subprocess.run([py, SYNCNET, video], cwd=repo, capture_output=True, text=True, timeout=1800)
        if r.returncode:
            raise RuntimeError(r.stderr.strip()[-300:])
        return [tuple(x) for x in json.loads(r.stdout.strip().splitlines()[-1])]
    except (subprocess.TimeoutExpired, OSError, RuntimeError, ValueError, IndexError) as e:
        print(f"  [싱크] SyncNet 실패 — 기본값을 쓴다: {type(e).__name__} {e}", file=sys.stderr)
        return []


def delay_filter(frames, fps=25):
    """SyncNet 프레임(25fps)을 초로 바꾼 tpad — 원본 fps 가 25 가 아니어도 같은 시간만큼 늦춘다(12-05 Astra 지적)."""
    return f"tpad=start_duration={frames / fps:.3f}:start_mode=clone"


def delay_video(video, frames, out):
    """화면만 SyncNet frames(25fps) 만큼 늦춘다(첫 프레임 복제). 소리는 그대로, 길이는 소리 길이에 맞춘다."""
    run(["ffmpeg", "-v", "error", "-y", "-i", video, "-vf", delay_filter(frames), "-map", "0:v",
         "-map", "0:a", "-c:v", "libx264", "-crf", "18", "-preset", "medium", "-pix_fmt", "yuv420p", "-c:a", "copy",
         "-shortest", out])
    return out


def av_sync(cfg, video, ranges):
    """HeyGen 렌더의 입–소리 시차를 재서 화면을 늦춘다. (영상, 장면 구간, 기록) 반환."""
    measures = measure_sync(cfg, video)
    n, how = sync_delay(measures)
    info = {"delay_frames": n, "basis": how, "syncnet": measures}
    if not n:
        return video, ranges, info
    out = delay_video(video, n, video.replace(".mp4", "-sync.mp4"))
    d, total = n / 25, duration(out)
    ranges = [(min(a + d, total) if a else 0.0, min(b + d, total)) for a, b in ranges]
    ranges[-1] = (ranges[-1][0], total)
    return out, ranges, info


def check_ranges(video, ranges):
    out = lipsync("check", video, *[f"{a:.2f}-{b:.2f}" for a, b in ranges])
    return json.loads(out.strip().splitlines()[-1]) if out else None


def word_times(audio, work):
    """단어 시각(mlx_whisper 단어 타임스탬프). 실패하면 None, 말이 없으면 [] — 둘을 구분한다.
    호출마다 고유 폴더에 써서 이전 실행이 남긴 파일을 읽지 않는다(12-05 Astra 지적)."""
    d = tempfile.mkdtemp(prefix="_words-", dir=work)
    try:
        r = subprocess.run(["mlx_whisper", audio, "--model", "mlx-community/whisper-large-v3-turbo", "--language", "ko",
                            "--word-timestamps", "True", "--output-format", "json", "--output-dir", d,
                            "--output-name", "w"], capture_output=True)
        p = os.path.join(d, "w.json")
        if r.returncode or not os.path.isfile(p):
            return None
        segs = json.load(open(p, encoding="utf-8")).get("segments", [])
        return [w for seg in segs for w in seg.get("words", []) if "start" in w and "end" in w]
    except (OSError, ValueError):
        return None
    finally:
        shutil.rmtree(d, ignore_errors=True)


def main():
    # 파일로 보낼 때도 단계 줄이 바로 보이게(진행 보고가 로그를 읽는다)
    sys.stdout.reconfigure(line_buffering=True)
    sys.stderr.reconfigure(line_buffering=True)
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--script", required=True, help="원고 파일(한 줄 한 문장 또는 문단)")
    ap.add_argument("--topic", required=True, help="저장 폴더 이름에 쓸 영문 slug")
    ap.add_argument("--person", help="people.json 의 이름·별칭(없으면 default)")
    ap.add_argument("--engine", choices=sorted(ENGINES))
    ap.add_argument("--avatar", help="HeyGen avatar look id 직접 지정")
    ap.add_argument("--aspect", help="9:16 · 16:9 · 1:1")
    ap.add_argument("--gap", type=float, default=GAP)
    ap.add_argument("--no-check", action="store_true", help="문장별 받아쓰기 대조를 건너뛴다")
    ap.add_argument("--no-rhythm", action="store_true", help="말 덩어리 끝 늘이기를 끈다(기본 켬, config.json rhythm)")
    ap.add_argument("--audio-only", action="store_true")
    ap.add_argument("--no-gestures", action="store_true",
                    help="장면 나누기·Jev 제스처 없이 영상 하나로 만든다(기본은 6~12초 장면마다 Jev 가 제스처를 고른다)")
    ap.add_argument("--outfit", default="auto",
                    help="auto(기본, Jev 가 원고로 직업·복장을 고름) · none · outfits.json 의 복장 id 직접 지정")
    ap.add_argument("--gesture-only", help="(실험용) 제스처를 줄 장면 번호, 쉼표 구분 — 나머지 장면은 motion_prompt 없이")
    ap.add_argument("--relipsync", choices=["none", "latentsync"],
                    help="렌더 뒤 입 모양 보정(기본은 config.json relipsync, 없으면 none)")
    ap.add_argument("--telegram", metavar="설명", help="완성 영상과 입 모양 시트를 텔레그램으로 보낸다(설명 줄)")
    a = ap.parse_args()

    cfg = load_config()
    if cfg.get("require_mount") and not os.path.isdir(cfg["require_mount"]):
        sys.exit(f"저장 위치에 필요한 {cfg['require_mount']} 가 연결돼 있지 않다(config.json require_mount)")
    pkey, person = resolve_person(load_people(), a.person)
    avatar = a.avatar or person.get("heygen_avatar") or person.get("fallback_avatar")
    engine = a.engine or person["engine"]
    aspect = a.aspect or person.get("aspect", "9:16")
    if not person.get("heygen_avatar") and not a.avatar:
        print(f"[알림] {pkey} 본인 HeyGen 아바타가 없어 대역({person.get('fallback_avatar_name')})을 쓴다", file=sys.stderr)

    fish_key, hg_key = secret("FISH_AUDIO_API_KEY", cfg), secret("HEYGEN_API_KEY", cfg)
    jev_key = secret("JEV_API_KEY", cfg)
    if jev_key:
        os.environ.setdefault("JEV_API_KEY", jev_key)
    if not fish_key or (not a.audio_only and not hg_key):
        sys.exit("FISH_AUDIO_API_KEY·HEYGEN_API_KEY 가 필요하다(환경변수 또는 config.json env_file)")

    sentences = split_sentences(open(a.script, encoding="utf-8").read())
    if not sentences:
        sys.exit("원고가 비었다")
    stamp = f"{datetime.date.today():%Y-%m-%d}-{a.topic}"
    adir, vdir = os.path.join(cfg["output_audio_dir"], stamp), os.path.join(cfg["output_video_dir"], stamp)
    os.makedirs(adir, exist_ok=True)
    open(os.path.join(adir, "script.txt"), "w", encoding="utf-8").write("\n".join(sentences) + "\n")

    print(f"[1/4] Fish 합성 — {pkey} · 문장 {len(sentences)}개 · 쉼 {a.gap}초")
    parts, report = make_audio(sentences, person["fish_voice"], fish_key, adir, a.gap, not a.no_check,
                               rhythm=None if a.no_rhythm else rhythm_params(cfg), model=fish_model(person))
    gaps = sentence_gaps(sentences, a.gap)  # 문장 사이 쉼 — 뜻·길이에 따라(12-05 Astra·Fable)
    gaps_all = gaps + [a.gap]                # 장면 나누기용(마지막 문장 뒤)
    audio = build_track(parts, gaps, adir, "vo.mp3")
    dur = duration(audio)
    weak = [r for r in report if a.no_check is False and r["score"] < PASS]
    job = {"person": pkey, "voice": person["fish_voice"], "avatar": avatar, "engine": engine, "aspect": aspect,
           "gap": a.gap, "gaps": gaps, "rest_prompt": rest_prompt(cfg) is not None, "audio": audio, "audio_sec": round(dur, 2), "sentences": report}
    print(f"음성 {dur:.1f}초 → {audio}")
    for r in weak:
        print(f"[확인 필요] {r['i']:02d} 점수 {r['score']} — 원고 「{r['tts']}」 / 받아쓰기 「{r['heard']}」", file=sys.stderr)
    status = 1 if weak else 0
    # 음성 단계 기록을 먼저 남긴다 — 렌더가 실패해도(크레딧 부족 등) 쉼·음량·받아쓰기 결과가 남는다
    with open(os.path.join(adir, "job.json"), "w", encoding="utf-8") as f:
        json.dump(job, f, ensure_ascii=False, indent=1)

    if not a.audio_only:
        os.makedirs(vdir, exist_ok=True)
        gestures_on = not a.no_gestures
        looks = [a.avatar] if a.avatar else (person.get("looks") or [avatar])
        if gestures_on and aspect == "9:16" and not person.get("portrait", True) and not a.avatar:
            sys.exit(f"{pkey} 아바타는 가로 사진뿐이라 장면 방식(studio)에서 세로로 넣으면 위아래가 빈다 — "
                     "--aspect 16:9 로 만들거나 --no-gestures 로 한 영상(잘라 채움)으로 만든다")
        title = f"{pkey} {a.topic}"
        # 복장 — 원고로 직업을 추론해 최근 한국 출근룩 흐름의 복장을 입힌다(2026-12-05 사용자 지시). 내 계정 소유 기준 아바타만 가능.
        if a.outfit != "none" and not a.avatar:
            base = person.get("restyle_base")
            if not base:
                print(f"[복장] {pkey} 는 restyle_base(내 HeyGen 계정 소유 아바타)가 없어 복장을 바꾸지 않는다 — "
                      "공개 아바타는 옷을 바꿀 수 없다(HeyGen 404)", file=sys.stderr)
            else:
                outfits = load_outfits()
                if a.outfit == "auto":
                    choice = pick_outfit("\n".join(sentences), outfits)
                else:
                    choice = next(({"profession": pk, "outfit": a.outfit, "job_conf": None, "outfit_conf": None,
                                    "prompt": pv["outfits"][a.outfit]["prompt"], "ko": pv["outfits"][a.outfit]["ko"]}
                                   for pk, pv in outfits.items() if a.outfit in pv["outfits"]), None)
                    if not choice:
                        sys.exit(f"outfits.json 에 없는 복장: {a.outfit}")
                if choice:
                    look = ensure_outfit_look(hg_key, base, choice, aspect, vdir)
                    avatar, looks = look, [look]
                    job["outfit"] = {**choice, "look": look}
                    print(f"  복장 {choice['profession']}/{choice['outfit']}(Jev {choice['job_conf']}·{choice['outfit_conf']}) "
                          f"— {choice['ko']} → look {look}")
        job["avatar"] = avatar
        if gestures_on:
            groups = group_scenes([r["sec"] + gaps_all[r["i"]] for r in report])
            scene_audio = [build_track([parts[i] for i in g], [gaps_all[i] for i in g], adir, f"scene{j:02d}.mp3",
                                       lead=(j == 0), end="tail" if j == len(groups) - 1 else "gap")
                           for j, g in enumerate(groups)]
            texts = [" ".join(sentences[i] for i in g) for g in groups]
            gestures = load_gestures()
            picks = pick_gestures(texts, "\n".join(sentences), gestures)
            only = {int(x) for x in a.gesture_only.split(",")} if a.gesture_only else None
            names = [g if (only is None or j + 1 in only) else None for j, (g, _) in enumerate(picks)]
            scene_looks = [looks[j % len(looks)] for j in range(len(groups))]
            job["scenes"] = [{"sentences": g, "text": t_, "gesture": n, "jev": pg, "confidence": c, "look": lk,
                              "sec": round(duration(sa), 2)}
                             for g, t_, n, (pg, c), lk, sa in zip(groups, texts, names, picks, scene_looks, scene_audio)]
            for j, sc in enumerate(job["scenes"]):
                print(f"  장면{j + 1} {sc['sec']}초 · {sc['gesture']}({sc['confidence']}) · {sc['text'][:40]}")
            print(f"[2/4] HeyGen 렌더(장면 {len(groups)}개·제스처) — {engine} · {aspect}")
            vid, out, vdur, ranges = make_scenes_video(hg_key, scene_audio, names, scene_looks, engine, aspect,
                                                       title, vdir, gestures, rest=rest_prompt(cfg))
        else:
            print(f"[2/4] HeyGen 렌더 — {engine} · {aspect}")
            vid, out, vdur = make_video(hg_key, audio, avatar, engine, aspect, title, vdir, rest_prompt(cfg))
            edges, acc = [0.0], 0.0
            for g in group_scenes([r["sec"] + gaps_all[r["i"]] for r in report]):
                acc += sum(report[i]["sec"] + gaps_all[i] for i in g)
                edges.append(min(acc, vdur))
            edges[-1] = vdur
            ranges = [(edges[i], edges[i + 1]) for i in range(len(edges) - 1)]
        print(f"영상 {vdur:.1f}초 → {out}")
        # HeyGen 은 입이 소리보다 40~120ms 먼저 움직인다(12-05 SyncNet 실측) — 화면을 늦춰 맞춘다
        out, ranges, job["av_sync"] = av_sync(cfg, out, ranges)
        print(f"  싱크 보정 — 화면 {job['av_sync']['delay_frames']}프레임 늦춤({job['av_sync']['basis']} "
              f"{job['av_sync']['syncnet']})")

        # [3/4] 립싱크 관문 — 건너뛸 수 없다(2026-12-05 사용자 「립싱크를 확인하는 과정을 꼭 고치도록」)
        print("[3/4] 립싱크 검사 — 장면마다 정면 얼굴(검출률 80% 이상)이 관문, 입 벌림 비·상관은 경고")
        res = check_ranges(out, ranges)
        if res is None:
            job.update({"video_id": vid, "video": out, "video_sec": vdur, "lipsync": "미실행"})
            json.dump(job, open(os.path.join(vdir, "job.json"), "w", encoding="utf-8"), ensure_ascii=False, indent=1)
            print("립싱크 검사 미실행 — uv·mediapipe 를 확인하고 다시 돌린다. 영상은 보내지 않는다.", file=sys.stderr)
            return 4
        bad = [j for j, r in enumerate(res) if not r["pass"]]
        if bad and gestures_on and any(scene_looks[j] != looks[0] or names[j] for j in bad):
            print(f"  관문 실패 장면 {[j + 1 for j in bad]} — 정면 아바타·제스처 없음으로 한 번 다시 렌더", file=sys.stderr)
            for j in bad:
                scene_looks[j], names[j] = looks[0], None
                job["scenes"][j].update(look=looks[0], gesture=None, refixed=res[j]["reason"])
            vid, out, vdur, ranges = make_scenes_video(hg_key, scene_audio, names, scene_looks, engine, aspect,
                                                       title, vdir, gestures, tag="-fix", rest=rest_prompt(cfg))
            out, ranges, job["av_sync"] = av_sync(cfg, out, ranges)
            res = check_ranges(out, ranges) or res
            bad = [j for j, r in enumerate(res) if not r["pass"]]
        for j, r in enumerate(res):
            mark = "통과" if r["pass"] else "실패"
            print(f"  구간{j + 1} {mark} · 검출 {r['detect']} · 말/쉼 {r['ratio']} · 상관 {r['corr']}"
                  f"{' · ' + r['reason'] if r['reason'] else ''}{' · 경고: ' + r['warn'] if r.get('warn') else ''}")
        job.update({"video_id": vid, "video": out, "video_sec": vdur, "lipsync": res})
        relip = a.relipsync or cfg.get("relipsync", "none")
        if relip == "latentsync" and not bad:
            print("  립싱크 보정(LatentSync, 로컬) — 입 모양만 다시 맞춘다. 30초에 수십 분 걸린다")
            job["relipsync"] = "진행 중"
            json.dump(job, open(os.path.join(vdir, "job.json"), "w", encoding="utf-8"), ensure_ascii=False, indent=1)
            new, info = try_relip(cfg, out, adir)
            job.update({"video_heygen": out, "video": new, "relipsync": info})
            if new != out:
                print(f"  보정본 {new} ({info['sec']}초 · 창 {info['windows']}개)")
            else:
                print(f"  보정 건너뜀 — {info.get('skipped') or info.get('error')}", file=sys.stderr)
            out = new

        # 입 모양 시트 — ㅁ·ㅂ·ㅍ 시작과 문장 사이 쉼(사람이 보는 증거). 시각은 최종 영상 자체 트랙에서 잰다
        # (원래 음성 시각 + 장면 보정은 0.04초 어긋나 닫힘이 8/11 ↔ 10/11 로 갈렸다 — 12-05 실측·Astra 지적).
        slog = subprocess.run(["ffmpeg", "-hide_banner", "-i", out, "-af", "silencedetect=n=-40dB:d=0.3", "-f", "null", "-"],
                              capture_output=True, text=True).stderr
        fw = word_times(out, adir)
        if fw is None:
            print("  [시트] 최종 영상 받아쓰기 실패 — 쉼만 찍는다", file=sys.stderr)
        times = sheet_times(fw or [], pause_mids(slog, duration(out)))
        sheet = os.path.join(vdir, "lipsync-sheet.jpg")
        so = lipsync("sheet", out, sheet, *[f"{k}:{tm:.2f}" for tm, k in times])
        summary = json.loads(so.strip().splitlines()[-1]) if so else None
        if not summary or not os.path.isfile(sheet):
            print("입 모양 시트를 만들지 못했다 — 립싱크 검사 미실행으로 본다. 영상은 보내지 않는다.", file=sys.stderr)
            job["lipsync_sheet"] = "미실행"
            status = 4
        else:
            job["lipsync_sheet"] = {"path": sheet, **summary}
            print(f"  입 모양 시트 {sheet} — {summary['text']}")
        if bad:
            print(f"립싱크 관문 실패 장면 {[j + 1 for j in bad]} — 영상은 보내지 않는다. 원인을 고치고 다시 만든다.", file=sys.stderr)
            status = 3
        if status in (0, 1) and a.telegram is not None:
            w, h = (1080, 1920) if aspect == "9:16" else (1920, 1080) if aspect == "16:9" else (1080, 1080)
            job["telegram_message_id"] = telegram_video(cfg, out, a.telegram or f"{pkey} · {a.topic}", w, h)
            job["telegram_sheet_id"] = telegram_photo(
                cfg, sheet, f"입 모양 시트 — {summary['text']} (PAUSE=문장 사이 쉼·M/B/P=ㅁ·ㅂ·ㅍ 시작, 둘 다 입이 닫혀야 정상)")
            print(f"[4/4] 텔레그램 전송 영상 {job['telegram_message_id']} · 시트 {job['telegram_sheet_id']}")
    for p_ in parts:
        os.unlink(p_)
    path = os.path.join(vdir if not a.audio_only else adir, "job.json")
    json.dump(job, open(path, "w", encoding="utf-8"), ensure_ascii=False, indent=1)
    print(f"기록 {path}")
    return status


if __name__ == "__main__":
    sys.exit(main())
