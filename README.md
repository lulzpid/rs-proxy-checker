# rs-proxy-checker

![rs-proxy-checker](assets/hero.jpg)

High Performance HTTP(S) Proxy Checker Written in rust

A Rust rewrite of [go-proxy-checker](https://github.com/xxtitan/go-proxy-checker). It checks a list of proxies in parallel. A proxy is valid when a request through it to [httpbin.org/get](https://httpbin.org/get) succeeds and the reported `origin` is the proxy's own address (an anonymous proxy). A proxy that leaks your address, or that exits from a different IP, is invalid.

Supports **HTTP**, **HTTPS**, **SOCKS4/4a**, **SOCKS5/5h** and authentication.

Mirrored to <https://github.com/lulzpid/rs-proxy-checker>. The canonical repo is <https://git.sr.ht/~nicoandmee/rs-proxy-checker>.

## Build

```shell
cargo build --release
```

The binary is `target/release/rs-proxy-checker`.

## Usage

```text
Usage of rs-proxy-checker:
  -c int
    	concurrent number of proxy checking (default 2000)
  -h	read usage of this tool
  -http
    	use http instead of https when checking
  -i string
    	the input unchecked proxy list file (default "input.txt")
  -o string
    	the output checked proxy list file (default "output.txt")
```

Flags use the Go syntax of the original tool: `-c 100`, `-c=100` and `--c 100` are all accepted.

## Input and output files

One proxy per line. A line without a scheme is an HTTP proxy.

```text
127.0.0.1:8080
http://foo:2138
http://username:password@ip:port
socks5://foo:1080
socks4://foo:1080
https://bar:3128
```

Before the check, the tool removes duplicate and blank lines from the input file in place. Valid proxies are appended to the output file, and the output file is then deduplicated too. Thus you can run the tool many times into one output file.

Each check has a 15 second timeout. TLS certificate errors are ignored, as in the original tool.

## Examples

```shell
# check input.txt into output.txt
./rs-proxy-checker

# use http, with custom file names
./rs-proxy-checker -http -i fresh_list.txt -o success.txt

# set the number of concurrent checks
./rs-proxy-checker -c 100
```

## Tests

```shell
cargo test
```

The end-to-end tests use local mock HTTP, SOCKS4 and SOCKS5 proxies. They do not need network access.

## License

PolyForm Noncommercial License 1.0.0. See [LICENSE.md](LICENSE.md).
