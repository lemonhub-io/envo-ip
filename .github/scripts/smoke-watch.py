import json
from pathlib import Path
from selectors import DefaultSelector, EVENT_READ
import subprocess
import sys
from tempfile import TemporaryDirectory
from time import monotonic


def verify_reports(executable, output):
    command = [
        executable, "watch", "--output", str(output), "--interval", "1s",
        "--samples", "16", "--finalists", "6", "--download-bytes", "131072",
        "--download-timeout-secs", "10",
    ]
    with subprocess.Popen(command, stderr=subprocess.PIPE, text=True) as watcher:
        try:
            with DefaultSelector() as selector:
                selector.register(watcher.stderr, EVENT_READ)
                deadline = monotonic() + 150
                previous_time = 0
                for _ in range(2):
                    if not selector.select(max(0, deadline - monotonic())):
                        raise RuntimeError("Timed out waiting for a scheduled report")
                    line = watcher.stderr.readline().strip()
                    if not line or line.startswith("envo:"):
                        raise RuntimeError(line or "Envo exited before publishing a report")
                    report = json.loads(output.read_text())
                    results = report["results"]
                    assert report["measured_at_unix"] > previous_time
                    assert report["candidates"] == 16
                    assert 0 < len(results) <= report["downloads_attempted"] <= 6
                    assert report["best_ip"] == results[0]["ip"]
                    speeds = [result["download_mbps"] for result in results]
                    assert speeds[-1] > 0 and speeds == sorted(speeds, reverse=True)
                    previous_time = report["measured_at_unix"]
                    print(line, flush=True)
        finally:
            if watcher.poll() is None:
                watcher.terminate()
                try:
                    watcher.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    watcher.kill()
                    watcher.wait()
        assert watcher.returncode == 0, f"Envo exited with status {watcher.returncode}"


if __name__ == "__main__":
    with TemporaryDirectory() as directory:
        verify_reports(sys.argv[1], Path(directory) / "ranking.json")
