#!/bin/bash
# Bash 실행기와 같은 셸에서 로컬 HTTPS, 캐시와 소스 빌드를 시험한다.
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd -P)
test -x "$root/bin/meta-avatar" || { echo "bin/meta-avatar 실행 파일이 없습니다." >&2; exit 1; }
tmp=$(mktemp -d "${TMPDIR:-/tmp}/launcher.XXXXXXXX")
cleanup_launcher_test() {
    if [[ -n ${server:-} ]]; then kill "$server" 2>/dev/null || true; wait "$server" 2>/dev/null || true; fi
    rm -rf "$tmp"
}
trap cleanup_launcher_test EXIT
export HOME="$tmp/home folder" XDG_CACHE_HOME="$tmp/test cache"
plugin="$tmp/plugin dir"
mkdir -p "$plugin/bin" "$plugin/.claude-plugin" "$plugin/cli" "$HOME" "$tmp/tools" "$tmp/site"
cp "$root/bin/meta-avatar" "$plugin/bin"
touch "$plugin/cli/Cargo.toml" "$plugin/cli/Cargo.lock"
mkdir -p "$plugin/cli/src"
ln -s "plugin dir/bin/meta-avatar" "$tmp/relative link"
ln -s "$tmp/relative link" "$tmp/entry"
launcher="$tmp/entry"
printf '{"name":"meta-avatar","version":"9.8.7"}\n' > "$plugin/.claude-plugin/plugin.json"
REAL_CURL=$(command -v curl)
export REAL_CURL SITE="$tmp/site" LOG="$tmp/log"
cd "$tmp/site"
openssl req -new -x509 -newkey rsa:2048 -nodes -keyout "$tmp/key" -out "$tmp/cert" -days 1 \
    -subj /CN=localhost -addext 'subjectAltName=DNS:localhost' >/dev/null 2>&1
export PORT=$((22000 + RANDOM))
openssl s_server -accept "127.0.0.1:$PORT" -key "$tmp/key" -cert "$tmp/cert" -WWW -quiet >"$tmp/tls.log" 2>&1 &
server=$!
sleep 1
kill -0 "$server"
cd "$tmp"
cat > tools/curl <<'CURL'
#!/bin/bash
set -eu
echo "curl $*" >>"$LOG"
[[ "$*" == *"--proto =https"* && "$*" == *"--proto-redir =https"* ]] || exit 90
args=()
for arg in "$@"; do
    case "$arg" in
        https://github.com/hjsh200219/meta-avatar/releases/download/v9.8.[78]/*) arg="https://localhost:$PORT/${arg##*/}";;
        http*://*) exit 91;;
    esac
    args+=("$arg")
done
[[ -z ${OFFLINE:-} ]] || exit 7
exec "$REAL_CURL" -q --noproxy '*' --cacert "$SITE/../cert" "${args[@]}"
CURL
cat > tools/cargo <<'CARGO'
#!/bin/bash
set -eu
echo cargo >>"$LOG"
[[ "$*" == *"build --release --locked"* && -n "$CARGO_TARGET_DIR" && -f Cargo.toml ]]
[[ -z ${FAIL_BUILD:-} ]] || exit 101
mkdir -p "$CARGO_TARGET_DIR/release"
cp "$SITE/meta-avatar" "$CARGO_TARGET_DIR/release/meta-avatar"
cp "$SITE/meta-avatar.exe" "$CARGO_TARGET_DIR/release/meta-avatar.exe"
CARGO
cat > tools/uname <<'UNAME'
#!/bin/bash
if [[ "$1" == -s ]]; then echo "${TEST_OS:-Linux}"; else echo "${TEST_ARCH:-x86_64}"; fi
UNAME
cat > tools/cygpath <<'CYGPATH'
#!/bin/bash
[[ $1 == -m && -f "$2/.claude-plugin/plugin.json" ]] || exit 1
echo "$2"
echo converted >>"$SITE/../paths"
CYGPATH
cat > site/meta-avatar <<'APP'
#!/bin/bash
[[ "$1" == tts-normalize && "$2" == '한글 인자' && -f "$META_AVATAR_ROOT/.claude-plugin/plugin.json" ]] || exit 19
echo OK
exit "${STATUS:-0}"
APP
chmod +x tools/* site/meta-avatar
cp site/meta-avatar site/meta-avatar.exe
export PATH="$tmp/tools:$PATH"
(cd site
 for target in x86_64-unknown-linux-gnu aarch64-apple-darwin x86_64-apple-darwin; do
    tar -czf "meta-avatar-$target.tar.gz" meta-avatar
 done
 zip -q meta-avatar-x86_64-pc-windows-msvc.zip meta-avatar.exe
 if command -v sha256sum >/dev/null; then sha256sum -- *.tar.gz *.zip; else shasum -a 256 -- *.tar.gz *.zip; fi > SHA256SUMS)
run_launcher(){
    local rc=0
    "$launcher" tts-normalize '한글 인자' >out 2>err || rc=$?
    if [[ "$rc" != "$1" ]]; then cat err >&2; echo "기대 $1 실제 $rc" >&2; exit 1; fi
    if [[ "$rc" == 1 ]]; then [[ ! -s out ]]; else [[ $(cat out) == OK ]]; fi
}
# Rust 설치가 없는 환경에서도 실제 HTTPS 다운로드와 압축 해제가 성공해야 한다.
mkdir no-cargo
for tool in bash dirname readlink sed uname mkdir mktemp rm cat curl awk cp chmod mv tar gzip unzip cygpath; do
    ln -s "$(command -v "$tool")" "no-cargo/$tool"
done
[[ -x "$tmp/no-cargo/gzip" && ! -e "$tmp/no-cargo/cargo" ]]
for tool in sha256sum shasum; do
    if command -v "$tool" >/dev/null; then ln -s "$(command -v "$tool")" "no-cargo/$tool"; fi
done
cat >./uname <<'LOCAL'
#!/bin/bash
echo local > "$SITE/../local.marker"
exit 90
LOCAL
chmod +x uname
PATH=".:$tmp/no-cargo" run_launcher 0
[[ ! -e local.marker ]]
[[ $(wc -l <log) -eq 2 && $(grep -c 'v9.8.7' log) == 2 ]]
STATUS=7 OFFLINE=1 run_launcher 7
[[ $(wc -l <log) -eq 2 ]]
TEST_OS=Darwin TEST_ARCH=arm64 run_launcher 0
TEST_OS=Darwin TEST_ARCH=x86_64 run_launcher 0
TEST_OS=MINGW64_NT-10.0 run_launcher 0
[[ $(wc -l <log) -eq 8 ]]
grep -q converted paths
for asset in site/*.tar.gz site/*.zip; do
    grep -Fq "/v9.8.7/${asset##*/}" log
done
printf '{"version":"9.8.8"}\n' >"$plugin/.claude-plugin/plugin.json"
run_launcher 0
[[ $(grep -c 'v9.8.8' log) == 2 ]]
printf '{"version":"9.8.7"}\n' >"$plugin/.claude-plugin/plugin.json"
rm -rf "$XDG_CACHE_HOME"
cp site/SHA256SUMS original
rm site/SHA256SUMS
run_launcher 1
grep -q SHA256 err
cp original site/SHA256SUMS
cat original >>site/SHA256SUMS
run_launcher 1
grep -q SHA256 err
grep -v 'linux-gnu' original >site/SHA256SUMS
run_launcher 1
grep -q SHA256 err
cp original site/SHA256SUMS
awk '{print toupper($1), $2}' original >site/SHA256SUMS
PATH="$tmp/no-cargo" run_launcher 0
rm -rf "$XDG_CACHE_HOME"
cp original site/SHA256SUMS
echo modified >> site/meta-avatar-x86_64-unknown-linux-gnu.tar.gz
run_launcher 1
grep -q SHA256 err
if grep -q cargo log; then echo '검증 실패 뒤 cargo가 실행됐습니다.' >&2; exit 1; fi
OFFLINE=1 run_launcher 0
[[ $(grep -c cargo log) == 1 ]]
OFFLINE=1 run_launcher 0
[[ $(grep -c cargo log) == 1 ]]
rm -rf "$XDG_CACHE_HOME"
PATH="$tmp/no-cargo" OFFLINE=1 run_launcher 1
grep -q 'rustup.rs' err
FAIL_BUILD=1 OFFLINE=1 run_launcher 1
grep -q 'rustup.rs' err
OFFLINE=1 TEST_OS=MSYS_NT-10.0 run_launcher 0
[[ -z $(find "$XDG_CACHE_HOME" -name '.install.*' -print -quit) ]]
unset XDG_CACHE_HOME
mkdir -p "$HOME/.cargo/bin"
mv tools/cargo "$HOME/.cargo/bin/cargo"
(
    cd "$HOME/.cargo/bin"
    PATH="$tmp/no-cargo" OFFLINE=1 run_launcher 1
    grep -q 'rustup.rs' err
)
PATH="$tmp/no-cargo" OFFLINE=1 "$launcher" tts-normalize '한글 인자' >first 2>first.err &
first_pid=$!
PATH="$tmp/no-cargo" OFFLINE=1 "$launcher" tts-normalize '한글 인자' >second 2>second.err &
second_pid=$!
wait "$first_pid"
wait "$second_pid"
[[ $(cat first) == OK && $(cat second) == OK ]]
[[ -x "$HOME/.cache/meta-avatar/bin/9.8.7/x86_64-unknown-linux-gnu/meta-avatar" ]]
[[ -z $(find "$HOME/.cache" -name '.install.*' -print -quit) ]]
echo '실행기 통과 — 네 대상 HTTPS, 버전 캐시, 종료 코드, 변조 거절, 오프라인 빌드, 동시 실행, 설치 안내'
