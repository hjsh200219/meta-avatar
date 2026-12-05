# meta-avatar

원고를 **Fish Audio 목소리**와 **HeyGen 아바타**가 말하는 한국어 쇼츠 영상으로 만드는 Claude Code 플러그인입니다.

- **한글 읽기 정규화** — 숫자·단위·기호·영문 약어를 한글로 풀어 읽힙니다(`5개`→다섯 개, `30%`→삼십 퍼센트, `24시간`→스물네 시간).
- **문장 사이 쉼** — 문장마다 따로 합성해 이어 붙입니다. 쉼 길이는 문장 뜻·길이에 따라 0.3~0.8초로 다르고(질문 뒤 길게, 짧은 인사 뒤 짧게), 쉼은 디지털 무음 대신 아주 작은 배경음으로 채우며, 문장 사이 음량을 맞춥니다.
- **문장 안 리듬** — 말 덩어리 끝(「~은/는」, 「~하면」, 「~했고」 등)에 쉼표를 넣어 합성하고, 그 단어를 살짝 늘여 사람처럼 굴곡을 줍니다. 짧은 쉼은 소리가 끊긴 가장 조용한 자리에만 넣습니다(`--no-rhythm` 으로 끔).
- **받아쓰기 대조** — 합성한 문장을 다시 받아써서 원고와 다르면 다시 합성합니다.
- **복장** — Jev 가 원고로 화자의 직업을 추론하고, 최근 한국 출근룩 흐름의 복장을 골라 아바타에 입힙니다(내 계정 소유 아바타만).
- **제스처** — 6~12초 장면마다 Jev 가 원고에 맞는 몸짓(질문·경고·설명·열거·강조·전문가·공감·마무리)을 고르고, 장면 전환은 확대 컷으로 잇습니다.
- **쉼 표정** — 문장 사이 쉼에서 아바타가 이를 보이며 웃지 않도록 HeyGen 에 중립 표정 지시를 넣습니다(효과는 렌더마다 들쭉날쭉해 아직 입증되지 않았습니다).
- **립싱크 보정(선택, 로컬·무료)** — 렌더 뒤 LatentSync 1.5 로, HeyGen 이 실제로 입을 닫지 않은 ㅁ·ㅂ·ㅍ 순간에만 입 주변을 덧씌웁니다(색 맞추기·경계 섞기로 깜빡임 없음, 모두 닫혀 있으면 건너뜀, Apple Silicon).
- **싱크 보정** — HeyGen 은 입이 소리보다 40~120ms 먼저 움직입니다. 렌더 직후 SyncNet 으로 재서 화면을 그만큼 늦춥니다(LatentSync 환경이 없으면 2프레임).
- **립싱크 검사(건너뛸 수 없음)** — 장면마다 정면 얼굴을 검사하고, ㅁ·ㅂ·ㅍ 시작과 문장 사이 쉼의 입 모양을 한 장의 시트로 만들어 함께 보냅니다.

## 설치

```bash
claude plugin marketplace add hjsh200219/meta-avatar
claude plugin install meta-avatar@meta-avatar
```

## 준비

1. 키: `FISH_AUDIO_API_KEY`·`HEYGEN_API_KEY`(필수), `JEV_API_KEY`(복장·제스처 선택 — 없으면 기본값), `TELEGRAM_BOT_TOKEN`(전송 시).
   환경변수로 두거나 설정의 `env_file` 에 둡니다.
2. 설정: `config.example.json`·`people.example.json` 을 `~/.config/meta-avatar/` 에 `config.json`·`people.json` 으로 복사해 고칩니다.
3. 도구: `ffmpeg`·`node`·`mlx_whisper`(Apple Silicon)·`uv`(립싱크 검사가 Python 3.12 + mediapipe 를 알아서 받습니다).

## 사용

Claude Code 에서 `/meta-avatar` 또는 「이 원고로 아바타 쇼츠 만들어줘」. 직접 실행:

```bash
python3 skills/meta-avatar/scripts/meta_avatar.py --script 원고.txt --topic my-first-short --telegram "설명"
```

종료 코드: `0` 정상 · `1` 받아쓰기 확인 필요 · `3` 립싱크 관문 실패(전송 안 함) · `4` 립싱크 검사 미실행(전송 안 함).

자세한 규칙은 [skills/meta-avatar/SKILL.md](skills/meta-avatar/SKILL.md), 한글 읽기 규칙은 [references/korean-tts-reading.md](skills/meta-avatar/references/korean-tts-reading.md).

## 주의

- 실존 인물의 목소리·얼굴 복제는 본인 동의를 받은 뒤에만 등록하세요.
- HeyGen 은 한국어 입 모양을 따로 지정할 수 없어, ㅁ·ㅂ·ㅍ 입술 닫힘이 약할 수 있습니다(시트로 확인).
- 포함한 `tts-normalize.mjs`·`korean-numbers.mjs`·`jev.py` 는 이 플러그인이 혼자 돌도록 넣은 사본입니다.
