// 옛 Python 모듈의 monkeypatch와 외부 프로세스 관찰에 필요한 시험 어댑터.
// 실제 실행 파일은 임시 폴더에서만 만들고 유지하지 않는다.
pub const DRIVER: &str = r####""""옛 실행기를 복원해 로컬 대역으로 연결하는 차등 시험 전용 어댑터."""
import importlib.util
import json
import os
from pathlib import Path
import subprocess
import sys
import urllib.parse
import urllib.request


def log(name, value):
    with open(os.environ['PIPELINE_LOG'], 'a', encoding='utf-8') as stream:
        stream.write(json.dumps([name, value], ensure_ascii=False) + '\n')


def helper(args):
    log('helper', args)
    mode = args[1]
    gate = os.environ.get('PIPELINE_GATE', 'good')
    if args[0] == 'splice-mouth':
        if mode == 'apertures':
            print(json.dumps([0.004 if gate == 'closed' else 0.04] * len(json.loads(args[3]))))
        else:
            Path(args[3]).write_bytes(Path(args[1]).read_bytes())
            print(json.dumps({'windows_used': len(json.loads(args[4])), 'frames_blended': 9}))
        return 0
    if gate == 'missing':
        return 1
    if mode == 'check':
        counter = Path(os.environ['PIPELINE_CHECK_COUNT'])
        count = int(counter.read_text()) + 1 if counter.exists() else 1
        counter.write_text(str(count))
        good = gate != 'bad' and not (gate == 'first_bad' and count == 1)
        print(json.dumps([{'detect': 1.0 if good else 0.5, 'ratio': 1.2,
                           'corr': 0.5, 'pass': good,
                           'reason': '' if good else '정면 얼굴 부족', 'warn': '',
                           'range': list(map(float, segment.split('-')))}
                          for segment in args[3:]], ensure_ascii=False))
    elif mode == 'face':
        print(json.dumps({'face': True, 'reason': ''}))
    elif mode == 'sheet':
        if gate == 'sheet_missing':
            return 1
        Path(args[3]).write_bytes(b'fixture-sheet')
        print(json.dumps({'pause_closed': 0, 'pause_total': 0,
                          'bilabial_closed': 1, 'bilabial_total': 1,
                          'text': '쉼 닫힘 0/0 · ㅁ·ㅂ·ㅍ 닫힘 1/1', 'cells': []}, ensure_ascii=False))
    else:
        raise AssertionError(args)
    return 0


def run_old():
    source = Path(sys.argv[2])
    sys.path.insert(0, str(source.parent))
    spec = importlib.util.spec_from_file_location('legacy_avatar', source)
    avatar = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(avatar)
    real_open = urllib.request.urlopen

    def local_open(request, *args, **kwargs):
        url = request.full_url if hasattr(request, 'full_url') else request
        parsed = urllib.parse.urlsplit(url)
        local = os.environ['META_AVATAR_TEST_SERVER'] + parsed.path
        if parsed.query:
            local += '?' + parsed.query
        if hasattr(request, 'full_url'):
            request = urllib.request.Request(local, data=request.data,
                                             headers=dict(request.header_items()),
                                             method=request.get_method())
        else:
            request = local
        return real_open(request, *args, **kwargs)

    def retrieve(url, filename, *args, **kwargs):
        with local_open(url) as response:
            Path(filename).write_bytes(response.read())
        return str(filename), None

    def lipsync(mode, *args):
        result = subprocess.run([os.environ['META_AVATAR_TEST_HELPER'],
                                 'lipsync-check', mode, *map(str, args)],
                                capture_output=True, text=True)
        if result.returncode:
            print(f"[립싱크] 실행 실패(코드 {result.returncode}): {result.stderr.strip()[-400:]}", file=sys.stderr)
            return None
        return result.stdout

    urllib.request.urlopen = local_open
    urllib.request.urlretrieve = retrieve
    avatar.lipsync = lipsync
    sys.argv = [str(source), *sys.argv[3:]]
    return avatar.main()


def run_tool(name, args):
    if name == 'mlx_whisper':
        log(name, args)
        output = Path(args[args.index('--output-dir') + 1])
        output.mkdir(parents=True, exist_ok=True)
        stem = args[args.index('--output-name') + 1]
        fmt = args[args.index('--output-format') + 1]
        if fmt == 'json':
            (output / (stem + '.json')).write_text(json.dumps({'segments': [{'words': [
                {'word': '반가워요', 'start': 0.3, 'end': 1.0},
                {'word': '모두', 'start': 1.1, 'end': 1.6}]}]}))
        else:
            (output / (stem + '.txt')).write_text('반가워요.')
        return 0
    if name == 'curl':
        # 업로드 대역 역시 로컬 서버만 사용한다. 토큰이나 실제 키를 읽지 않는다.
        url = os.environ['META_AVATAR_TEST_SERVER'] + '/v3/assets'
        request = urllib.request.Request(url, data=b'fixture-upload', method='POST')
        with urllib.request.urlopen(request, timeout=5) as response:
            sys.stdout.buffer.write(response.read())
        return 0
    raise AssertionError(name)


if __name__ == '__main__':
    if sys.argv[1] == 'old':
        sys.exit(run_old())
    if sys.argv[1] == 'helper':
        sys.exit(helper(sys.argv[2:]))
    sys.exit(run_tool(sys.argv[1], sys.argv[2:]))
"####;
