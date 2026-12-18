use std::collections::HashSet;
use std::fs;
use std::io::{self, Write};
use std::path::Path;
use std::time::Duration;

pub const HTTPS_CHECK_URL: &str = "https://httpbin.org/get";
pub const HTTP_CHECK_URL: &str = "http://httpbin.org/get";
pub const CHECK_TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    pub input: String,
    pub output: String,
    pub concurrency: usize,
    pub use_http: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            input: "input.txt".into(),
            output: "output.txt".into(),
            concurrency: 2000,
            use_http: false,
        }
    }
}

impl Config {
    pub fn check_url(&self) -> &'static str {
        if self.use_http {
            HTTP_CHECK_URL
        } else {
            HTTPS_CHECK_URL
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum ParseOutcome {
    Run(Config),
    Help,
}

pub fn usage(prog: &str) -> String {
    format!(
        "Usage of {prog}:\n  \
-c int\n    \tconcurrent number of proxy checking (default 2000)\n  \
-h\tread usage of this tool\n  \
-http\n    \tuse http instead of https when checking\n  \
-i string\n    \tthe input unchecked proxy list file (default \"input.txt\")\n  \
-o string\n    \tthe output checked proxy list file (default \"output.txt\")\n"
    )
}

fn parse_bool(name: &str, v: &str) -> Result<bool, String> {
    match v {
        "1" | "t" | "T" | "true" | "TRUE" | "True" => Ok(true),
        "0" | "f" | "F" | "false" | "FALSE" | "False" => Ok(false),
        _ => Err(format!("invalid boolean value {v:?} for -{name}")),
    }
}

// Mirrors Go's flag package: -x or --x, -x=v or -x v, stops at the first positional or "--".
pub fn parse_args<I: IntoIterator<Item = String>>(args: I) -> Result<ParseOutcome, String> {
    let mut cfg = Config::default();
    let mut it = args.into_iter();
    while let Some(arg) = it.next() {
        if arg == "--" || !arg.starts_with('-') || arg == "-" {
            break;
        }
        let body = arg.trim_start_matches('-');
        if arg.starts_with("---") || body.is_empty() {
            return Err(format!("bad flag syntax: {arg}"));
        }
        let (name, inline) = match body.split_once('=') {
            Some((n, v)) => (n, Some(v.to_string())),
            None => (body, None),
        };
        match name {
            "h" | "help" => match inline {
                Some(v) if !parse_bool(name, &v)? => {}
                _ => return Ok(ParseOutcome::Help),
            },
            "http" => cfg.use_http = inline.map_or(Ok(true), |v| parse_bool(name, &v))?,
            "i" | "o" | "c" => {
                let value = match inline {
                    Some(v) => v,
                    None => it
                        .next()
                        .ok_or_else(|| format!("flag needs an argument: -{name}"))?,
                };
                match name {
                    "i" => cfg.input = value,
                    "o" => cfg.output = value,
                    _ => {
                        cfg.concurrency = value.parse().map_err(|_| {
                            format!("invalid value {value:?} for flag -c: parse error")
                        })?
                    }
                }
            }
            _ => return Err(format!("flag provided but not defined: -{name}")),
        }
    }
    Ok(ParseOutcome::Run(cfg))
}

// A scheme-less entry is an HTTP proxy, as in Go's net/http.
pub fn normalize_proxy(proxy: &str) -> Option<String> {
    let p = proxy.trim();
    if p.is_empty() {
        return None;
    }
    Some(if p.starts_with("//") {
        format!("http:{p}")
    } else if !p.contains("//") {
        format!("http://{p}")
    } else {
        p.to_string()
    })
}

// Anonymous means httpbin saw only the proxy's own address, so the origin is part of the proxy string.
pub fn origin_matches(proxy: &str, body: &serde_json::Value) -> bool {
    match body.get("origin").and_then(|o| o.as_str()).map(str::trim) {
        Some(origin) if !origin.is_empty() => proxy.contains(origin),
        _ => false,
    }
}

pub async fn check_proxy(proxy: &str, check_url: &str, timeout: Duration) -> bool {
    let Some(url) = normalize_proxy(proxy) else {
        return false;
    };
    let Ok(p) = reqwest::Proxy::all(&url) else {
        return false;
    };
    let client = match reqwest::Client::builder()
        .proxy(p)
        .tls_danger_accept_invalid_certs(true)
        .timeout(timeout)
        .build()
    {
        Ok(c) => c,
        Err(_) => return false,
    };
    let resp = match client
        .get(check_url)
        .send()
        .await
        .and_then(|r| r.error_for_status())
    {
        Ok(r) => r,
        Err(_) => return false,
    };
    match resp.json::<serde_json::Value>().await {
        Ok(body) => origin_matches(&url, &body),
        Err(_) => false,
    }
}

// Rewrites the file in place with trimmed, unique, non-blank lines in first-seen order.
pub fn dedup_file(path: &Path) -> io::Result<Vec<String>> {
    let data = fs::read(path)?;
    let mut seen = HashSet::new();
    let mut lines = Vec::new();
    for raw in data.split(|&b| b == b'\n') {
        let line = String::from_utf8_lossy(raw).trim().to_string();
        if !line.is_empty() && seen.insert(line.clone()) {
            lines.push(line);
        }
    }
    let dir = path
        .parent()
        .filter(|d| !d.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let mut tmp = tempfile::Builder::new()
        .prefix(".rsproxychecker_tmp")
        .tempfile_in(dir)?;
    {
        let mut w = io::BufWriter::new(tmp.as_file_mut());
        for l in &lines {
            w.write_all(l.as_bytes())?;
            w.write_all(b"\n")?;
        }
        w.flush()?;
    }
    tmp.as_file()
        .set_permissions(fs::metadata(path)?.permissions())?;
    tmp.persist(path).map_err(|e| e.error)?;
    Ok(lines)
}

pub fn log(msg: impl AsRef<str>) {
    eprintln!(
        "{} {}",
        chrono::Local::now().format("%Y/%m/%d %H:%M:%S"),
        msg.as_ref()
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn args(a: &[&str]) -> Vec<String> {
        a.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn defaults_match_go_tool() {
        let ParseOutcome::Run(c) = parse_args(args(&[])).unwrap() else {
            panic!()
        };
        assert_eq!(c, Config::default());
        assert_eq!(c.check_url(), "https://httpbin.org/get");
    }

    #[test]
    fn go_style_flags() {
        let ParseOutcome::Run(c) = parse_args(args(&[
            "-http",
            "-i",
            "fresh_list.txt",
            "--o=success.txt",
            "-c",
            "100",
        ]))
        .unwrap() else {
            panic!()
        };
        assert!(c.use_http);
        assert_eq!(c.input, "fresh_list.txt");
        assert_eq!(c.output, "success.txt");
        assert_eq!(c.concurrency, 100);
        assert_eq!(c.check_url(), "http://httpbin.org/get");
    }

    #[test]
    fn bool_flag_explicit_false_and_help() {
        let ParseOutcome::Run(c) = parse_args(args(&["-http=false"])).unwrap() else {
            panic!()
        };
        assert!(!c.use_http);
        assert_eq!(parse_args(args(&["-h"])).unwrap(), ParseOutcome::Help);
        assert_eq!(parse_args(args(&["--help"])).unwrap(), ParseOutcome::Help);
    }

    #[test]
    fn rejects_bad_flags() {
        assert!(parse_args(args(&["-x"])).is_err());
        assert!(parse_args(args(&["-c", "abc"])).is_err());
        assert!(parse_args(args(&["-c", "-5"])).is_err());
        assert!(parse_args(args(&["-i"])).is_err());
        assert!(parse_args(args(&["-http=maybe"])).is_err());
    }

    #[test]
    fn stops_at_positional() {
        let ParseOutcome::Run(c) = parse_args(args(&["extra", "-c", "1"])).unwrap() else {
            panic!()
        };
        assert_eq!(c.concurrency, 2000);
    }

    #[test]
    fn normalizes_schemes() {
        assert_eq!(
            normalize_proxy("1.2.3.4:8080").unwrap(),
            "http://1.2.3.4:8080"
        );
        assert_eq!(
            normalize_proxy("//1.2.3.4:8080").unwrap(),
            "http://1.2.3.4:8080"
        );
        assert_eq!(
            normalize_proxy(" socks5://h:1080 ").unwrap(),
            "socks5://h:1080"
        );
        assert_eq!(normalize_proxy("http://u:p@h:1").unwrap(), "http://u:p@h:1");
        assert_eq!(normalize_proxy("   "), None);
    }

    #[test]
    fn origin_rules() {
        let p = "http://1.2.3.4:8080";
        assert!(origin_matches(p, &json!({"origin": "1.2.3.4"})));
        assert!(!origin_matches(p, &json!({"origin": "5.6.7.8"})));
        assert!(!origin_matches(p, &json!({"origin": "9.9.9.9, 1.2.3.4"})));
        assert!(!origin_matches(p, &json!({"origin": ""})));
        assert!(!origin_matches(p, &json!({"origin": 5})));
        assert!(!origin_matches(p, &json!({})));
    }

    #[test]
    fn dedup_rewrites_file() {
        let dir = tempfile::tempdir().unwrap();
        let f = dir.path().join("in.txt");
        fs::write(&f, "a:1\r\nb:2\n\na:1\n  b:2  \nc:3").unwrap();
        let lines = dedup_file(&f).unwrap();
        assert_eq!(lines, ["a:1", "b:2", "c:3"]);
        assert_eq!(fs::read_to_string(&f).unwrap(), "a:1\nb:2\nc:3\n");
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }
}
