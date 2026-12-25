# Rust 이식 기록

비교 기준은 공개 저장소 커밋 `1012242f6c0539f4412c6d966c0ad887ed261c22`이다.
옛 경로는 `skills/meta-avatar/scripts/` 기준이다. 주 실행기는 하위 명령 없이 옵션을 받는다.

| 명령 | 옛 파일 | Rust 모듈 | 시험 |
| --- | --- | --- | --- |
| `meta-avatar --script ... --topic ...` | meta_avatar.py | options, main, job, audio, render, sync | 문장·음성·장면·재개·관문 |
| `meta-avatar jev` | jev.py (모듈) | api | 로컬 HTTP |
| `meta-avatar tts-normalize` | tts-normalize.mjs, korean-numbers.mjs | normalize | self-test, 차등 |
| `meta-avatar lipsync-check [check]` | lipsync_check.py | lipsync | Judge, Frontal |
| `meta-avatar lipsync-check face` | lipsync_check.py | lipsync | Frontal |
| `meta-avatar lipsync-check sheet` | lipsync_check.py | lipsync | SheetSummary |
| `meta-avatar splice-mouth [apertures]` | splice_mouth.py | splice | FrameAlpha, MouthMask, ColorMatch, 영상 |
| `meta-avatar syncnet-offset` | syncnet_offset.py | sync | SyncDelay, 모델 대역 |

기준선은 Node 자체 시험 23/23 통과. 기본 인터프리터에서는 78개 중 2개가 MediaPipe 설치를 요구했다.
지정된 3.12 환경에 MediaPipe·NumPy·OpenCV를 갖춘 뒤 `unittest discover -s tests`로 78/78 통과했다. 실행기를 바꾸기 전 빈 바이너리에서 필수 인자 종료 코드와 정규화 자체 시험이 실패함을 확인했다. 새 시험은 필요한 옛 코드만 `git show 1012242:<경로>`로 임시 폴더에 꺼낸다. 실행 중에는 옛 소스나 Git이 필요 없다.

## 시험 대응

아래 수는 기준 커밋의 세 시험 파일에서 각 클래스의 `def test_`를 센 값이다. Rust에서는 같은 준비가 필요한 사례를 묶었다.

| 옛 클래스 | 수 | Rust 시험 위치와 확인 항목 |
| --- | ---: | --- |
| SplitSentences, Score, Normalize | 4+2+2 | audio의 문장 분리, 받아쓰기 비교, 숫자·단위 |
| ResolvePerson, PeopleFile, GestureFile | 4+1+1 | render/tests의 registry_and_aliases, gestures_and_outfits |
| GroupScenes, StudioBody, PunchIn | 4+4+3 | render/tests의 scene_boundaries, request_shapes와 pipeline의 단일·장면 렌더 |
| Outfits | 2 | render/tests의 복장 사전, 기준 아바타별 캐시 |
| PhraseRhythm, FishModel | 7+1 | audio의 phrase_rules, parameters_and_gains, filter, normalizer_and_fish_defaults |
| SheetTimes, SilenceRanges, BilabialWindows, SyncDelay | 2+1+3+4 | sync의 original_window_and_pause_cases와 original_sync_and_sheet_cases |
| AstraReview | 8 | audio의 관형형·오래된 파일, sync의 시간·시차·시간 초과·받아쓰기 실패, pipeline의 입 합성·실패 시 원본 유지 |
| NaturalReview | 13 | audio의 경계 4종·페이드·잡음·문장 쉼·결합·음량, sync의 창 병합·열림·무음, pipeline의 전부 닫힌 경우 추론 생략 |
| Judge, SheetSummary, Frontal | 3+1+2 | lipsync의 발화·쉼·측면·시트 집계·정면·상관 경고 |
| FrameAlpha, ColorMatch, MouthMask, NoFaceKeepsOriginal, KeepsBrightness | 2+1+1+1+1 | splice의 경계·색 보정·마스크, verification의 소리·밝기·짧은 보정본 |

## 차등 시험 결과

- 정규화 5,188건에서 `text`, `changes`, `warnings` 차이 0건. 단위·숫자·조사·시각·기호와 기존 자체 시험을 포함한 4,723건에 옛 주 실행기 시험의 한글 문자열 상수 99개와 윤년 날짜 366개를 더했다. 날짜 한 건마다 한글·하이픈·점 표기를 함께 넣었다. CLI 4건은 표준 출력·표준 오류·종료 코드까지 비교했다.
- 두 정규화 파일의 머리말은 다른 저장소 원본에서 이곳으로 가져온 사본임을 밝힌다. 이식 기준은 이 플러그인의 버전 2다. 예컨대 `5개`는 `다섯개`로 붙여 쓰며 `$50,`의 뒤 쉼표도 통화 규칙이 소비한다. 읽기 안내 예시의 띄어쓰기와 차이가 있는 동작을 보존했다.
- 음성 계산·필터 780건, 무음·입술소리·시차 계산 3,500건, 얼굴 판정 250건과 NumPy 합성 100건에서 차이 0건. ffmpeg 인자는 음성 7개와 지연·SyncNet 13개를 자동 비교한다. 소수 시각의 지수 표기와 프레임 경계의 짝수 반올림을 보존한다. 로컬 ffmpeg가 `-ss 1e-06`을 거절하는 동작도 같다.
- 합성 영상에 실제 MediaPipe를 실행해 검사·얼굴·시트·입 합성·최소 벌림 5개 결과의 JSON 값, MP4와 JPEG 바이트를 대조했다. 얼굴이 없는 영상에서 원본을 보존하는 경로다. 두 실행기의 ffmpeg·ffprobe 인자 배열 18개와 별도 두 구간 검사 6개가 일치했다. 사람이 등장하는 렌더의 품질은 이 시험으로 판정할 수 없다.
- 루프백 HTTP 서버에서 9개 계약의 메서드·경로·명시한 헤더·JSON 값 또는 multipart 필드를 비교했다. Fish, HeyGen, Jev, 429·529, HTML 403, 422, 이미지, 자산 업로드, 영상·사진 전송을 포함한다. Jev 시간 초과 시 총 3회 시도와 1.5초·3초 대기 순서도 비교했다. 실제 서비스에 요청하거나 메시지를 전송하지 않았다.
- `cli/tests/pipeline.rs`는 임시 HOME, 가짜 키, 로컬 서버와 실제 ffmpeg·ffprobe를 사용한다. 출력·오류·종료 코드, 기존 산출물·기록·인자 배열을 비교한다. 검사 실패 시 재렌더는 한 번만 하며 관문 실패 3, 검사 미실행 4, 받아쓰기 확인 필요 1을 구별한다. 디버그용 시험 대역은 릴리스 실행기에서 거절한다.

## 저장과 재개

0.3은 음성 기록과 복장 캐시를 남겼지만 렌더 ID를 읽어 재개하지 않았다. 다운로드 실패 뒤 같은 명령을 다시 실행한 시험에서 옛 판은 영상 생성 요청이 2회, 새 판은 1회였다. 세 문장의 Fish 합성도 6회에서 3회로 줄었다. 중복 과금 방지 요청에 따라 이 동작을 바꿨다.

1. 기존 설정·인물·환경 파일, 날짜와 주제로 만든 결과 폴더, `job.json`과 `outfit-looks.json` 위치를 유지한다. 같은 음성 작업의 `script.txt`를 실행 동안 잠근다.
2. 영상 폴더의 `.render-<SHA-256>.json`은 원고·인물·음성 모델·쉼·리듬·엔진·화면 비율·복장·제스처 등 입력으로 구분한다. 키와 만료되는 영상 URL은 저장하지 않는다. 영상 생성 직전에 식별자가 빈 기록을 쓰고 응답 즉시 ID를 넣어 같은 폴더에서 원자적으로 교체한다.
3. ID가 있으면 Fish 합성·Jev 선택·영상 생성을 반복하지 않고 해당 영상을 조회한다. 보정 렌더도 그 단계의 ID로 재개한다. 후처리와 관문은 다시 실행한다. `--telegram`까지 반복하면 다시 전송하므로 재전송을 원치 않으면 옵션을 뺀다.
4. ID가 비었거나 기록이 손상되면 자동 재요청을 막는다. HeyGen에서 접수 여부를 확인한다. 새로 결제할 작업은 다른 주제를 사용한다. ID를 받기 전의 음성 합성·복장 생성과 음성 전용 작업에는 이 영상 재개 규칙이 적용되지 않는다.
5. 새 상태 파일이 없는 기존 결과는 `job.json`의 ID와 설정, `sentences.json`의 원고·정규화 기록을 대조해 이어받는다. 옛 기록에는 모든 리듬 설정이 남지 않으므로 다른 버전을 만들려면 주제를 구분한다. 이미 다른 입력으로 덮어쓴 음성 파일을 복원하지는 않는다.

설정 주입을 막기 위해 Telegram 토큰에 제어문자·따옴표·역슬래시를 허용하지 않는다. 출력 이름에 경로 구분자·줄바꿈도 거절한다. 진입점 이름·도움말, 예외 진단 문구와 JSON 공백은 옛 인터프리터 출력과 다를 수 있다.

## 남긴 Python 경계

`skills/meta-avatar/scripts/` 아래 두 파일의 물리적 줄 수를 `wc -l`로 셌다. 실행 중 두 파일은 경로를 실행 인자로 받고 표준 입출력에는 숫자 JSON 배열이나 숫자만 쓴다. 임시 파일·ffmpeg·처리 순서·계산·판정은 Rust가 맡는다.

- `landmarks.py` 53줄. MediaPipe FaceLandmarker와 OpenCV의 디코딩·크기 변환·문자 그리기·JPEG 인코딩을 호출한다. 옛 시트의 글자와 픽셀을 보존하기 위해 같은 OpenCV 연산을 쓴다. 검사 범위·프레임 선택·좌표·색상·배치·입 주변 합성은 Rust가 결정한다.
- `syncnet.py` 28줄. LatentSync 환경의 PyTorch 검출기와 평가기를 불러와 오프셋·신뢰도를 반환한다. Rust가 영상을 자르고 검출 결과를 정렬하며 반올림과 보정량을 결정한다. 설치된 LatentSync 추론 명령 자체는 외부 도구로 유지한다.

## 0.4.0의 실행 폴더 보안 변경

외부에서 받은 폴더 안에서 실행해도 그 폴더의 설정이나 프로그램이 실행 과정에 끼어들지 않도록 다음 동작을 바꿨다.

- 상대 경로로 지정한 영상과 출력 파일은 호출 위치에서 절대 경로로 변환한다. ffmpeg·ffprobe·mlx_whisper·curl과 uv는 설치된 스킬 폴더에서 실행한다. 두 curl 호출 모두 첫 옵션으로 `-q`를 사용한다.
- uv는 `--no-project --no-config --no-env-file --isolated`로 실행한다. Python 3.12와 MediaPipe 1.5.0, NumPy 2.5.5, opencv-python-headless 5.1.0.95를 사용한다. 캐시와 패키지 미러 환경변수는 유지한다.
- 기존 SyncNet 보조 명령은 기본값으로 현재 폴더의 `eval/`과 PATH의 Python을 사용했다. 이제 `config.json`의 `latentsync.dir` 아래에서 `repo`와 `pyenv/bin/python`(Windows는 `pyenv/Scripts/python.exe`)을 찾는다. 기본 설치 폴더는 `~/.local/share/latentsync-src`다. 직접 지정하는 `--repo`와 `--python`은 신뢰하는 설치 위치의 절대 경로여야 한다. 보조 명령은 필수 파일이 없으면 누락 경로를 알리고 종료한다. 영상 제작 중 측정 실패 시에는 기존처럼 기본 2프레임을 쓴다.
- SyncNet과 LatentSync는 Python의 `-I`로 실행하고 설치된 모델 저장소 경로를 명시한다. 상대 `env_file`과 `latentsync.dir`은 사용자 설정 폴더 기준이다. 플러그인과 설정 폴더를 환경변수로 바꿀 때는 절대 경로를 쓴다.
- Bash 실행기와 Rust 자식 프로세스는 PATH의 상대 경로와 호출 폴더를 제외한다. Git Bash는 현재 폴더 자동 검색을 억제하고, Windows용 Rust 코드는 외부 도구의 `.exe`를 직접 실행한다. 명령 프롬프트나 배치 파일을 거치지 않는다.

`cli/tests/isolation.rs`와 `cli/tests/pipeline.rs`는 호출 폴더에 둔 실행 파일·Python 모듈·curl 설정의 표식이 생성되지 않는지 확인한다. `tests/vision.sh`는 같은 조건에서 실제 모델로 상대 경로 입출력을 검사한다.

## 배포와 실행

`bin/meta-avatar`는 `plugin.json`의 버전과 실행 환경으로 `${XDG_CACHE_HOME:-$HOME/.cache}/meta-avatar/bin/<버전>/<대상>/`을 찾는다. 캐시가 비어 있으면 `hjsh200219/meta-avatar`의 `v<버전>` 릴리스에서 아래 압축 파일 하나와 `SHA256SUMS`를 HTTPS로 받는다.

- macOS 11 이상 Apple Silicon — `meta-avatar-aarch64-apple-darwin.tar.gz`
- macOS 11 이상 Intel — `meta-avatar-x86_64-apple-darwin.tar.gz`
- Linux x64 — `meta-avatar-x86_64-unknown-linux-gnu.tar.gz` (Ubuntu 22.04에서 빌드)
- Windows x64 Git Bash — `meta-avatar-x86_64-pc-windows-msvc.zip` (CRT 정적 링크)

압축 파일을 받지 못하면 설치된 Cargo로 `cli/`에서 `cargo build --release --locked`를 실행한다. Cargo도 없으면 설치 방법을 안내한다. 압축 파일을 받은 뒤 체크섬이 누락·중복되거나 검증에 실패하면 그대로 중단한다. 검증한 파일에서 실행 파일 하나만 꺼내 캐시에 옮긴다. 인물과 제스처 등 데이터는 실행 시 `META_AVATAR_ROOT`에서 읽는다.

`test.yml`은 PR과 main 변경을 검사한다. `release.yml`은 버전 태그가 플러그인과 일치할 때 네 대상의 검사·빌드를 거쳐 압축 파일 네 개와 체크섬 목록을 게시한다. `versions_agree`가 Cargo, 플러그인, 마켓플레이스 항목의 버전을 대조한다. 같은 버전의 로컬 소스만 바꾸면 캐시를 다시 쓰므로 개발 중에는 `cli/`에서 `cargo run --locked -- --help`로 현재 소스를 확인한다.

## 재현

기본 시험은 Rust 빌드 환경만 사용한다. Git 이력, Python·NumPy, Node, ffmpeg 등이 필요한 시험은 `#[ignore]`에 사유를 적어 분리했다. 각 명령 묶음은 저장소 루트에서 시작한다.

```bash
cd cli
cargo test --locked
cargo clippy --locked --all-targets -- -D warnings
cargo fmt --check
cargo build --locked
```

차등 시험은 macOS 또는 Linux에서 기준 커밋을 포함한 Git 이력, Node, ffmpeg·ffprobe, curl, Bash, uv를 준비한 뒤 실행한다. Python 3.12 임시 환경에 NumPy를 설치하며 마지막에 환경을 정리한다. 통신 시험은 루프백 서버에만 요청한다.

```bash
cd cli
(
  set -eu
  work=$(mktemp -d)
  trap 'rm -rf "$work"' EXIT
  git cat-file -e '1012242f6c0539f4412c6d966c0ad887ed261c22^{commit}'
  uv venv --python 3.12 "$work/venv"
  uv pip install --python "$work/venv/bin/python" numpy
  PATH="$work/venv/bin:$PATH" cargo test --locked -- --ignored
)
```

실행기 시험은 OpenSSL과 curl, tar, zip·unzip으로 로컬 HTTPS 릴리스를 구성한다. 영상 비교에는 jq와 uv가 관리하는 실제 MediaPipe 환경이 필요하다.

```bash
actionlint
shellcheck bin/meta-avatar tests/*.sh
bash tests/launcher.sh
bash tests/vision.sh
claude plugin validate .
```

macOS arm64에서 실행했다. Windows x64는 Zig로 네이티브 의존성을 교차 컴파일해 `cargo check --target x86_64-pc-windows-msvc`까지 확인했다. Windows·Linux·Intel Mac에서의 실제 실행은 미실행이다. 실제 SyncNet·LatentSync 가중치가 없어 모델 호출은 대역으로 검사했다. Apple Silicon용 받아쓰기와 로컬 추론 환경의 기존 플랫폼 제약은 그대로다.
