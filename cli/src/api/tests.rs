use super::*;
use std::process::Command;
use std::{
    io::{Read, Write},
    net::TcpListener,
    sync::{Arc, Mutex},
};

fn server(
    replies: Vec<(u16, Vec<u8>)>,
) -> (String, Arc<Mutex<Vec<Value>>>, std::thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let requests = Arc::new(Mutex::new(Vec::new()));
    let copy = requests.clone();
    let task = std::thread::spawn(move || {
        for (status, body) in replies {
            let (mut socket, _) = listener.accept().unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            let mut data = Vec::new();
            let mut byte = [0u8; 1];
            while !data.ends_with(b"\r\n\r\n") {
                socket.read_exact(&mut byte).unwrap();
                data.push(byte[0]);
            }
            let headers = String::from_utf8(data).unwrap();
            let len = headers
                .lines()
                .find_map(|line| {
                    line.to_ascii_lowercase()
                        .strip_prefix("content-length:")
                        .map(|v| v.trim().parse::<usize>().unwrap())
                })
                .unwrap_or(0);
            let mut input = vec![0; len];
            socket.read_exact(&mut input).unwrap();
            copy.lock()
                .unwrap()
                .push(json!({"headers":headers,"body":String::from_utf8_lossy(&input)}));
            write!(
                socket,
                "HTTP/1.1 {status} Test\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            )
            .unwrap();
            socket.write_all(&body).unwrap();
        }
    });
    (url, requests, task)
}

#[test]
fn jev_retries_only_transient_status() {
    let (url, requests, task) = server(vec![
        (429, b"busy".to_vec()),
        (529, b"busy".to_vec()),
        (
            200,
            br#"{"answers":{"x":{"type":"choice","choice":"a","confidence":0.8}}}"#.to_vec(),
        ),
    ]);
    let result = ask_at(
        &url,
        &json!({"원고":"문장"}),
        &json!({"x":{"type":"choice"}}),
        "jev-latest",
        Duration::from_secs(2),
        "test-key",
        None,
        &mut |_| {},
    )
    .unwrap();
    assert_eq!(result["x"]["choice"], "a");
    task.join().unwrap();
    assert_eq!(requests.lock().unwrap().len(), 3);
}
#[test]
fn jev_waf_defangs_only_state() {
    let (url, requests, task) = server(vec![
        (403, b" <html>WAF".to_vec()),
        (200, br#"{"answers":{}}"#.to_vec()),
    ]);
    ask_at(
        &url,
        &json!({"s":"/etc/hosts ${x}"}),
        &json!({"x":{"instructions":"/keep"}}),
        "jev-latest",
        Duration::from_secs(2),
        "test-key",
        Some(&json!({"img":{"data_base64":"a/b"}})),
        &mut |_| {},
    )
    .unwrap();
    task.join().unwrap();
    let requests = requests.lock().unwrap();
    let second: Value = serde_json::from_str(requests[1]["body"].as_str().unwrap()).unwrap();
    assert_eq!(second["state"]["s"], "∕etc∕hosts $ {x}");
    assert_eq!(second["assets"]["img"]["data_base64"], "a/b");
    assert_eq!(second["questions"]["x"]["instructions"], "/keep");
    assert!(
        requests[0]["headers"]
            .as_str()
            .unwrap()
            .to_lowercase()
            .contains("typesafe-danger-zone-images: true")
    );
}
#[test]
fn jev_schema_error_not_retried_and_key_redacted() {
    let (url, _, task) = server(vec![(422, b"bad test-key-value".to_vec())]);
    let error = ask_at(
        &url,
        &json!("s"),
        &json!({"q":{}}),
        "jev-latest",
        Duration::from_secs(2),
        "test-key-value",
        None,
        &mut |_| panic!("no retry"),
    )
    .unwrap_err();
    task.join().unwrap();
    assert!(!error.to_string().contains("test-key-value"));
    assert!(error.to_string().contains("422"));
}
#[test]
fn invalid_key_never_enters_header() {
    assert!(valid_key("secret\nvalue").is_err());
    assert!(valid_key("한글").is_err());
    assert_eq!(valid_key(" test-key ").unwrap(), "test-key");
}
#[test]
fn fish_rejects_small_without_writing() {
    let (url, _, task) = server(vec![(200, vec![0; 1999])]);
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("x.mp3");
    assert!(fish_at(&url, "test-key", "voice", "문장", &out, "s2.1-pro").is_err());
    task.join().unwrap();
    assert!(!out.exists());
}
#[test]
fn fish_request_and_heygen_error() {
    let (url, requests, task) = server(vec![(200, vec![7; 2000])]);
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("x.mp3");
    fish_at(&url, "test-key", "voice", "문장", &out, "s3-pro").unwrap();
    task.join().unwrap();
    assert_eq!(std::fs::read(out).unwrap().len(), 2000);
    let requests = requests.lock().unwrap();
    let body: Value = serde_json::from_str(requests[0]["body"].as_str().unwrap()).unwrap();
    assert_eq!(
        body,
        json!({"text":"문장","reference_id":"voice","format":"mp3","prosody":{"speed":1.0}})
    );
    let headers = requests[0]["headers"].as_str().unwrap().to_lowercase();
    assert!(headers.contains("authorization: bearer test-key"));
    assert!(headers.contains("model: s3-pro"));
    let (url, _, task) = server(vec![(500, b"failure".to_vec())]);
    assert!(
        heygen_at(
            &url,
            "test-key",
            "POST",
            "/v3/videos",
            Some(&json!({"type":"avatar"}))
        )
        .unwrap_err()
        .to_string()
        .contains("HeyGen POST /v3/videos 500: failure")
    );
    task.join().unwrap();
}

#[test]
#[ignore = "기준 커밋과 Python 필요"]
fn jev_timeout_retries_and_preserves_backoff() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let task = std::thread::spawn(move || {
        for _ in 0..6 {
            let (socket, _) = listener.accept().unwrap();
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(120));
                drop(socket);
            });
        }
    });
    let output=Command::new("python3").args(["-B","-c",r#"
import json,subprocess,sys
from types import SimpleNamespace
src=subprocess.check_output(['git','show','1012242f6c0539f4412c6d966c0ad887ed261c22:skills/meta-avatar/scripts/jev.py'])
env={}
exec(compile(src, 'jev.py','exec'),env)
waits=[]
env.update(API_URL=sys.argv[1],time=SimpleNamespace(sleep=waits.append))
try: env['ask']('s',{'q':{}},timeout_s=.03,api_key='test-key')
except env['JevError']: pass
print(json.dumps(waits))
"#,&url]).output().unwrap();
    assert!(output.status.success());
    let old: Vec<f64> = serde_json::from_slice(&output.stdout).unwrap();
    let mut waits = Vec::new();
    assert!(
        ask_at(
            &url,
            &json!("s"),
            &json!({"q":{}}),
            MODEL,
            Duration::from_millis(30),
            "test-key",
            None,
            &mut |d| waits.push(d.as_secs_f64())
        )
        .is_err()
    );
    task.join().unwrap();
    assert_eq!(waits, vec![1.5, 3.0]);
    assert_eq!(old, waits);
}

#[test]
#[ignore = "기준 커밋과 Python 필요"]
fn differential_python_requests() {
    let dir = tempfile::tempdir().unwrap();
    for name in ["jev.py", "meta_avatar.py"] {
        let output = Command::new("git")
            .args([
                "show",
                &format!(
                    "1012242f6c0539f4412c6d966c0ad887ed261c22:skills/meta-avatar/scripts/{name}"
                ),
            ])
            .output()
            .unwrap();
        assert!(output.status.success());
        fs::write(dir.path().join(name), output.stdout).unwrap();
    }
    // 6 contracts, each old/new request pair is observed on a real loopback socket.
    for case in ["fish", "heygen", "retry", "waf", "schema", "images"] {
        let replies = match case {
            "fish" => vec![(200, vec![7; 2000])],
            "retry" => vec![
                (429, b"busy".to_vec()),
                (529, b"busy".to_vec()),
                (
                    200,
                    br#"{"answers":{"q":{"type":"noul","noul":0.7}}}"#.to_vec(),
                ),
            ],
            "waf" => vec![
                (403, b"<html>blocked".to_vec()),
                (200, br#"{"answers":{}}"#.to_vec()),
            ],
            "schema" => vec![(422, b"schema".to_vec())],
            _ => vec![(
                200,
                br#"{"answers":{},"data":{"video_id":"fake-video"}}"#.to_vec(),
            )],
        };
        let (old_url, old_requests, old_task) = server(replies.clone());
        let output=Command::new("python3").arg("-B").arg("-c").arg(r#"
import json,sys,urllib.request
sys.path.insert(0,sys.argv[1])
import jev,meta_avatar as m
base,case,out=sys.argv[2:]
original=urllib.request.urlopen
def local(req,*a,**kw):
    assert isinstance(req,urllib.request.Request)
    req.full_url=base+urllib.request.urlparse(req.full_url).path if hasattr(urllib.request,'urlparse') else base+'/'+req.full_url.split('/',3)[3]
    return original(req,*a,**kw)
urllib.request.urlopen=local
jev.API_URL=base+'/v1/systemone'
jev.time.sleep=lambda _:None
try:
    if case=='fish':m.fish_tts('test-key','voice','문장',out,'s3-pro')
    elif case=='heygen':m.heygen('test-key','POST','/v3/videos',{'type':'avatar','title':'문장'})
    else:jev.ask({'s':'/etc/hosts ${x}'},{'q':{'type':'noul'}},api_key='test-key',assets={'image':{'data_base64':'a/b'}} if case=='images' else None)
except jev.JevError:pass
"#).arg(dir.path()).arg(&old_url).arg(case).arg(dir.path().join("old.mp3")).output().unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        old_task.join().unwrap();
        let (new_url, new_requests, new_task) = server(replies);
        match case {
            "fish" => fish_at(
                &format!("{new_url}/v1/tts"),
                "test-key",
                "voice",
                "문장",
                &dir.path().join("new.mp3"),
                "s3-pro",
            )
            .unwrap(),
            "heygen" => {
                heygen_at(
                    &new_url,
                    "test-key",
                    "POST",
                    "/v3/videos",
                    Some(&json!({"type":"avatar","title":"문장"})),
                )
                .unwrap();
            }
            _ => {
                let assets = json!({"image":{"data_base64":"a/b"}});
                let result = ask_at(
                    &format!("{new_url}/v1/systemone"),
                    &json!({"s":"/etc/hosts ${x}"}),
                    &json!({"q":{"type":"noul"}}),
                    MODEL,
                    Duration::from_secs(60),
                    "test-key",
                    (case == "images").then_some(&assets),
                    &mut |_| {},
                );
                if case == "schema" {
                    assert!(result.is_err())
                } else {
                    result.unwrap();
                }
            }
        };
        new_task.join().unwrap();
        let old = old_requests.lock().unwrap();
        let new = new_requests.lock().unwrap();
        assert_eq!(old.len(), new.len(), "{case} request count");
        for (old, new) in old.iter().zip(new.iter()) {
            assert_eq!(
                old["headers"].as_str().unwrap().lines().next(),
                new["headers"].as_str().unwrap().lines().next(),
                "{case} URL/method"
            );
            let canonical = |value: &Value| {
                let mut map = std::collections::BTreeMap::new();
                for line in value["headers"].as_str().unwrap().lines().skip(1) {
                    if let Some((k, v)) = line.split_once(':') {
                        let k = k.to_lowercase();
                        if [
                            "authorization",
                            "content-type",
                            "model",
                            "x-api-key",
                            "typesafe-danger-zone-images",
                        ]
                        .contains(&k.as_str())
                            || (k == "user-agent" && case != "fish" && case != "heygen")
                        {
                            map.insert(k, v.trim().to_owned());
                        }
                    }
                }
                map
            };
            assert_eq!(canonical(old), canonical(new), "{case} headers");
            assert_eq!(
                serde_json::from_str::<Value>(old["body"].as_str().unwrap()).unwrap(),
                serde_json::from_str::<Value>(new["body"].as_str().unwrap()).unwrap(),
                "{case} body"
            );
        }
    }
}

#[test]
#[ignore = "기준 커밋, Python, curl 필요"]
fn differential_multipart_upload_and_telegram() {
    let dir = tempfile::tempdir().unwrap();
    let script = dir.path().join("meta_avatar.py");
    let output = Command::new("git")
        .args([
            "show",
            "1012242f6c0539f4412c6d966c0ad887ed261c22:skills/meta-avatar/scripts/meta_avatar.py",
        ])
        .output()
        .unwrap();
    assert!(output.status.success());
    fs::write(script, output.stdout).unwrap();
    let file = dir.path().join("sample.mp3");
    fs::write(&file, b"fake media bytes").unwrap();
    for case in ["upload", "photo", "video"] {
        let response = if case == "upload" {
            br#"{"data":{"asset_id":"fake-asset"}}"#.to_vec()
        } else {
            br#"{"ok":true,"result":{"message_id":123}}"#.to_vec()
        };
        let (old_url, old_requests, old_task) = server(vec![(200, response.clone())]);
        let output=Command::new("python3").args(["-B","-c",r#"
import sys,subprocess,urllib.parse
sys.path.insert(0,sys.argv[1]);import meta_avatar as m
base,case,file=sys.argv[2:];original=subprocess.run
def run(args,*a,**kw):
    args=list(args)
    if args[0]=='curl':
        if '-K' in args:
            p=args[args.index('-K')+1];s=open(p).read();start=s.index('https://');end=s.index('"',start);url=s[start:end];s=s[:start]+base+urllib.parse.urlsplit(url).path+s[end:];open(p,'w').write(s)
        else:args[-1]=base+urllib.parse.urlsplit(args[-1]).path
    return original(args,*a,**kw)
subprocess.run=run
if case=='upload':m.heygen_upload('test-key',file)
elif case=='photo':m.telegram_send('test-token','123','sendPhoto','photo',file,'image/jpeg','설명 @literal')
else:m.telegram_send('test-token','123','sendVideo','video',file,'video/mp4','설명 @literal',('-F','width=1080','-F','height=1920','-F','supports_streaming=true'))
"#]).arg(dir.path()).arg(&old_url).arg(case).arg(&file).output().unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        old_task.join().unwrap();
        let (new_url, new_requests, new_task) = server(vec![(200, response)]);
        // Explicit internal transport functions avoid process-wide environment changes in parallel tests.
        if case == "upload" {
            assert_eq!(
                upload_at(&format!("{new_url}/v3/assets"), "test-key", &file).unwrap(),
                "fake-asset"
            );
        } else {
            let (method, field, mime) = if case == "photo" {
                ("sendPhoto", "photo", "image/jpeg")
            } else {
                ("sendVideo", "video", "video/mp4")
            };
            let extra = if case == "video" {
                vec![
                    "-F".into(),
                    "width=1080".into(),
                    "-F".into(),
                    "height=1920".into(),
                    "-F".into(),
                    "supports_streaming=true".into(),
                ]
            } else {
                vec![]
            };
            assert_eq!(
                telegram_send_at(
                    &format!("{new_url}/bottest-token/{method}"),
                    "test-token",
                    "123",
                    method,
                    field,
                    &file,
                    mime,
                    "설명 @literal",
                    &extra
                )
                .unwrap(),
                123
            );
        }
        new_task.join().unwrap();
        let old = old_requests.lock().unwrap();
        let new = new_requests.lock().unwrap();
        assert_eq!(
            old[0]["headers"].as_str().unwrap().lines().next(),
            new[0]["headers"].as_str().unwrap().lines().next()
        );
        let normalize = |v: &Value| {
            let body = v["body"].as_str().unwrap();
            let boundary = body.lines().next().unwrap().trim_end();
            body.replace(boundary, "--BOUNDARY")
        };
        assert_eq!(
            normalize(&old[0]),
            normalize(&new[0]),
            "{case} multipart fields"
        );
    }
}

#[test]
fn timeout_is_socket_inactivity_not_total_download_time() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let task = std::thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        let mut input = [0u8; 4096];
        let _ = socket.read(&mut input);
        let _ =
            socket.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 8\r\nConnection: close\r\n\r\n");
        for _ in 0..8 {
            std::thread::sleep(Duration::from_millis(100));
            let _ = socket.write_all(b"a");
        }
    });
    let result = request(&url, "GET", &[], None, Duration::from_millis(500));
    task.join().unwrap();
    assert_eq!(result.unwrap().1, b"aaaaaaaa");
}
