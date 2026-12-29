#!/usr/bin/env python3
"""Measure display-link updates in real presentation time. See docs/reference/TESTING.md."""
import argparse
import json
import math
import os
from pathlib import Path
import subprocess
import sys
import time

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from mcpclient import Mcp, X86SIM  # noqa: E402

APP = "com.x86sim.test.RecordMotion"


def read_id(row):
    if len(row) != 18 or row[0] - row[1] < 100:
        raise ValueError("Missing counter. Keep the entire strip visible.")
    threshold = (row[0] + row[1]) / 2
    if any(abs(v - threshold) < 25 for v in row[2:]):
        raise ValueError("Ambiguous counter bit")
    return sum(1 << i for i, v in enumerate(row[2:]) if v > threshold)


def metrics(times, ids):
    if not times or len(times) != len(ids):
        raise ValueError("Missing frame or timestamp")
    gaps = sorted(1000 * (b - a) for a, b in zip(times, times[1:]))
    steps = [(b - a) & 0xffff for a, b in zip(ids, ids[1:])]
    if gaps and (gaps[0] <= 0 or max(steps) > 32767):
        raise ValueError("Non-monotonic timestamps or counter discontinuity")
    changes = len(steps) - steps.count(0)
    return dict(frames=len(ids), repeats=steps.count(0), skipped=sum(steps) - changes,
                updates_per_s=round(changes / (times[-1] - times[0]), 3) if gaps else None,
                p95_gap_ms=round(gaps[math.ceil(.95 * len(gaps)) - 1], 2) if gaps else None,
                max_gap_ms=round(gaps[-1], 2) if gaps else None)


def analyze(path):
    # Decode order may differ from display order. Read actual frame PTS and never resample to a nominal FPS.
    probe = subprocess.check_output(["ffprobe", "-v", "error", "-select_streams", "v:0", "-show_entries",
                                     "frame=pts_time:stream=width,height,duration,codec_name", "-of", "json", path])
    data = json.loads(probe)
    stream = data["streams"][0]
    if (stream["width"], stream["height"]) != (1206, 2622):
        raise ValueError("Expected a native 1206 x 2622 portrait recording")
    pts = [float(frame["pts_time"]) for frame in data["frames"]]
    raw = subprocess.check_output([
        "ffmpeg", "-v", "error", "-xerror", "-threads", "4", "-i", path, "-map", "0:v:0",
        "-vf", "crop=1080:60:62:360,scale=18:1:flags=neighbor,format=gray",
        "-fps_mode", "passthrough", "-enc_time_base", "1:1000000", "-f", "rawvideo", "-"])
    ids = [read_id(raw[i:i+18]) for i in range(0, len(raw), 18)]
    return {**stream, **metrics(pts, ids)}


def host():
    stats = [int(x) for x in Path("/proc/stat").read_text().splitlines()[0].split()[1:9]]
    free = next(int(x.split()[1]) for x in Path("/proc/meminfo").read_text().splitlines() if x.startswith("MemAvailable:"))
    return sum(stats), stats[3] + stats[4], free // 1024


def capture(client, mode, path, secs):
    client.ok("app_terminate", bundle_id=APP, after="none")
    client.ok("app_launch", bundle_id=APP, args=["--still"] if mode == "static" else [], after="none")
    time.sleep(3)
    total, idle, before = host()
    taps = 0
    if mode == "actions":
        client.ok("sim_record_video", path=str(path), action="start", max_secs=secs + 10)
        try:
            until = time.monotonic() + secs
            while time.monotonic() < until:
                client.ok("tap", x=180, y=280, after="none")
                taps += 1
                time.sleep(.25)
        finally:
            _, recording = client.ok("sim_record_video", action="stop")
    else:
        _, recording = client.ok("sim_record_video", path=str(path), secs=secs)
    end, rest, after = host()
    return dict(mode=mode, taps=taps, recording=recording, requested_s=secs, cpu_busy_pct=round(
        100 * (1 - (rest - idle) / (end - total)), 2), load_1m=os.getloadavg()[0], available_mib=[before, after])


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("clips", nargs="*", type=Path)
    parser.add_argument("--phone")
    parser.add_argument("--app", type=Path)
    parser.add_argument("--mcp", default=X86SIM)
    parser.add_argument("--out", type=Path)
    parser.add_argument("--repeat", type=int, default=2)
    args = parser.parse_args()
    if args.clips and not args.phone:
        for clip in args.clips:
            print(json.dumps(dict(path=str(clip), **analyze(clip.resolve()))), flush=True)
        return
    if args.clips or not args.phone or not args.out or not args.app or args.repeat < 1:
        parser.error("provide clips or --phone NAME --app PATH --out NEW_DIR and a positive repeat count")
    out = args.out.resolve()
    out.mkdir(parents=True)
    with (out / "mcp.log").open("w") as log, (out / "results.jsonl").open("w") as results:
        client = Mcp(args.mcp, args.phone, log, timeout=100)
        try:
            client.ok("app_install", path=str(args.app.resolve()))
            for run in range(args.repeat):
                for mode, secs in [("short", 10), ("sustained", 30), ("actions", 10), ("static", 5)]:
                    path = out / f"{run}-{mode}.mp4"
                    sample = capture(client, mode, path, secs)
                    line = json.dumps(dict(path=str(path), **sample, **analyze(path)))
                    print(line, file=results, flush=True)
                    print(line, flush=True)
        finally:
            client.close()


if __name__ == "__main__":
    main()
