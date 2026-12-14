#!/usr/bin/env python3
"""Record continuous AluminOS screenshots into MP4 video, detect black flicker,
stream the kernel journal in parallel, and optionally probe input responsiveness.
"""
import argparse
import json
from pathlib import Path
import subprocess
import sys
import threading
import time

from PIL import Image

import remote_control as rc


def dark_pixel_fraction(rgb: bytes, w: int, h: int, step: int = 4) -> float:
    """Estimate fraction of near-black pixels (r,g,b < 8) using strided sampling."""
    dark = 0
    total = 0
    stride = w * 3
    for y in range(0, h, step):
        row = y * stride
        for x in range(0, w, step):
            idx = row + x * 3
            if rgb[idx] < 8 and rgb[idx + 1] < 8 and rgb[idx + 2] < 8:
                dark += 1
            total += 1
    return dark / total if total else 0.0


def detect_flicker_indices(dark_fractions: list[float], spike_threshold: float = 0.025) -> list[dict]:
    """Flag frames whose near-black area spikes sharply compared to adjacent frames."""
    hits = []
    n = len(dark_fractions)
    for i in range(n):
        neighbors = []
        if i > 0:
            neighbors.append(dark_fractions[i - 1])
        if i + 1 < n:
            neighbors.append(dark_fractions[i + 1])
        if not neighbors:
            continue
        baseline = min(neighbors)
        delta = dark_fractions[i] - baseline
        if delta >= spike_threshold:
            hits.append({"frame": i, "dark_fraction": round(dark_fractions[i], 4), "delta": round(delta, 4)})
    return hits


def parse_status_fields(text: str) -> dict:
    fields = {}
    for token in text.split():
        if "=" in token:
            k, v = token.split("=", 1)
            fields[k] = v
    return fields


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("peer", help="guest IPv4:port")
    parser.add_argument("--key", type=Path, required=True)
    parser.add_argument("--out-dir", type=Path, required=True)
    parser.add_argument("--seconds", type=float, default=15.0)
    parser.add_argument("--interval", type=float, default=0.15, help="minimum seconds between frames")
    parser.add_argument("--timeout", type=float, default=5.0)
    parser.add_argument("--probe-input", action="store_true", help="send pointer/key probes mid-recording")
    args = parser.parse_args()

    out_dir = args.out_dir
    frames_dir = out_dir / "frames"
    frames_dir.mkdir(parents=True, exist_ok=True)
    journal_path = out_dir / "journal.log"

    key = args.key.read_bytes()
    if len(key) != 32:
        raise SystemExit("key must be 32 bytes")
    host, port = args.peer.rsplit(":", 1)
    peer = (host, int(port))
    paths = rc.MonitorPeers([peer], key, timeout=args.timeout)

    stop = threading.Event()
    journal_errors = []

    def follow_journal():
        cursor = 0
        jpaths = rc.MonitorPeers([peer], key, timeout=args.timeout)
        with journal_path.open("ab") as log_file:
            while not stop.is_set():
                try:
                    payload = jpaths.query("journal", cursor=cursor)
                    text, fatal = rc.decode_journal(payload)
                    if text:
                        log_file.write(text)
                        log_file.flush()
                        cursor += len(text)
                    if fatal:
                        journal_errors.append("fatal-journal-flag")
                        break
                except Exception as exc:
                    journal_errors.append(f"{time.monotonic():.2f}:{exc}")
                    time.sleep(0.5)
                    continue
                time.sleep(0.25)

    journal_thread = threading.Thread(target=follow_journal, daemon=True)
    journal_thread.start()

    status_before = None
    status_after = None
    capture_errors = []
    frame_meta = []
    dark_fractions = []
    input_probed = False
    start = time.monotonic()
    deadline = start + args.seconds

    try:
        status_before = paths.query("status").decode("utf-8", errors="replace")
    except Exception as exc:
        capture_errors.append(f"status-before:{exc}")

    idx = 0
    while time.monotonic() < deadline:
        t0 = time.monotonic()
        elapsed = t0 - start
        if args.probe_input and not input_probed and elapsed >= args.seconds * 0.35:
            input_probed = True
            for x, y in ((18000, 18000), (26000, 22000), (34000, 26000)):
                try:
                    paths.query("pointer", pointer=(x, y, 0))
                except Exception as exc:
                    capture_errors.append(f"pointer:{exc}")
            try:
                paths.query("keypress", keypress=rc.keypress_report("esc"))
            except Exception as exc:
                capture_errors.append(f"keypress:{exc}")
        try:
            payload = paths.query("screenshot")
            w, h, orig_w, orig_h, rgb = rc.decode_screenshot(payload)
            frac = dark_pixel_fraction(rgb, w, h)
            dark_fractions.append(frac)
            frame_path = frames_dir / f"frame-{idx:04d}.png"
            Image.frombytes("RGB", (w, h), rgb).save(frame_path, compress_level=1)
            frame_meta.append({
                "frame": idx,
                "t": round(elapsed, 3),
                "size": [w, h],
                "orig": [orig_w, orig_h],
                "dark_fraction": round(frac, 4),
            })
            idx += 1
        except Exception as exc:
            capture_errors.append(f"frame-{idx}@{elapsed:.2f}s:{exc}")
            if len(capture_errors) >= 5:
                break
        spent = time.monotonic() - t0
        if spent < args.interval:
            time.sleep(args.interval - spent)

    try:
        status_after = paths.query("status").decode("utf-8", errors="replace")
    except Exception as exc:
        capture_errors.append(f"status-after:{exc}")

    stop.set()
    journal_thread.join(timeout=2.0)

    flicker = detect_flicker_indices(dark_fractions)
    video_path = out_dir / "capture.mp4"
    video_ok = False
    if idx >= 2:
        fps = max(1.0, round(idx / max(0.5, time.monotonic() - start), 2))
        proc = subprocess.run(
            [
                "ffmpeg", "-y", "-loglevel", "error",
                "-framerate", str(fps),
                "-i", str(frames_dir / "frame-%04d.png"),
                "-vf", "scale=trunc(iw/2)*2:trunc(ih/2)*2",
                "-c:v", "libx264", "-pix_fmt", "yuv420p", "-crf", "20",
                str(video_path),
            ],
            capture_output=True,
            text=True,
        )
        video_ok = proc.returncode == 0
        if not video_ok:
            capture_errors.append(f"ffmpeg:{proc.stderr.strip()}")

    before_fields = parse_status_fields(status_before or "")
    after_fields = parse_status_fields(status_after or "")
    report = {
        "frames": idx,
        "video": str(video_path) if video_ok else None,
        "journal": str(journal_path),
        "flicker_events": flicker,
        "capture_errors": capture_errors,
        "journal_errors": journal_errors[:10],
        "input_probed": input_probed,
        "input_redraws_before": before_fields.get("input-redraws-presented"),
        "input_redraws_after": after_fields.get("input-redraws-presented"),
        "status_before": status_before,
        "status_after": status_after,
        "frame_meta": frame_meta,
    }
    (out_dir / "report.json").write_text(json.dumps(report, indent=2) + "\n")
    print(json.dumps({
        "frames": idx,
        "video": report["video"],
        "flicker_count": len(flicker),
        "flicker_events": flicker[:5],
        "capture_errors": capture_errors[:5],
        "input_redraws_before": report["input_redraws_before"],
        "input_redraws_after": report["input_redraws_after"],
        "report": str(out_dir / "report.json"),
    }, indent=2))
    return 0 if idx >= 2 and not capture_errors else 1


if __name__ == "__main__":
    sys.exit(main())
