---
name: meta-avatar
description: 원고를 지정한 인물의 Fish Audio 목소리와 HeyGen 아바타가 말하는 쇼츠 영상(기본 세로 9:16)으로 만든다. 숫자·기호는 한글 읽기 규칙대로 풀고, 문장마다 따로 합성해 문장 사이를 쉬게 하고, 받아쓰기로 읽기 오류를 잡는다. Jev 가 원고로 화자의 직업을 추론해 최근 한국 출근룩 흐름의 복장을 입히고, 6~12초 장면마다 원고에 맞는 제스처를 고른다. 렌더 뒤 립싱크 검사(정면 얼굴 관문 + 입 모양 시트)를 건너뛸 수 없다. 트리거 — "/meta-avatar", "아바타 쇼츠", "heygen + fish", "헤이젠 피시", "아바타 영상 만들어", "<인물> 목소리와 아바타로", "아바타 제스처", "아바타 복장", "make-avatar-shorts"(옛 이름)
metadata:
  short-description: HeyGen 아바타 + Fish 목소리 쇼츠(복장·제스처·립싱크 검사)
---

# /meta-avatar

원고 → (인물의) Fish Audio 목소리 → HeyGen 아바타 립싱크 영상. 원고에 맞는 복장과 장면별 제스처는 Jev 가 고른다.

## 먼저 읽는다

- **한글 읽기 규칙** [references/korean-tts-reading.md](references/korean-tts-reading.md) — 숫자·단위·기호·약어·문장 쉼·합성 뒤 확인. 원고를 쓰거나 고칠 때 이 규칙으로 미리 피한다(사전에 없는 단위는 직접 풀어 쓴다).
- 인물 등록부: 플러그인 `people.json`(공개 자산 기본 인물) + 사용자 설정 폴더의 `people.json`(같은 키면 사용자 쪽이 이긴다).

## 설정 (처음 한 번)

설정 폴더는 `$META_AVATAR_HOME`, 없으면 `~/.config/meta-avatar/`. 예시는 플러그인 루트 `config.example.json`·`people.example.json`.

- `config.json` — `output_audio_dir`·`output_video_dir`(결과 저장), `require_mount`(저장 위치가 외장 디스크면 그 마운트 경로 — 없으면 멈춘다), `env_file`(키 파일), `telegram.env_file`·`telegram.chat_id`.
- 키(환경변수 우선, 없으면 `env_file`): `FISH_AUDIO_API_KEY`·`HEYGEN_API_KEY`(필수), `JEV_API_KEY`(복장·제스처 — 없으면 둘 다 기본값으로 계속), `TELEGRAM_BOT_TOKEN`(전송할 때만).
- 도구: `ffmpeg`·`node`·`mlx_whisper`(받아쓰기·시트 시각)·`uv`(립싱크 검사 — Python 3.12 + mediapipe 를 알아서 받는다).

## 인물

`--person <이름|별칭>`. 없으면 `default`.

| 키 | 뜻 |
|---|---|
| `fish_voice` | Fish 보이스 reference_id |
| `heygen_avatar` / `fallback_avatar` | HeyGen look id(본인 아바타가 없으면 대역) |
| `restyle_base` | **내 HeyGen 계정 소유** look — 있을 때만 복장을 바꾼다(공개 아바타는 옷을 바꿀 수 없다, 404) |
| `looks` | 장면에 쓸 look 목록 — **정면 사진만**(측면은 입을 못 맞춘다) |
| `engine` · `aspect` · `portrait` | 렌더 엔진 · 화면 비율 · 세로 사진 여부(`false` 면 9:16 장면 방식 불가) |
| `consent` | 동의 근거(날짜) |

**새 인물** — 실존 인물의 목소리·얼굴 복제는 **본인 동의를 사용자에게 먼저 확인**한다. 확인 없이 만들지 않는다.
1. 목소리: Fish 클론(1~2분 깨끗한 단독 발화 권장) → `fish_voice`.
2. 아바타: HeyGen `POST /v3/avatars`(사진 `type: photo` 또는 영상 `type: digital_twin` + 동의 절차, 실존 인물이 아니면 `type: prompt` 합성 인물). **정면을 보고 입을 다문 세로 사진**으로 만든다 → `heygen_avatar`·`restyle_base`·`looks`.
3. 사용자 `people.json` 에 넣고 `python3 -m unittest tests/test_meta_avatar.py`.

## 실행

```bash
S="${CLAUDE_PLUGIN_ROOT:-$HOME/.claude/skills/meta-avatar/../..}/skills/meta-avatar/scripts/meta_avatar.py"
python3 "$S" --script 원고.txt --topic <영문-slug> [--person 이름] [--outfit auto|none|<복장id>] \
          [--no-gestures] [--engine avatar_iv] [--aspect 9:16] [--gap 0.45] [--telegram "설명 줄"] [--audio-only]
```

단계: ① 문장마다 정규화 → 말 덩어리 끝에 쉼표 → Fish 합성 → 받아쓰기 대조(0.85 미만 최대 4번 재합성) → 말 덩어리 끝 단어 늘이기 → 0.45초 쉼으로 결합 ② 복장(Jev) ③ 장면별 제스처(Jev) → HeyGen 장면 조합 렌더 → 실제 컷에 맞춘 확대 컷(펀치 인) ④ **싱크 보정**(SyncNet 으로 입–소리 시차를 재서 화면을 늦춤) → **립싱크 검사**(정면 관문) → (설정 시) LatentSync 입 모양 보정 → 입 모양 시트 ⑤ (선택) 텔레그램에 영상 + 입 모양 시트.

종료 코드: 0 정상 · 1 받아쓰기 확인 필요 문장 있음 · **3 립싱크 관문 실패(영상 안 보냄)** · **4 립싱크 검사 미실행(영상 안 보냄)**.

## 복장 (기본 `--outfit auto`)

- Jev 가 원고로 화자의 직업(`outfits.json` 의 8종: 의료·법·금융·IT·교육·요리·뷰티·운동·일반)을 고르고, 그 직업의 복장 2~3가지 중 원고 분위기에 맞는 것을 고른다.
- 복장 목록은 **전형적인 제복 대신 최근 한국 출근룩 흐름**(회사원코어·뉴 오피스 코어·오버사이즈 블레이저·셋업·니트 레이어드·포엣 코어·비비드 포인트, 의료복은 저채도 슬림핏)으로 정했다. 근거는 `outfits.json` 머리말. 계절·트렌드가 바뀌면 이 파일만 고친다.
- 기준 아바타(`restyle_base`)에 `POST /v3/avatars type: prompt` + `avatar_id` 로 옷을 입힌 look 을 만든다(얼굴 유지). 같은 기준·복장은 설정 폴더 `outfit-looks.json` 캐시를 다시 쓴다. 만든 뒤 미리보기에 **정면 얼굴**이 안 잡히면 쓰지 않는다.

## 제스처·장면 (기본 켜짐, `--no-gestures` 로 끔)

- `motion_prompt` 는 영상 하나에 하나뿐이라 원고를 **6~12초 장면**으로 묶어 장면 조합(`type: studio`)으로 만든다. 장면마다 음성·제스처를 따로 준다.
- 제스처 `gestures.json`(8종: hook·warning·explain·list·emphasize·expert·empathy·cta)을 장면마다 Jev 가 고른다. Jev 실패 시 explain.
- 장면 경계의 자세 끊김은 **정면 그대로 짝수 장면만 12% 확대(펀치 인)** 해서 의도한 컷처럼 보이게 한다. 컷 지점은 계산값이 아니라 실제 영상에서 화면이 바뀐 프레임(HeyGen 이 장면마다 음성 끝을 약 25ms 자른다).
- 장면 조합은 잘라 채우지 않는다 — 가로 사진 아바타는 9:16 장면 방식에서 멈춘다(`--aspect 16:9` 또는 `--no-gestures`).

## 문장 안 리듬 (기본 켬, 12-05)

Fish 는 문장 안 단어 길이가 고르다 — 단어별 음절 길이 nPVI(이웃 단어 차이) Fish 21~27, 실제 앵커 44(받아쓰기 단어 시각으로 잼, 사용자 「문장 안에서도 간격이 너무 일정해서 ai slop」). 사람은 말 덩어리 끝 음절을 늘인다. 그래서:
- `phrase_final` 이 말 덩어리 끝을 고른다: 문장 끝·쉼표 단어, 네 단어 이상 문장의 주제(은·는)·연결 어미(하면·었고·아서/어서·지만·는데·이도 등) 단어. 명사(화면·광고·정도)·꾸미는 말(있는·맞는 등)은 제외.
- 합성 전 `phrase_commas` 로 그 자리에 쉼표, 합성 뒤 `phrase_rhythm` 이 받아쓰기 단어 경계로 그 단어를 1.10배 늘이고(음높이 유지) 뒤에 0.07초 쉼. 설정 `rhythm`: false(끔)·{"slow", "pause"}, 실행 `--no-rhythm`.
- 한계: 같은 합성에서 늘이기 전후 nPVI 24 → 27·25·30(1.10·1.15·1.22배) — 받아쓰기 경계 흔들림이 효과만큼 커서 지표로 강도를 고르지 않는다(귀로 판단). 말투 지시 [친구에게 말하듯]·[emphasis] 는 Fish 가 거의 반영하지 않았다(+2). 길이는 30초에 약 1~2초 늘어난다.

## 싱크 보정 (항상, 12-05)

HeyGen 은 엔진·방식과 무관하게 입이 소리보다 1~3프레임(40~120ms) 먼저 움직인다 — SyncNet 실측 6편(Avatar 6·IV·V, 단일·장면 방식) 모두 −1~−3, 실제 앵커 영상은 +1. 사용자가 처음부터 말한 「싱크가 안 맞는다」의 원인이다. 렌더 직후 `syncnet_offset.py`(LatentSync 환경의 SyncNet, 1초·가운데에서 8초씩)로 재서 `sync_delay` 만큼 화면을 늦춘다(`delay_video`, 첫 프레임 복제·소리 그대로). 가중치가 없으면 기본 2프레임. 결과는 `job.json` `av_sync`. SyncNet offset 부호는 소리를 일부러 ±200ms 밀어 확인했다(소리 늦음 = 음수).

## 립싱크 보정 (LatentSync, 로컬·무료 — 설정 `relipsync: "latentsync"` 또는 `--relipsync latentsync`)

HeyGen 은 한국어 ㅁ·ㅂ·ㅍ 입술 닫힘이 약하다. 렌더 뒤 LatentSync 1.5 로 입 주변을 다시 그리고, **입술을 닫아야 하는 짧은 창에서만** 보정 화면을 쓴다(`splice_bilabial`, 소리는 원래 트랙).
- 실측(2026-12-05, 같은 30초 클립 같은 16개 시각): ㅁ·ㅂ·ㅍ 닫힘 HeyGen 4/11 → **LatentSync 9/11**(쉼 3/5 동일, 말할 때 입 열림 82%→77%). 얼굴 아래쪽이 조금 부드러워진다. MuseTalk 1.5 는 0/5·4/11 로 더 나빴다.
- 속도 최적화(8초 구간 격자): 단계 20·guidance 1.5 = 881초 → **단계 10·guidance 1.0 = 367초**, 입 닫힘(4/4)·화면 차이 없음. 기본값은 10·1.0(`config.json latentsync.steps·guidance` 로 바꾼다). guidance 1.0 은 분류기 없는 안내를 꺼 UNet 을 단계마다 한 번만 돌린다.
- 설치(Apple Silicon, 약 5GB): `git clone https://github.com/ssrsybz/LatentSync1.5-mac <dir>/repo` → uv 로 Python 3.10 환경 `<dir>/pyenv`(torch 2.4.1·eva-decord·mediapipe>=0.10.13,<0.10.30 — 원본 setup 의 conda·apt 는 쓰지 않는다) → `huggingface-cli download ByteDance/LatentSync-1.5 latentsync_unet.pt whisper/tiny.pt auxiliary/syncnet_v2.model auxiliary/sfd_face.pth --local-dir <dir>/repo/checkpoints`(auxiliary 둘은 싱크 측정용). `<dir>` 기본은 `~/.local/share/latentsync-src`.
- 무음에서 입을 여는 LatentSync 경향(무음 프레임 입 닫힘 원본 67% → 보정 44~54%)은 아래 입술소리 창 방식이 무음을 원본으로 두어 함께 막는다(옛 `splice_silence` 는 12-05 Astra 리뷰 뒤 제거).
- 전체 판(27초, 복장·제스처) 실측: 보정 904초, 보정 전 쉼 3/5·ㅁ·ㅂ·ㅍ 3/11 → 최종 3/5·10/11.
- **입술소리 창만 보정**(`bilabial_windows`·`splice_bilabial`, 12-05): 전체 보정은 말하는 내내 입을 덜 벌린다 — 모음 한가운데 평균 벌림 실제 앵커 0.056 · HeyGen 0.045 · 전체 보정 0.029(모음 중 닫혀 보이는 비율 2%·31%·43%). 그래서 초성 ㅁ·ㅂ·ㅃ·ㅍ 음절 시작 앞 0.08~뒤 0.10초, 받침 ㅁ·ㅂ 음절 끝 앞 0.10~뒤 0.08초 창(0.1초 미만 간격은 이음)만 보정 화면, 나머지(무음 포함)는 HeyGen 화면. 실측(영상 자체 소리 시각 기준): ㅁ·ㅂ·ㅍ 10/11 그대로, 모음 벌림 0.029 → 0.041, 쉼 3/5. 창 시각은 영상 자신의 트랙을 받아써 잰다(장면마다 약 25ms 잘림 반영 — 원래 음성 시각으로 재면 0.04초 늦어 닫힘이 8/11 로 낮게 나온다). 입 모양 시트도 최종 영상 자체 트랙의 단어·무음(0.3초 이상) 시각으로 찍는다.
- 실패 처리(12-05 Astra 리뷰): 창은 추론 전에 잰다 — 받아쓰기 실패·입술소리 없음이면 추론하지 않고 원본. LatentSync 가 죽어도(메모리 부족 등) 원본으로 계속 가고 `job.json` `relipsync.error` 에 남긴다(보정 전에 기록을 한 번 저장). 보정본이 짧으면 끝난 뒤는 원본(overlay `eof_action=pass`). 싱크 지연은 SyncNet 25fps 프레임을 초로 바꿔 `tpad=start_duration` 으로 건다. SyncNet 시간 초과·실패는 기본 2프레임.
- guidance 를 2.0·2.5 로 올리면(분류기 없는 안내 켬) 모음 벌림이 0.026 → 0.029·0.031 로 조금 늘지만 시간은 약 2배 — 창 방식이 더 낫다. 측정 도구: ㅏ·ㅣ 벌림 차는 실제 앵커에서도 +0.004 라 이 방법으로는 가릴 수 없다(지표로 쓰지 않는다). 소리 크기–입 벌림 상관은 r 0.03~0.16 으로 너무 약해 A/V 시차 판단에 쓰지 않는다.
- 얼굴 관문을 통과한 영상에만 적용하고, 입 모양 시트·전송 영상은 보정본이다(`job.json` 의 `video_heygen` 에 원본).

## 립싱크 검사 (건너뛸 수 없다)

렌더 뒤 `scripts/lipsync_check.py`(mediapipe 얼굴 랜드마크)가 자동으로 돈다.
- **관문 — 장면마다 정면 얼굴 검출률 80% 이상.** 측면·가림이면 HeyGen 이 입을 못 맞춘다. 실패 장면은 정면 look·제스처 없음으로 **한 번** 자동 재렌더, 그래도 실패면 종료 코드 3 이고 영상을 보내지 않는다.
- **경고 — 말/쉼 입 벌림 비(1.1 미만), 입 움직임·소리 상관(0.1 미만).** 장면마다 흔들리고 사람이 본 판단과 순위가 어긋나서 관문으로 쓰지 않는다. `job.json` 에 남긴다.
- **입 모양 시트 `lipsync-sheet.jpg`** — ㅁ·ㅂ·ㅍ 로 시작하는 단어(입술이 닫혀야 함)와 문장 사이 쉼(입이 닫혀야 함)의 입 주변을 한 장에 모은다. 영상과 함께 보내고, **보고 전에 직접 열어 본다.** 검은 칸은 얼굴을 못 찾은 시각이다.
- 검사를 돌릴 수 없으면(uv·mediapipe 없음) 종료 코드 4 「립싱크 검사 미실행」 — 영상을 보내지 않는다.
- 사용자가 립싱크가 안 맞는다고 하면: 시트와 `job.json` 의 `lipsync` 를 보고 장면을 특정한 뒤 원인(측면 look·복장 미리보기·특정 제스처)을 실험으로 가른다. 한 번에 여러 조건을 바꾸지 않는다(`--gesture-only 1,3` 은 제스처 영향을 가르는 실험용).

## 검수와 보고

- 보고: 인물·목소리·아바타(대역·복장)·엔진·길이·장면별 제스처·립싱크 관문 결과·경고·시트 경로·텔레그램 메시지 번호.
- 시트를 보지 않고 「립싱크 확인 완료」라고 쓰지 않는다.

## 알려진 한계 (2026-12 실측)

- HeyGen 은 오디오 입력에 언어(한국어 입 모양) 지정이 없다. 엔진 셋(Avatar IV·V·6) 모두 ㅁ·ㅂ 입술 닫힘이 약하다. 정밀 립싱크(`/v3/lipsyncs` precision)를 덧씌워도 나아지지 않았다.
- 문장 사이 쉼을 넣으면 쉼 구간의 입 닫힘이 좋아진다.
- HeyGen 영상 URL 은 기한이 있어 바로 내려받는다. v2 API 는 폐지됐다 — v3 만 쓴다.
