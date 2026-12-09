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

## Automatically update hosts

Pass `--host` to `watch` or `scan` for each Cloudflare hostname to map to the winner. For a particular service, use its HTTPS download resource as `--url` so Envo tests the same hostname it maps.

```sh
sudo envo watch --interval 30m --output /var/tmp/envo.json \
  --host edge.example.com --url https://edge.example.com/test.bin
```

Envo writes mappings in its own block and preserves the rest of the file. A hostname already mapped outside that block triggers an error. Each successful round adds or updates the requested hostnames and leaves other Envo mappings in place. A failed scan keeps the previous mappings. An update error is logged even if the measurement report was saved.

The default file is `/etc/hosts` on Unix or `%SystemRoot%\System32\drivers\etc\hosts` on Windows. The command needs permission to create a lock file and replace hosts in the same directory. Use `--hosts-file PATH` to target an existing alternate file.

Stop the watcher before clearing a mapping it manages. Run `sudo envo clear-hosts --host edge.example.com` to clear one hostname or omit `--host` to clear the full Envo block. Pass the same `--hosts-file` when using an alternate file.

## Measurement

- Each round refreshes the Cloudflare IP list. Envo randomly samples across its CIDRs without expanding the address space. By default it samples 64 IPv4 addresses. Use `--family ipv6` for IPv6 or `--family dual` for both families. [Cloudflare IP API](https://developers.cloudflare.com/api/ips/methods/list/)
- At most 24 IPs are probed concurrently by default. Each candidate must pass a majority of three TCP connection attempts. Successful attempt count and median latency determine the shortlist. When there is room, Envo retests the previous winner alongside new candidates.
- Up to six finalists each download 4 MiB. Downloads run one at a time, with TLS verification against the original hostname and the connection pinned to the candidate IP. Download speed is measured from request start through receipt of the requested bytes, including connection setup and server response time. The default payload budget is 24 MiB per round. [Cloudflare Speed Test](https://github.com/cloudflare/speedtest/blob/main/README.md)

Use `envo scan --help` for sampling and timeout controls. To measure a particular Cloudflare-hosted service, pass `--url https://example.com/test.bin` with a DNS hostname and a resource that returns HTTP 200 and at least `--download-bytes` uncompressed bytes. `--ranges FILE` accepts an IP or CIDR per line, with optional `#` comments.

## Compare measured routes

Run the comparison with Python 3.9 or later from the network where you plan to use the winning IP. It screens Cloudflare candidates and then retests the finalists alongside IPv4 addresses returned by the local resolver. Pass `--previous IP` to retest an incumbent in the same rounds.

```sh
python3 scripts/compare.py --envo ./envo --previous 192.0.2.1 > comparison.json
```

The retest rotates the candidate order and uses the same hostname, payload, and timeout for each address. The JSON includes per-round measurements, completion counts, and median speed and TCP latency for successful downloads. Candidates with more complete downloads rank first, followed by median speed. The baseline is the best-ranked address from the local resolver.

The `ranges` and `sample` modules discover and select candidates, `probe` makes network measurements, `scan` owns the ranking, `report` publishes the results, and `hosts` applies hostname mappings. The CLI owns scheduling and shutdown.
