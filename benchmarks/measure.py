"""Profile two offline adapters in alternating order. Keep measurements out of predictions."""

import hashlib
import json
import os
import platform
import shutil
import subprocess
import sys
import time
from pathlib import Path
from tempfile import TemporaryDirectory


def digest(path):
    with path.open("rb") as data:
        return hashlib.file_digest(data, "sha256").hexdigest()


def answers(path):
    with path.open("rb") as source:
        header = json.loads(source.readline())
        rows = sorted(map(json.loads, source), key=lambda r: r["id"])
    for row in rows:
        if "groups" in row:
            if not isinstance(row["groups"], list) or not all(isinstance(g, list) for g in row["groups"]):
                raise ValueError("expected an array of groups")
            row["groups"] = sorted(sorted(group) for group in row["groups"])
    return header, rows


def usage(path, count):
    if not path.exists():
        return {}
    data = json.loads(path.read_bytes())
    if not isinstance(data, dict) or data.keys() - {
        "setup_ns",
        "case_ns",
        "provider_requests",
        "model_calls",
        "cost_microusd",
    }:
        raise ValueError("unexpected adapter measurements")
    for key, value in data.items():
        numbers = value if key == "case_ns" else [value]
        if key == "case_ns" and (not isinstance(numbers, list) or len(numbers) != count):
            raise ValueError(f"expected {count} case durations in processing order")
        if not all(type(n) is int and 0 <= n < 2**64 for n in numbers):
            raise ValueError(f"invalid {key} measurement")
    return data


def sample(command, inputs, output, sidecar, count, timer):
    sidecar.unlink(missing_ok=True)
    env = dict(os.environ, ANIME_BENCHMARK_USAGE=str(sidecar.resolve()))
    # A fork from Python can carry the launcher's high-water mark across
    # exec on Linux. Let a small GNU time process measure its own child.
    memory = sidecar.with_suffix(".rss")
    if timer:
        command = [timer, "-o", str(memory), "-f", "%M", "--", *command]
    with inputs.open("rb") as source, output.open("wb") as destination:
        start = time.perf_counter_ns()
        status = subprocess.run(command, stdin=source, stdout=destination, env=env, check=False).returncode
        elapsed = time.perf_counter_ns() - start
    if status:
        raise SystemExit(f"adapter failed with exit status {status}")
    result = dict(wall_ns=elapsed, **usage(sidecar, count))
    if timer and (kib := int(memory.read_text())) > 0:
        result["rss_bytes"] = kib * 1024
    return result


def percentiles(values):
    if not values:
        return None
    values = sorted(values)
    n = len(values)
    # Nearest rank. With fewer than 20 observations, p95 would just be the maximum.
    tail = values[(95 * n - 1) // 100] if n >= 20 else None
    return {"n": n, "p50_ns": values[(n - 1) // 2], "p95_ns": tail}


def summarize(predictions, runs):
    full = set.intersection(*(set(r) for r in runs))
    result = {"prediction_sha256": digest(predictions), "wall": percentiles([r["wall_ns"] for r in runs])}
    if "rss_bytes" in full:
        result["peak_rss_bytes"] = max(r["rss_bytes"] for r in runs)
    if "setup_ns" in full:
        result["setup"] = percentiles([r["setup_ns"] for r in runs])
    if "case_ns" in full:
        result["first"] = percentiles([r["case_ns"][0] for r in runs])
        result["later"] = percentiles([v for r in runs for v in r["case_ns"][1:]])
    for key in ("model_calls", "provider_requests", "cost_microusd"):
        if key in full:
            result[key] = sum(r[key] for r in runs)
    return result


def revision():
    try:
        commit = subprocess.check_output(["git", "rev-parse", "HEAD"], stderr=subprocess.DEVNULL)
        dirty = subprocess.call(["git", "diff", "--quiet", "HEAD"]) != 0
        return commit.decode().strip() + ("-dirty" if dirty else "")
    except (FileNotFoundError, subprocess.CalledProcessError):
        return "unknown"


def measure(prefix, repeats, commands):
    timer = shutil.which("gtime") or shutil.which("time")
    if (
        timer
        and b"GNU Time" not in subprocess.run([timer, "--version"], capture_output=True, check=False).stdout
    ):
        timer = None
    inputs = Path(prefix + ".inputs.jsonl")
    with inputs.open("rb") as f:
        header = json.loads(next(f))
        count = sum(1 for _ in f)
    info = {
        "fingerprint": header["fingerprint"],
        "system": platform.platform(),
        "cpu": platform.processor() or platform.machine(),
        "revision": revision(),
    }
    if sys.platform == "linux" and Path("/proc/cpuinfo").is_file():
        for line in Path("/proc/cpuinfo").read_text().splitlines():
            if line.startswith("model name"):
                info["cpu"] = line.split(":", 1)[1].strip()
                break
    paths = {"baseline": Path(prefix + ".reference.jsonl"), "candidate": Path(prefix + ".candidate.jsonl")}
    runs = {name: [] for name in commands}
    first = {}
    with TemporaryDirectory() as tmp, open(prefix + ".samples.jsonl", "w") as samples:
        for index in range(repeats):
            for role in reversed(commands) if index % 2 else commands:
                out = paths[role] if index == 0 else Path(tmp) / "replay"
                try:
                    row = sample(commands[role], inputs, out, Path(tmp) / "usage.json", count, timer)
                    current = answers(out)
                except (ValueError, KeyError, TypeError, OSError) as error:
                    raise SystemExit(f"{role} run {index + 1} failed: {error}") from error
                if not index:
                    first[role] = current
                elif current != first[role]:
                    raise SystemExit(
                        f"{role} changed its predictions in run {index + 1}. "
                        "Use an unprofiled run for variable answers."
                    )
                runs[role].append(row)
                print(json.dumps(dict(role=role, run=index + 1, **row)), file=samples)
    info.update({k: summarize(paths[k], runs[k]) for k in commands})
    Path(prefix + ".measurements.json").write_text(json.dumps(info, indent=2) + "\n")


if __name__ == "__main__":
    prefix, repeats, *argv = sys.argv[1:]
    separator = argv.index("--")
    measure(prefix, int(repeats), {"baseline": argv[:separator], "candidate": argv[separator + 1 :]})
