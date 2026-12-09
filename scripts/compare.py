import argparse
from datetime import datetime, timezone
from ipaddress import IPv4Address
import json
from pathlib import Path
import random
import socket
from statistics import median
import subprocess
import sys
from tempfile import TemporaryDirectory
from urllib.parse import urlsplit


DEFAULT_URL = "https://speed.cloudflare.com/__down"


def arguments():
    parser = argparse.ArgumentParser(description="Compare Cloudflare edge IPs from this machine")
    parser.add_argument("--envo", default="envo", help="Envo executable")
    parser.add_argument("--url", help="Custom HTTPS download URL")
    parser.add_argument("--previous", type=IPv4Address, help="Previous winner to retest")
    parser.add_argument("--samples", type=int, default=64, help="IPs to screen during discovery")
    parser.add_argument("--finalists", type=int, default=8, help="Discovery download attempts")
    parser.add_argument("--challengers", type=int, default=2, help="Discovered IPs to retest")
    parser.add_argument("--rounds", type=int, default=3, help="Comparison rounds per IP")
    parser.add_argument("--bytes", type=int, default=262144, help="Payload bytes per download")
    parser.add_argument("--timeout", type=int, default=8, help="Download deadline in seconds")
    args = parser.parse_args()
    if args.rounds < 1 or args.challengers < 1:
        parser.error("rounds and challengers must be positive")
    return args


def scan(command: list[str], *options: str) -> dict:
    process = subprocess.run([*command, *options], capture_output=True, text=True)
    if process.returncode == 0:
        return {"report": json.loads(process.stdout)}
    message = process.stderr.strip()
    if process.returncode == 1 and message.startswith("envo:"):
        return {"error": message.removeprefix("envo: ")}
    raise RuntimeError(message or f"Envo exited with status {process.returncode}")


def system_addresses(hostname: str, port: int) -> list[str]:
    addresses = socket.getaddrinfo(hostname, port, socket.AF_INET, socket.SOCK_STREAM)
    return list(dict.fromkeys(address[4][0] for address in addresses))


def summarize(roles: dict[str, list[str]], rounds: list[dict]) -> list[dict]:
    successful = {ip: [] for ip in roles}
    for round_result in rounds:
        for ip, result in round_result.items():
            if "measurement" in result:
                successful[ip].append(result["measurement"])
    summaries = []
    for ip, samples in successful.items():
        summaries.append({
            "ip": ip,
            "roles": roles[ip],
            "completed": len(samples),
            "attempted": len(rounds),
            "median_download_mbps": median(s["download_mbps"] for s in samples) if samples else None,
            "median_tcp_ms": median(s["tcp_latency_ms"] for s in samples) if samples else None,
        })
    return sorted(summaries, key=lambda row: (-row["completed"], -(row["median_download_mbps"] or 0)))


def main() -> int:
    args = arguments()
    started = datetime.now(timezone.utc).isoformat()
    url = urlsplit(args.url or DEFAULT_URL)
    if url.scheme != "https" or not url.hostname:
        raise ValueError("the download URL must use HTTPS and a hostname")

    command = [
        args.envo, "scan", "--family", "ipv4", "--download-bytes", str(args.bytes),
        "--download-timeout-secs", str(args.timeout),
    ]
    help_text = subprocess.run([args.envo, "scan", "--help"], check=True, capture_output=True, text=True).stdout
    if "--download-window-ms" in help_text:
        command += ["--download-window-ms", "0"]
    if args.url:
        command += ["--url", args.url]

    roles = {}
    try:
        for ip in system_addresses(url.hostname, url.port or 443):
            roles.setdefault(ip, []).append("system")
        resolver_error = None
    except socket.gaierror as error:
        resolver_error = str(error)

    print(f"Screening {args.samples} Cloudflare IPs", file=sys.stderr, flush=True)
    discovery = scan(command, "--samples", str(args.samples), "--finalists", str(args.finalists))
    if "report" in discovery:
        for result in discovery["report"]["results"][:args.challengers]:
            roles.setdefault(result["ip"], []).append("discovered")
    if args.previous:
        roles.setdefault(str(args.previous), []).append("previous")

    rounds = []
    order = list(roles)
    random.shuffle(order)
    with TemporaryDirectory() as directory:
        ranges = Path(directory) / "candidate.txt"
        for index in range(args.rounds):
            if not order:
                break
            print(f"Comparison round {index + 1}/{args.rounds} across {len(order)} IPs", file=sys.stderr, flush=True)
            round_result = {}
            for ip in order:
                ranges.write_text(ip + "\n", encoding="ascii")
                result = scan(command, "--ranges", str(ranges), "--samples", "1", "--finalists", "1")
                round_result[ip] = {"measurement": result["report"]["results"][0]} if "report" in result else result
            rounds.append(round_result)
            order = order[1:] + order[:1]

    summary = summarize(roles, rounds)
    best = next((row for row in summary if row["completed"]), None)
    baseline = next((row for row in summary if "system" in row["roles"] and row["completed"]), None)
    report = {
        "started_at_utc": started,
        "hostname": url.hostname,
        "download_bytes": args.bytes,
        "download_timeout_secs": args.timeout,
        "resolver_error": resolver_error,
        "discovery": discovery,
        "rounds": rounds,
        "summary": summary,
        "best_ip": best["ip"] if best else None,
        "baseline_ip": baseline["ip"] if baseline else None,
    }
    json.dump(report, sys.stdout, indent=2)
    print()
    return 0 if best else 1


if __name__ == "__main__":
    try:
        sys.exit(main())
    except (OSError, RuntimeError, ValueError) as error:
        sys.exit(str(error))
