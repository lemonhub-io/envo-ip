# Envo

Envo measures Cloudflare edge IPs from the network where it runs and ranks the tested IPs by HTTPS download speed.

```sh
cargo install --locked --path .
envo scan --output envo.json
envo watch --interval 30m --output envo.json
```

Rust 1.90 or later is required to build from source. `scan` prints JSON to stdout. `watch` runs immediately and waits the configured interval after each round. A successful round atomically replaces the output file. A failed round logs to stderr and keeps the last successful file. Send `SIGTERM` or press Ctrl+C to stop it.

Read `.best_ip` for the winner and `.results` for the ranking. `measured_at_unix` is the last successful measurement time in Unix seconds. The result file can feed a local consumer or monitoring system.

The Linux x86-64 executable is also available in the `envo-linux-x86_64` artifact from successful workflow runs. [Linux build workflow](https://github.com/lemonhub-io/envo/actions/workflows/linux.yml)

## Measurement

- Each round refreshes the Cloudflare IP list. Envo randomly samples across its CIDRs without expanding the address space. By default it samples 64 IPv4 addresses. Use `--family ipv6` for IPv6 or `--family dual` for both families. [Cloudflare IP API](https://developers.cloudflare.com/api/ips/methods/list/)
- At most 24 IPs are probed concurrently by default. Each candidate must pass a majority of three TCP connection attempts. Successful attempt count and median latency determine the shortlist. When there is room, Envo retests the previous winner alongside new candidates.
- Up to six finalists each download 4 MiB. Downloads run one at a time, with TLS verification against the original hostname and the connection pinned to the candidate IP. Download speed is measured from request start through receipt of the requested bytes, including connection setup and server response time. The default payload budget is 24 MiB per round. [Cloudflare Speed Test](https://github.com/cloudflare/speedtest/blob/main/README.md)

Use `envo scan --help` for sampling and timeout controls. To measure a particular Cloudflare-hosted service, pass `--url https://example.com/test.bin` with a DNS hostname and a resource that returns HTTP 200 and at least `--download-bytes` uncompressed bytes. `--ranges FILE` accepts an IP or CIDR per line, with optional `#` comments.

The `ranges` and `sample` modules discover and select candidates, `probe` makes network measurements, `scan` owns the ranking, and `report` publishes the results. The CLI owns scheduling and shutdown.
