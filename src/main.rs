use std::fs::OpenOptions;
use std::io::Write;
use std::path::Path;
use std::process::ExitCode;
use std::time::Duration;

use futures_util::{StreamExt, stream};
use rs_proxy_checker::{
    CHECK_TIMEOUT, ParseOutcome, check_proxy, dedup_file, log, parse_args, usage,
};

const PROG: &str = env!("CARGO_PKG_NAME");

#[tokio::main]
async fn main() -> ExitCode {
    let cfg = match parse_args(std::env::args().skip(1)) {
        Ok(ParseOutcome::Run(c)) => c,
        Ok(ParseOutcome::Help) => {
            eprint!("{}", usage(PROG));
            return ExitCode::SUCCESS;
        }
        Err(e) => {
            eprintln!("{e}");
            eprint!("{}", usage(PROG));
            return ExitCode::from(2);
        }
    };
    let input = Path::new(&cfg.input);
    let output = Path::new(&cfg.output);
    let mut out = match OpenOptions::new().append(true).create(true).open(output) {
        Ok(f) => f,
        Err(e) => {
            eprintln!("open {}: {e}", cfg.output);
            eprint!("{}", usage(PROG));
            return ExitCode::from(255);
        }
    };

    log("start handle with the input file.");
    let proxies = match dedup_file(input) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("open {}: {e}", cfg.input);
            eprint!("{}", usage(PROG));
            return ExitCode::from(255);
        }
    };
    let total = proxies.len();
    let concurrency = cfg.concurrency.min(total).max(1);
    log(format!(
        "total unchecked proxies: {total}, start check after 3 seconds..."
    ));
    tokio::time::sleep(Duration::from_secs(3)).await;

    let url = cfg.check_url();
    let mut results = stream::iter(proxies)
        .map(|p| async move {
            let ok = check_proxy(&p, url, CHECK_TIMEOUT).await;
            (p, ok)
        })
        .buffer_unordered(concurrency);
    let (mut count, mut success) = (0usize, 0usize);
    while let Some((proxy, ok)) = results.next().await {
        count += 1;
        if ok {
            success += 1;
            if let Err(e) = writeln!(out, "{proxy}") {
                log(format!("write {}: {e}", cfg.output));
                return ExitCode::FAILURE;
            }
        }
        let state = if ok { "valid" } else { "invalid" };
        log(format!(
            "[now: {count} / total: {total} / success: {success} ] proxy {proxy} is {state}"
        ));
    }
    drop(out);

    log("start handle with the output file.");
    match dedup_file(output) {
        Ok(lines) => {
            log(format!("all done! total checked proxies: {}", lines.len()));
            ExitCode::SUCCESS
        }
        Err(e) => {
            log(format!("dedup {}: {e}", cfg.output));
            ExitCode::FAILURE
        }
    }
}
