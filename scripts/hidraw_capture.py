#!/usr/bin/env python3
"""Dump the Pulsar's gamepad reports from a Linux host's /dev/hidraw node.

Standard library only, so it runs on Batocera (no `hid` module, no uv there)
where `hid_capture.py` cannot. Output is one JSON object per report, a
superset of `hid_capture.py --dump-raw`, so `stick_zero_analyze.py` reads both:

    t, lx, ly, lt, rt, hat, btn, b4..b7

    scp scripts/hidraw_capture.py root@<host>:/userdata/system/
    ssh root@<host> python3 /userdata/system/hidraw_capture.py \
        --seconds 30 --out /userdata/system/runA.jsonl

Report layout (maple-protocol/src/xbox_hid.rs): report ID 1, then LX u16le[0:2],
LY u16le[2:4], RX/RY or debug bytes [4:8], LT u16le[8:10], RT u16le[10:12],
hat low nibble [12], buttons u16le [13:15]. hidraw returns the report-ID byte
in front of the payload for numbered reports (17 bytes); some stacks strip it
(16 bytes). Both are handled.

Reports arrive only on change: a still stick produces nothing, and the device
node vanishes when the Pulsar sleeps — start a run after it has reconnected.
"""
from __future__ import annotations

import argparse
import glob
import json
import os
import select
import sys
import time

REPORT_LEN = 16
REPORT_ID = 1


def _uevent(dev: str) -> dict[str, str]:
    out = {}
    try:
        with open(f"/sys/class/hidraw/{os.path.basename(dev)}/device/uevent",
                  encoding="utf-8") as fh:
            for line in fh:
                key, _, value = line.strip().partition("=")
                out[key] = value
    except OSError:
        pass
    return out


def list_hidraw() -> list[tuple[str, str]]:
    return [(dev, _uevent(dev).get("HID_NAME", "?")) for dev in sorted(glob.glob("/dev/hidraw*"))]


def identity(dev: str) -> tuple[str, str]:
    """What says a node is the same pad after a link drop, when its number may
    have changed: the Bluetooth address (`HID_UNIQ`) where the kernel gives
    one, and the name beside it."""
    ue = _uevent(dev)
    return ue.get("HID_UNIQ", "").lower(), ue.get("HID_NAME", "?")


def same_device(dev: str, want: tuple[str, str]) -> bool:
    uniq, name = identity(dev)
    return uniq == want[0] if want[0] else name == want[1]


def pick_device(match: str) -> str:
    devs = list_hidraw()
    hits = [d for d, n in devs if match.lower() in n.lower()]
    if len(hits) == 1:
        return hits[0]
    print("hidraw nodes:", file=sys.stderr)
    for d, n in devs:
        print(f"  {d}  {n}", file=sys.stderr)
    if not hits:
        sys.exit(f"no hidraw node matches {match!r}; pass --device")
    sys.exit(f"{len(hits)} nodes match {match!r}; pass --device")


def payload_of(data: bytes) -> bytes | None:
    if len(data) == REPORT_LEN + 1 and data[0] == REPORT_ID:
        return data[1:]
    if len(data) == REPORT_LEN:
        return data
    return None


def decode(p: bytes) -> dict:
    le = lambda a: int.from_bytes(p[a:a + 2], "little")  # noqa: E731
    return {
        "lx": le(0), "ly": le(2), "lt": le(8), "rt": le(10),
        "hat": p[12] & 0x0F, "btn": le(13),
        "b4": p[4], "b5": p[5], "b6": p[6], "b7": p[7],
    }


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n", 1)[0])
    ap.add_argument("--list", action="store_true", help="list hidraw nodes and exit")
    ap.add_argument("--device", help="hidraw node, e.g. /dev/hidraw2")
    ap.add_argument("--match", default="xbox", help="HID_NAME substring to pick (default xbox)")
    ap.add_argument("--seconds", type=float, default=30.0)
    ap.add_argument("--out", required=False, help="JSONL path (default: stdout)")
    args = ap.parse_args()

    if args.list:
        for d, n in list_hidraw():
            print(f"{d}  {n}")
        return 0

    dev = args.device or pick_device(args.match)
    # Reopen only this pad after a drop: with two paired, the first name match
    # may be the other one, and `--device` names a node, not a name to match.
    want = identity(dev)
    fd = os.open(dev, os.O_RDONLY | os.O_NONBLOCK)
    sink = open(args.out, "w", encoding="utf-8") if args.out else sys.stdout
    print(f"reading {dev} for {args.seconds:.0f}s", file=sys.stderr)
    t0 = time.perf_counter()
    n = 0
    last = None

    def event(name: str) -> None:
        # A link drop takes the hidraw node with it (read -> EIO). Log it as a
        # row of its own, wait for a matching node to come back, and carry on
        # with the same clock: a session with range drops is one capture.
        t = time.perf_counter() - t0
        sink.write(json.dumps({"t": round(t, 6), "event": name}, separators=(",", ":")) + "\n")
        sink.flush()
        print(f"  {t:6.2f}s -- {name}", file=sys.stderr)

    try:
        while True:
            left = args.seconds - (time.perf_counter() - t0)
            if left <= 0:
                break
            if fd is None:
                hits = [d for d, _ in list_hidraw() if same_device(d, want)]
                if hits:
                    try:
                        fd = os.open(hits[0], os.O_RDONLY | os.O_NONBLOCK)
                    except OSError:
                        fd = None
                    else:
                        event(f"reopened {hits[0]}")
                        continue
                time.sleep(min(left, 0.5))
                continue
            r, _, _ = select.select([fd], [], [], min(left, 0.05))
            if not r:
                continue
            try:
                data = os.read(fd, 64)
            except OSError:
                os.close(fd)
                fd = None
                event("lost")
                continue
            t = time.perf_counter() - t0
            p = payload_of(data)
            if p is None:
                continue
            rec = {"t": round(t, 6), **decode(p)}
            sink.write(json.dumps(rec, separators=(",", ":")) + "\n")
            n += 1
            key = (rec["lx"], rec["ly"], rec["btn"])
            if key != last:
                print(f"  {t:6.2f}s lx={rec['lx']:5d} ly={rec['ly']:5d} "
                      f"lt={rec['lt']:4d} rt={rec['rt']:4d} btn={rec['btn']:#06x}",
                      file=sys.stderr)
                last = key
    finally:
        if fd is not None:
            os.close(fd)
        if sink is not sys.stdout:
            sink.close()
    print(f"{n} reports", file=sys.stderr)
    return 0 if n else 2


if __name__ == "__main__":
    sys.exit(main())
