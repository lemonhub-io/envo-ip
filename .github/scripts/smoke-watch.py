import json
import os
from pathlib import Path
from selectors import DefaultSelector, EVENT_READ
import subprocess
import sys
from tempfile import TemporaryDirectory
from time import monotonic


def verify_reports(executable, output, hosts):
    unmanaged = b"127.0.0.1\tlocalhost\r\n10.0.0.1\tlocal.example.test # unmanaged"
    bom = b"\xef\xbb\xbf"
    legacy_ip = b"192.0.2.1"
    existing = b"192.0.2.2\tother.example.test\r\n"
    hosts.write_bytes(
        bom + b"# BEGIN ENVO HOSTS\r\n" + legacy_ip + b"\tedge.example.test\r\n"
        + existing + b"# END ENVO HOSTS\r\n" + unmanaged
    )
    hosts.chmod(0o640)
    os.setxattr(hosts, "user.envo-smoke", b"preserve")
    command = [
        executable, "watch", "--output", str(output), "--interval", "1s",
        "--samples", "16", "--warm-samples", "8", "--https-candidates", "8", "--finalists", "6", "--download-bytes", "131072",
        "--download-timeout-secs", "10", "--hosts-file", str(hosts),
        "--host", "EDGE.example.test.", "--host", "cdn.example.test",
    ]
    with subprocess.Popen(command, stderr=subprocess.PIPE, text=True) as watcher:
        try:
            with DefaultSelector() as selector:
                selector.register(watcher.stderr, EVENT_READ)
                deadline = monotonic() + 150
                previous_time = 0
                for index in range(2):
                    if not selector.select(max(0, deadline - monotonic())):
                        raise RuntimeError("Timed out waiting for a scheduled report")
                    line = watcher.stderr.readline().strip()
                    if not line or line.startswith("envo:"):
                        raise RuntimeError(line or "Envo exited before publishing a report")
                    report = json.loads(output.read_text())
                    results = report["results"]
                    assert report["measured_at_unix"] > previous_time
                    screening = report["screening"]
                    if index == 0:
                        assert report["candidates"] == 16
                        assert 14 <= report["ipv4_subnets"] <= 16
                        assert screening["mode"] == "discovery"
                    else:
                        assert report["candidates"] == 8
                        assert screening["mode"] == "history"
                        assert screening["prioritized"] > 0 and screening["explored"] > 0
                        assert screening["skipped"] > 0
                    history = json.loads(output.with_name(output.name + ".routes.json").read_text())
                    assert history["origin"] == report["origin"]
                    assert len(history["subnets"]) >= report["ipv4_subnets"]
                    assert report["tcp_attempts"] == 1
                    assert 0 < len(results) <= report["downloads_attempted"] <= 6
                    assert report["downloads_attempted"] <= report["https_verified"] <= report["https_attempted"] <= 8
                    assert report["https_attempted"] <= report["reachable"]
                    assert report["best_ip"] == results[0]["ip"]
                    selection = report["selection"]
                    selected_ip = report["selected_ip"]
                    result_ips = {result["ip"] for result in results}
                    assert selected_ip in result_ips
                    comparisons = selection["comparisons"]
                    if selection["reference_ip"]:
                        assert len(comparisons) == min(3, len(result_ips - {selection["reference_ip"]}))
                    if comparisons:
                        assert len({row["challenger_ip"] for row in comparisons}) == len(comparisons)
                        assert all(len(row["pairs"]) == 3 for row in comparisons)
                        assert all(
                            [pair["reference_mbps"] for pair in row["pairs"]]
                            == [pair["reference_mbps"] for pair in comparisons[0]["pairs"]]
                            for row in comparisons
                        )
                    if selection["decision"] in {"retain_reference", "reference_only"}:
                        assert selected_ip == selection["reference_ip"]
                    if selection["decision"] == "confirmed_gain":
                        assert selected_ip == selection["challenger_ip"]
                        assert selection["median_paired_gain_percent"] >= selection["min_gain_percent"]
                    speeds = [result["download_mbps"] for result in results]
                    assert speeds[-1] > 0 and speeds == sorted(speeds, reverse=True)
                    contents = hosts.read_bytes()
                    winning_ip = selected_ip.encode("ascii")
                    assert contents.count(winning_ip + b"\tedge.example.test\r\n") == 1
                    assert contents.count(winning_ip + b"\tcdn.example.test\r\n") == 1
                    assert contents.startswith(bom) and contents.endswith(unmanaged)
                    assert existing in contents and legacy_ip not in contents
                    assert hosts.stat().st_mode & 0o777 == 0o640
                    assert os.getxattr(hosts, "user.envo-smoke") == b"preserve"
                    previous_time = report["measured_at_unix"]
                    print(line, flush=True)
                    print(f"{screening['mode']} {report['candidates']} candidates", flush=True)
        finally:
            if watcher.poll() is None:
                watcher.terminate()
                try:
                    watcher.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    watcher.kill()
                    watcher.wait()
        assert watcher.returncode == 0, f"Envo exited with status {watcher.returncode}"
    clear = [executable, "clear-hosts", "--hosts-file", str(hosts)]
    subprocess.run(clear + ["--host", "edge.example.test"], check=True)
    assert b"\tedge.example.test\r\n" not in hosts.read_bytes()
    assert b"\tcdn.example.test\r\n" in hosts.read_bytes()
    subprocess.run(clear, check=True)
    assert hosts.read_bytes() == bom + unmanaged


if __name__ == "__main__":
    with TemporaryDirectory() as directory:
        directory = Path(directory)
        verify_reports(sys.argv[1], directory / "ranking.json", directory / "hosts")
