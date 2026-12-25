#!/bin/bash
# 두 실행기에 같은 합성 영상을 주고 모델·코덱 결과와 인자 배열을 비교한다.
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd -P)
tmp=$(mktemp -d "${TMPDIR:-/tmp}/avatar.XXXXXXXX")
tmp=$(cd "$tmp" && pwd -P)
trap 'rm -rf "$tmp"' EXIT
mkdir -p "$tmp/old/args" "$tmp/new/args" "$tmp/tools"
for name in lipsync_check splice_mouth; do
    git -C "$root" show "1012242f6c0539f4412c6d966c0ad887ed261c22:skills/meta-avatar/scripts/$name.py" >"$tmp/$name.py"
done
cd "$tmp"
ffmpeg -v error -f lavfi -i color=red:s=64x64:r=25:d=2 -f lavfi -i anullsrc=r=44100:cl=mono \
    -t 2 -c:v libx264 -pix_fmt yuv420p original.mp4
ffmpeg -v error -f lavfi -i color=blue:s=64x64:r=25:d=1 -c:v libx264 -pix_fmt yuv420p relip.mp4
ffmpeg -v error -i original.mp4 -frames:v 1 red.png
for tool in ffmpeg ffprobe; do
    cat >"tools/$tool" <<WRAPPER
#!/bin/bash
file=\$(mktemp "\$ARG_DIR/$tool.XXXXXXXX")
printf '%s\\0' "\$@" >"\$file"
exec "$(command -v "$tool")" "\$@"
WRAPPER
    chmod +x "tools/$tool"
done
export TOOLS="$tmp/tools" PATH="$tmp/tools:$PATH"
for version in old new; do
    cd "$tmp/$version"
    export ARG_DIR="$PWD/args"
    if [[ $version == old ]]; then
        # uv가 인터프리터 폴더를 PATH 앞에 추가하므로 기록기를 다시 앞에 놓는다.
        uv_python=(uv run -q --no-project --no-config --no-env-file --isolated --python 3.12
            --with mediapipe==1.5.0 --with numpy==2.5.5 --with opencv-python-headless==5.1.0.95
            bash -c "export PATH=\"\$TOOLS:\$PATH\"; exec python -I \"\$@\"" old)
        lips=("${uv_python[@]}" ../lipsync_check.py)
        mouth=("${uv_python[@]}" ../splice_mouth.py)
    else
        printf 'invalid-key = 1\n' > uv.toml
        printf '[project]\nname="untrusted"\nversion="0.0.0"\n' > pyproject.toml
        printf 'invalid python version\n' > .python-version
        mkdir -p .venv/bin eval
        printf '#!/bin/sh\ntouch "%s/local.marker"\nexit 91\n' "$PWD" >python
        chmod +x python
        cp python .venv/bin/python
        printf 'from pathlib import Path\nPath(__file__).with_name("import.marker").touch()\n' >sitecustomize.py
        cp sitecustomize.py eval/__init__.py
        export PYTHONPATH="$PWD" PATH=".:$PATH"
        lips=("$root/bin/meta-avatar" lipsync-check)
        mouth=("$root/bin/meta-avatar" splice-mouth)
    fi
    {
        "${mouth[@]}" ../original.mp4 ../relip.mp4 result.mp4 '[[0.5,1.8]]'
        "${mouth[@]}" apertures ../original.mp4 '[[0.5,0.9]]'
        "${lips[@]}" check ../original.mp4 0-2
        "${lips[@]}" face ../red.png
        "${lips[@]}" sheet ../original.mp4 sheet.jpg b:0.5 p:1.2
        "${lips[@]}" check ../original.mp4 0.001-0.999999 1.0-2.0
    } | jq -cS . >results.jsonl
    [[ $(wc -l <results.jsonl) -eq 6 ]]
    [[ ! -e local.marker && ! -e import.marker && ! -e eval/import.marker ]]
    for file in args/*; do
        printf '%s ' "${file%.*}"
        # 상대 입력과 출력은 새 실행기가 절대 경로로 바꾼다.
        ORIGIN="$PWD/" perl -0pe 's/^\Q$ENV{ORIGIN}\E//' "$file" | shasum -a 256
    done | LC_ALL=C sort >calls
    [[ $(wc -l <calls) -eq 24 ]]
done
cd "$tmp"
for file in results.jsonl calls result.mp4 sheet.jpg; do
    cmp "old/$file" "new/$file"
done
echo '영상 명령 6개, ffmpeg·ffprobe 인자 24개, MP4·JPEG 바이트 일치'
