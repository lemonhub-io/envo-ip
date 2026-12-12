# Envo IP

[简体中文](README.zh-CN.md)

Envo IP measures Cloudflare and GitHub service IPs from the network where it runs and confirms whether a candidate is worth switching to.

## Windows desktop

Download the x64 installer or portable ZIP from [Envo IP releases](https://github.com/lemonhub-io/envo-ip/releases). The packages include the Rust engine and .NET runtime for Windows 11 x64. Extract the entire ZIP to a permanent folder if using the portable client. GitHub SSH verification uses the Windows OpenSSH Client optional feature.

The Envo IP installer upgrades an existing Envo installation in place and reuses its preferences and reports.

The installer and desktop interface support English and Simplified Chinese. Choose a language under **Settings → Preferences** and select **Save settings** to switch immediately. The installer supplies the initial language for a new installation. The portable client defaults to the Windows display language.

- **Overview** shows the last verified routes, throughput history, and recent scans.
- **Cloudflare and GitHub** offer independent scans, filters, IP copying, JSON export, and verified hosts updates. Adaptive Cloudflare scans reuse learned routing history. GitHub defaults to core services and skips Gist. Settings offer all services or custom hostnames.
- **Settings** controls scan depth, address families, service targets, scheduled scans, system theme, tray operation, and optional launch at sign-in. Scheduled scans wait for prior work to finish. Closing a window with an enabled schedule keeps Envo IP running in the notification area. Use **Quit Envo IP** in the tray menu to stop it.
- **Hosts** shows and removes entries managed by Envo IP. Manual edits request Windows administrator approval. For unattended writes in the current session, enable **Automatically apply verified routes** and use **Restart as administrator** from an administrator account. The sign-in option starts ordinary scanning. Remove any mappings you no longer need before uninstalling.

Reports, preferences, and scan history are stored in `%LOCALAPPDATA%\Envo`. A Cloudflare hosts update targets the hostname of the tested HTTPS URL. GitHub updates require a confirmed improvement or verified fallback. Reachability can change as the network changes.

The [Windows workflow](https://github.com/lemonhub-io/envo-ip/actions/workflows/windows.yml) builds the installer and portable bundle and checks the installed client. For source builds on Windows, build the Rust CLI with `cargo build --release --locked`, publish `desktop/Envo.csproj` with the [.NET 10 SDK](https://dotnet.microsoft.com/download/dotnet/10.0), and place the Rust binary at `engine\envo.exe` beside the published `Envo.exe`.

## Command line

The command is `envo`.

```sh
cargo install --locked --path .
envo scan --output envo.json
envo watch --interval 30m --output envo.json
```

Rust 1.90 or later is required to build from source. `scan` prints JSON to stdout. `watch` runs immediately and waits the configured interval after each round. A successful round atomically replaces the output file. A failed round logs to stderr and keeps the last successful file. Send `SIGTERM` or press Ctrl+C to stop it.

Read `.selected_ip` for the route Envo IP applies, `.best_ip` for the top measured download rate, and `.selection.comparisons` for every challenger and its paired results. `ipv4_subnets`, `tcp_scan_ms`, and `elapsed_ms` record discovery coverage and timing. `measured_at_unix` is the last successful measurement time in Unix seconds.

The Linux x86-64 executable is also available in the `envo-linux-x86_64` artifact from successful workflow runs. [Linux build workflow](https://github.com/lemonhub-io/envo-ip/actions/workflows/linux.yml)

## Optimize GitHub routes

```sh
envo github scan --output envo-github.json
sudo envo github watch --interval 30m --apply-hosts
envo github scan --service releases --service packages
envo github scan --domain owner.github.io --family dual
```

The default catalog covers web, API, Git over HTTPS, SSH, Raw, Gist, static assets, archives, Release downloads, LFS, Packages, Actions, Pages, Codespaces, and Copilot. Each hostname gets an independent comparison and selected IP. Add a concrete project, registry, or Actions hostname with `--domain`. Addresses for wildcard entries depend on the project or deployment, so select the exact hostname you use. Repeat `--seed HOSTNAME=IP` to include manually chosen candidates.

Candidates come from the local resolver, the previous selection, and the relevant public service ranges from GitHub Meta. GitHub does not publish an exhaustive list for all services. If a hostname has no verified candidate, Envo IP tries Cloudflare DNS over HTTPS by default. Use `--no-doh` to disable this lookup. SSH verification uses OpenSSH and the Ed25519 host key from GitHub Meta, without logging in. Before applying an alternate `github.com` route, Envo IP checks web compatibility and preserves a working SSH port 22 route. [GitHub Meta API](https://docs.github.com/en/rest/meta/meta#get-github-meta-information) · [GitHub service domains](https://docs.github.com/en/actions/reference/runners/self-hosted-runners#communication) · [GitHub SSH on port 443](https://docs.github.com/en/authentication/troubleshooting-ssh/using-ssh-over-the-https-port)

Envo IP measures time to HTTPS response headers or SSH host-key verification. Raw, archives, and Release assets use a fixed 128 KiB download sample. For Release assets, it obtains a fresh public download URL without saving its signature. Authenticated or deployment-specific endpoints can be compared using their normal HTTPS response status. If Envo IP lacks a comparable or verified route, it leaves the existing hosts entry in place.

Hosts updates require `--apply-hosts` and use one atomic edit for confirmed improvements and verified fallback routes. A healthy unchanged system DNS result needs no new hosts entry. Use `--hosts-file PATH` to write an alternate file. `envo github clear-hosts` removes the built-in GitHub hostnames from Envo IP's managed block. Use `envo github clear-hosts --domain HOSTNAME` for a specific hostname.

## Use learned routing history

For public IPv4 discovery, `watch` and `scan --output envo.json` reuse `envo.json.routes.json`. The first run surveys the public ranges. Later runs use up to 1,024 candidates by default and set aside a quarter of the unreserved budget for the oldest or unseen subnets. Reference routes keep their slots. `--warm-samples` sets the later-run budget and `--full-scan` refreshes broad coverage.

The history stores observed Cloudflare data centers from HTTPS responses, recent TCP and HTTPS outcomes, and smoothed latency by `/24`. Lower measured latency and stable responses take priority. When Cloudflare locates the client in mainland China, scans prefer edges in Hong Kong, Tokyo, Osaka, Singapore, Seoul, and Taipei, and use other regions only if none of those edges verify. History older than 24 hours loses priority, and a narrowed screen with no verified route falls back to broad discovery. The ranking report records the mode and the number of prioritized, explored, and skipped candidates in `.screening`.

Keep separate history files for different network exits or ISPs. Use `--history PATH` when you want to reuse the same history across manual scans without an output file or choose a path for a specific exit. The cache is scoped to the HTTPS origin and currently applies to public IPv4 discovery.

## Automatically update hosts

Pass `--host` to `watch` or `scan` for each Cloudflare hostname to map to the selected IP. For a particular service, use its HTTPS download resource as `--url` so Envo IP tests the same hostname it maps.

```sh
sudo envo watch --interval 30m --output /var/tmp/envo.json \
  --host edge.example.com --url https://edge.example.com/test.bin
```

Envo IP writes mappings in its own block and preserves the rest of the file. A hostname already mapped outside that block triggers an error. Each successful round adds or updates the requested hostnames and leaves other Envo IP mappings in place. A failed scan keeps the previous mappings. An update error is logged even if the measurement report was saved.

The default file is `/etc/hosts` on Unix or `%SystemRoot%\System32\drivers\etc\hosts` on Windows. The command needs permission to create a lock file and replace hosts in the same directory. Use `--hosts-file PATH` to target an existing alternate file.

Stop the watcher before clearing a mapping it manages. Run `sudo envo clear-hosts --host edge.example.com` to clear one hostname or omit `--host` to clear the full Envo IP block. Pass the same `--hosts-file` when using an alternate file.

## Measurement

- Envo IP refreshes the Cloudflare IP list. Broad discovery visits each IPv4 `/24` with one randomly chosen address. Known reference addresses can take the place of a random address in their subnet. Use `--samples` for a smaller run. IPv6 discovery and custom `--ranges` files keep a default budget of 128 sampled addresses. Dual-stack discovery adds IPv6 to the IPv4 coverage. [Cloudflare IP API](https://developers.cloudflare.com/api/ips/methods/list/)
- TCP screening defaults to 256 concurrent probes and one connection attempt per candidate. Known references get at least three attempts so a single timeout cannot discard the comparison route. The fastest routes from a mix of IPv4 `/16` or IPv6 `/32` networks advance to HTTPS verification, capped at 64 candidates and 24 concurrent requests by default. The download shortlist favors diverse Cloudflare data centers and subnets within those verified routes. [CloudflareSpeedTest HTTP screening](https://github.com/XIU2/CloudflareSpeedTest#httping)
- Downloads run one at a time. Each measurement stops at the payload cap, body window, or request deadline. Window-limited measurements need at least 32 KiB, or the payload cap if it is smaller. The report separates time to response headers, effective request-to-body speed, and body speed when the body timing is long enough to measure. Use `--download-window-ms 0` to require the full payload. [Cloudflare Speed Test methodology](https://github.com/cloudflare/speedtest/blob/main/README.md#measurement-config)
- Envo IP uses `--baseline`, the previous selected IP, or an eligible IP from the system resolver as the reference, in that order. The fastest three finalists join three confirmation rounds with rotating test order. Each round measures the reference once and pairs that sample with each challenger. The default requires at least two matched pairs, comparable download reliability, and a median gain of at least 10% to replace a working reference. A challenger with a majority of valid downloads may also replace a reference that fails most retests. Use `--challengers`, `--confirm-rounds`, and `--min-gain-percent` to adjust the policy.
- With six finalists, three challengers, three confirmation rounds, and a 4 MiB cap, the default upper bound is 72 MiB of download payload. Custom `--ranges` scans use only addresses in that file and can use `--baseline` to name a reference within those ranges.

Use `envo scan --help` for sampling and timeout controls. To measure a particular Cloudflare-hosted service, pass `--url https://example.com/test.bin` with a DNS hostname and a resource that returns HTTP 200 and at least `--download-bytes` uncompressed bytes. `--ranges FILE` accepts an IP or CIDR per line, with optional `#` comments.

## Compare measured routes

Run the comparison with Python 3.9 or later from the network where you plan to use the winning IP. It screens Cloudflare candidates and then retests the finalists alongside IPv4 addresses returned by the local resolver. Pass `--previous IP` to retest an incumbent in the same rounds.

```sh
python3 scripts/compare.py --envo ./envo --previous 192.0.2.1 > comparison.json
```

The retest rotates the candidate order and uses the same hostname, payload, and timeout for each address. The JSON includes per-round measurements, completion counts, and median speed and TCP latency for successful downloads. Candidates with more complete downloads rank first, followed by median speed. The baseline is the best-ranked address from the local resolver.

The `ranges` and `sample` modules discover candidates, `history` prioritizes subnets between scans, `probe` measures connections and downloads, `selection` owns shortlist diversity and the switching policy, and `scan` runs those stages. `report` publishes the results and `hosts` applies mappings. The CLI owns scheduling and shutdown.
