use std::fs;
use std::process::Command;
use std::time::Duration;

use rs_proxy_checker::check_proxy;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

const T: Duration = Duration::from_secs(5);

#[derive(Clone, Copy)]
enum Mode {
    Http,
    Socks4,
    Socks5,
}

async fn read_headers(s: &mut TcpStream) -> String {
    let mut buf = Vec::new();
    let mut b = [0u8; 1];
    while !buf.ends_with(b"\r\n\r\n") {
        if s.read(&mut b).await.unwrap_or(0) == 0 {
            break;
        }
        buf.push(b[0]);
    }
    String::from_utf8_lossy(&buf).into_owned()
}

async fn socks_handshake(s: &mut TcpStream, mode: Mode) {
    match mode {
        Mode::Http => {}
        Mode::Socks5 => {
            let mut g = [0u8; 2];
            s.read_exact(&mut g).await.unwrap();
            let mut methods = vec![0u8; g[1] as usize];
            s.read_exact(&mut methods).await.unwrap();
            s.write_all(&[5, 0]).await.unwrap();
            let mut h = [0u8; 4];
            s.read_exact(&mut h).await.unwrap();
            let alen = match h[3] {
                1 => 4,
                4 => 16,
                _ => s.read_u8().await.unwrap() as usize,
            };
            let mut rest = vec![0u8; alen + 2];
            s.read_exact(&mut rest).await.unwrap();
            s.write_all(&[5, 0, 0, 1, 0, 0, 0, 0, 0, 0]).await.unwrap();
        }
        Mode::Socks4 => {
            let mut h = [0u8; 8];
            s.read_exact(&mut h).await.unwrap();
            while s.read_u8().await.unwrap() != 0 {}
            s.write_all(&[0, 0x5a, 0, 0, 0, 0, 0, 0]).await.unwrap();
        }
    }
}

// Serves `status` + `body` for every request; returns the port and a log of request lines.
async fn mock_proxy(
    mode: Mode,
    status: &'static str,
    body: String,
) -> (u16, tokio::sync::mpsc::UnboundedReceiver<String>) {
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = l.local_addr().unwrap().port();
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    tokio::spawn(async move {
        loop {
            let (mut s, _) = l.accept().await.unwrap();
            let (body, tx) = (body.clone(), tx.clone());
            tokio::spawn(async move {
                socks_handshake(&mut s, mode).await;
                let req = read_headers(&mut s).await;
                let _ = tx.send(req.lines().next().unwrap_or_default().to_string());
                let resp = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = s.write_all(resp.as_bytes()).await;
            });
        }
    });
    (port, rx)
}

fn origin(o: &str) -> String {
    format!("{{\"args\":{{}},\"origin\":\"{o}\",\"url\":\"http://httpbin.org/get\"}}")
}

#[tokio::test]
async fn http_proxy_anonymous_is_valid() {
    let (port, mut rx) = mock_proxy(Mode::Http, "200 OK", origin("127.0.0.1")).await;
    assert!(check_proxy(&format!("127.0.0.1:{port}"), "http://httpbin.org/get", T).await);
    assert_eq!(
        rx.recv().await.unwrap(),
        "GET http://httpbin.org/get HTTP/1.1"
    );
}

#[tokio::test]
async fn http_proxy_with_auth_scheme_is_valid() {
    let (port, _rx) = mock_proxy(Mode::Http, "200 OK", origin("127.0.0.1")).await;
    assert!(
        check_proxy(
            &format!("http://user:pass@127.0.0.1:{port}"),
            "http://httpbin.org/get",
            T
        )
        .await
    );
}

#[tokio::test]
async fn transparent_proxy_is_invalid() {
    let (port, _rx) = mock_proxy(Mode::Http, "200 OK", origin("203.0.113.9, 127.0.0.1")).await;
    assert!(!check_proxy(&format!("127.0.0.1:{port}"), "http://httpbin.org/get", T).await);
}

#[tokio::test]
async fn other_exit_ip_is_invalid() {
    let (port, _rx) = mock_proxy(Mode::Http, "200 OK", origin("203.0.113.9")).await;
    assert!(!check_proxy(&format!("127.0.0.1:{port}"), "http://httpbin.org/get", T).await);
}

#[tokio::test]
async fn error_status_and_bad_body_are_invalid() {
    let (p1, _a) = mock_proxy(
        Mode::Http,
        "407 Proxy Authentication Required",
        origin("127.0.0.1"),
    )
    .await;
    assert!(!check_proxy(&format!("127.0.0.1:{p1}"), "http://httpbin.org/get", T).await);
    let (p2, _b) = mock_proxy(Mode::Http, "200 OK", "<html>not json</html>".into()).await;
    assert!(!check_proxy(&format!("127.0.0.1:{p2}"), "http://httpbin.org/get", T).await);
}

#[tokio::test]
async fn dead_and_silent_proxies_are_invalid() {
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let dead = l.local_addr().unwrap().port();
    drop(l);
    assert!(!check_proxy(&format!("127.0.0.1:{dead}"), "http://httpbin.org/get", T).await);
    let silent = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let sp = silent.local_addr().unwrap().port();
    let start = std::time::Instant::now();
    assert!(
        !check_proxy(
            &format!("127.0.0.1:{sp}"),
            "http://httpbin.org/get",
            Duration::from_millis(500)
        )
        .await
    );
    assert!(start.elapsed() < Duration::from_secs(3));
    assert!(!check_proxy("", "http://httpbin.org/get", T).await);
}

#[tokio::test]
async fn socks5_and_socks4_proxies() {
    let (p5, mut rx5) = mock_proxy(Mode::Socks5, "200 OK", origin("127.0.0.1")).await;
    assert!(
        check_proxy(
            &format!("socks5://127.0.0.1:{p5}"),
            "http://127.0.0.1:9/get",
            T
        )
        .await
    );
    assert_eq!(rx5.recv().await.unwrap(), "GET /get HTTP/1.1");
    let (p4, _rx4) = mock_proxy(Mode::Socks4, "200 OK", origin("127.0.0.1")).await;
    assert!(
        check_proxy(
            &format!("socks4://127.0.0.1:{p4}"),
            "http://127.0.0.1:9/get",
            T
        )
        .await
    );
    let (bad, _b) = mock_proxy(Mode::Socks5, "200 OK", origin("198.51.100.1")).await;
    assert!(
        !check_proxy(
            &format!("socks5://127.0.0.1:{bad}"),
            "http://127.0.0.1:9/get",
            T
        )
        .await
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn binary_end_to_end() {
    let (good, _a) = mock_proxy(Mode::Http, "200 OK", origin("127.0.0.1")).await;
    let (leaky, _b) = mock_proxy(Mode::Http, "200 OK", origin("203.0.113.9")).await;
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("in.txt");
    let output = dir.path().join("out.txt");
    fs::write(
        &input,
        format!("127.0.0.1:{good}\n127.0.0.1:{leaky}\n\n127.0.0.1:{good}\r\n"),
    )
    .unwrap();
    fs::write(&output, format!("127.0.0.1:{good}\nold:1\n")).unwrap();
    let run = Command::new(env!("CARGO_BIN_EXE_rs-proxy-checker"))
        .args(["-http", "-c", "4", "-i"])
        .arg(&input)
        .arg("-o")
        .arg(&output)
        .output()
        .unwrap();
    let log = String::from_utf8_lossy(&run.stderr);
    assert!(run.status.success(), "{log}");
    assert!(log.contains("total unchecked proxies: 2"), "{log}");
    assert!(
        log.contains(&format!("proxy 127.0.0.1:{good} is valid")),
        "{log}"
    );
    assert!(
        log.contains(&format!("proxy 127.0.0.1:{leaky} is invalid")),
        "{log}"
    );
    assert!(log.contains("all done! total checked proxies: 2"), "{log}");
    assert_eq!(
        fs::read_to_string(&input).unwrap(),
        format!("127.0.0.1:{good}\n127.0.0.1:{leaky}\n")
    );
    assert_eq!(
        fs::read_to_string(&output).unwrap(),
        format!("127.0.0.1:{good}\nold:1\n")
    );
}

#[test]
fn binary_usage_and_errors() {
    let bin = env!("CARGO_BIN_EXE_rs-proxy-checker");
    let help = Command::new(bin).arg("-h").output().unwrap();
    assert!(help.status.success());
    assert!(String::from_utf8_lossy(&help.stderr).contains("-http"));
    let bad = Command::new(bin).arg("-nope").output().unwrap();
    assert_eq!(bad.status.code(), Some(2));
    let dir = tempfile::tempdir().unwrap();
    let missing = Command::new(bin)
        .arg("-i")
        .arg(dir.path().join("missing.txt"))
        .arg("-o")
        .arg(dir.path().join("o.txt"))
        .output()
        .unwrap();
    assert_eq!(missing.status.code(), Some(255));
}
