#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.10"
# ///
"""Read a report dump and say where the stick rests, how far it reaches, and
the implied zero offset.

Input is JSONL from `hid_capture.py --dump-raw` or `hidraw_capture.py`
(fields t, lx, ly; optionally lt, rt, btn). The firmware maps a raw Maple axis
to HID as `raw * 257`, or exactly 32768 inside the ±5 deadzone, so the raw
value is recovered from the report: a multiple of 257 is exact, 32768 means
"within 5 of 128" and is shown as `~128`.

Reports arrive only on change, so a value "holds" from its report until the
next one. The longest button-free hold is the rest candidate; its implied
offset is `128 - raw` per axis. Extremes come from the whole run.

    uv run scripts/stick_zero_analyze.py runA.jsonl runB.jsonl
"""
from __future__ import annotations

import argparse
import json
import pathlib
import sys

CENTER_HID = 32768
SCALE = 257
CENTER = 128


def raw_of(v: int) -> int | None:
    """Raw Maple axis from the HID value; None for the deadzone-clamped centre."""
    if v == CENTER_HID:
        return None
    if v % SCALE:
        return -1  # not a value this firmware produces — flag it
    return v // SCALE


def fmt(r: int | None) -> str:
    return "~128" if r is None else ("?" if r < 0 else str(r))


def load(path: pathlib.Path) -> list[dict]:
    """Report rows only; link events (`{"t", "event"}`) are read by `events`."""
    return [r for r in _rows(path) if "event" not in r]


def events(path: pathlib.Path) -> list[dict]:
    return [r for r in _rows(path) if "event" in r]


def _rows(path: pathlib.Path) -> list[dict]:
    rows = []
    with path.open(encoding="utf-8") as fh:
        for line in fh:
            line = line.strip()
            if line:
                rows.append(json.loads(line))
    return rows


def lost_times(evts: list[dict]) -> list[float]:
    """When the link dropped. `reopened` is not a break: nothing is observed
    again until the next report, which starts a hold of its own."""
    return sorted(e["t"] for e in evts if not e["event"].startswith("reopened"))


def capture_end(rows: list[dict], seconds: float | None) -> float:
    """Where the last hold ends. `hidraw_capture.py` stamps from the start of
    the capture, so its end is `seconds` — not the first report plus `seconds`:
    reports arrive only on change, and a first report 37 s into a 45 s capture
    would otherwise close on a 45 s hold that was 8 s. A dump on some other
    clock (`hid_capture.py --dump-raw` stamps absolute `perf_counter()`) does
    not say when its capture began, so it ends at its last report: the final
    hold reads short, never longer than it was seen."""
    if not seconds:
        return rows[-1]["t"]
    t0 = rows[0]["t"]
    return seconds if 0 <= t0 <= seconds else rows[-1]["t"]


def holds(rows: list[dict], t_end: float, lost: list[float] | None = None) -> list[dict]:
    """Collapse the stream into runs of one (rx, ry, buttons, triggers, D-pad) state.

    A hold stops at a link drop: the state after it was not observed, and
    counting it would turn a drop into a rest as long as the outage."""
    lost = lost or []
    out = []
    for i, r in enumerate(rows):
        state = (raw_of(r["lx"]), raw_of(r["ly"]),
                 r.get("btn", 0), r.get("lt", 0), r.get("rt", 0), r.get("hat", 0))
        t_next = rows[i + 1]["t"] if i + 1 < len(rows) else t_end
        cut = next((t for t in lost if r["t"] <= t < t_next), None)
        if cut is not None:
            t_next = cut
        if out and out[-1]["state"] == state and not out[-1]["cut"]:
            out[-1]["dur"] = t_next - out[-1]["t"]
            out[-1]["cut"] = cut is not None
            continue
        out.append({"t": r["t"], "dur": t_next - r["t"], "state": state,
                    "open": i + 1 == len(rows), "cut": cut is not None})
    return out


def endpoints(d: int) -> str:
    """Where the two ends land when every reading is shifted by `-d`.

    Rest below centre (`d` > 0) pulls everything down: right falls short and
    left clips at 0. Rest above centre mirrors it: left stops short of 0 and
    right clips at 255."""
    if d > 0:
        return f"far right reaches {255 - d}, far left clips at 0"
    return f"far left reaches {-d}, far right clips at 255"


def analyze(path: pathlib.Path, still_s: float, seconds: float | None) -> None:
    rows = load(path)
    if not rows:
        print(f"{path}: empty"); return
    t0 = rows[0]["t"]
    t_end = capture_end(rows, seconds)
    xs = [raw_of(r["lx"]) for r in rows]
    ys = [raw_of(r["ly"]) for r in rows]
    print(f"== {path.name}: {len(rows)} reports over {rows[-1]['t'] - t0:.1f} s")

    for name, vals in (("X (HID LX, right = high)", xs), ("Y (HID LY)", ys)):
        known = [v for v in vals if v is not None and v >= 0]
        n_center = sum(v is None for v in vals)
        bad = sum(v == -1 for v in vals)
        if known:
            lo, hi = min(known), max(known)
            print(f"  {name}: min {lo} ({sum(v == lo for v in known)}x)  "
                  f"max {hi} ({sum(v == hi for v in known)}x)  "
                  f"at 0: {sum(v == 0 for v in known)}  at 255: {sum(v == 255 for v in known)}  "
                  f"centre-clamped: {n_center}" + (f"  non-257-multiples: {bad}" if bad else ""))
        else:
            print(f"  {name}: never left the deadzone ({n_center} reports)")

    runs = holds(rows, t_end, lost_times(events(path)))
    # The D-pad counts as a button, as it does to the firmware's rule
    # (`buttons.any_pressed()`): hat 0 is neutral.
    quiet = [h for h in runs if h["state"][2] == 0 and h["state"][3] < 32
             and h["state"][4] < 32 and h["state"][5] == 0]
    print(f"  holds >= {still_s:.1f} s (t, dur, rawX, rawY, btn):")
    for h in runs:
        if h["dur"] >= still_s:
            rx, ry, btn, lt, rt, hat = h["state"]
            tag = " (to link lost)" if h["cut"] else (" (to end of capture)" if h["open"] else "")
            print(f"    {h['t'] - t0:6.2f}s  {h['dur']:5.1f}s  X={fmt(rx):>4} Y={fmt(ry):>4}"
                  f"  btn={btn:#06x} lt={lt} rt={rt}" + (f" hat={hat}" if hat else "") + f"{tag}")
    if quiet:
        best = max(quiet, key=lambda h: h["dur"])
        rx, ry, *_ = best["state"]
        dx = "0 (in deadzone)" if rx is None else (CENTER - rx if rx >= 0 else "?")
        dy = "0 (in deadzone)" if ry is None else (CENTER - ry if ry >= 0 else "?")
        print(f"  rest candidate: longest button-free hold {best['dur']:.1f} s at "
              f"X={fmt(rx)} Y={fmt(ry)}  -> implied offset d: X {dx}, Y {dy}")
        if isinstance(dx, int) and dx:
            print(f"    additive model predicts: {endpoints(dx)} "
                  f"(compare with the min/max above)")
    print()


SHADOW_MAGIC = 0xD0     # an ended candidate
RUNNING_MAGIC = 0xE0    # a heartbeat for the running candidate, same layout


def shadow(path: pathlib.Path, t_long_s: float, t_sat_s: float, beats: bool) -> None:
    """Decode the `stick-zero-debug` channel: report bytes 4-7 carry the
    estimator's last ended candidate (0xD0) or a heartbeat for the
    running one every 5 s (0xE0) — layout: firmware `publish_stick_zero`.
    One row per distinct payload; the toggle bit separates identical ones.
    A heartbeat with no ended row after it is a candidate still running when
    the capture stopped; it is counted with its last beaten duration."""
    rows = load(path)
    if not rows:
        print(f"{path}: empty"); return
    t0 = rows[0]["t"]
    cands, heartbeats, last, unmarked, pending = [], [], None, 0, None
    for r in rows:
        b4, b5, b6, b7 = r.get("b4", 0), r.get("b5", 0), r.get("b6", 0), r.get("b7", 0)
        mark = b7 & 0xF0
        if mark not in (SHADOW_MAGIC, RUNNING_MAGIC):
            unmarked += 1
            continue
        key = (b4, b5, b6, b7)
        if key == last:
            continue
        last = key
        if b4 == 0:
            continue  # the untouched 0xD0 payload before the first candidate
        # Byte 5 is the firmware's `stick_x`, byte 6 its `stick_y` — and the
        # HID path maps `stick_y` to HID X (horizontal). Label by HID axis so
        # the offsets line up with lx/ly in the same dump.
        y = b5 - 256 if b5 >= 128 else b5
        x = b6 - 256 if b6 >= 128 else b6
        row = {"t": r["t"] - t0, "dur": b4 / 4, "x": x, "y": y,
               "armed": bool(b7 & 1), "adopted": bool(b7 & 2),
               "saturated": bool(b7 & 4), "running": mark == RUNNING_MAGIC}
        if row["running"]:
            heartbeats.append(row)
            pending = row
        else:
            cands.append(row)
            pending = None
    if pending is not None:
        # Still running at the end of the capture: keep it, at the length its
        # last beat reported (an under-estimate by up to one period).
        cands.append({**pending, "running": False, "open": True})
        heartbeats.remove(pending)
    n_open = sum(c.get("open", False) for c in cands)
    print(f"== {path.name}: {len(rows)} reports over {rows[-1]['t'] - t0:.1f} s, "
          f"{len(cands)} candidates" + (f" ({n_open} still running at the end)" if n_open else "")
          + (f", {len(heartbeats)} heartbeats" if heartbeats else "")
          + (f", {unmarked} reports without the 0xD0/0xE0 mark "
             f"(not a stick-zero-debug build, or the right stick moved)" if unmarked else ""))
    marks = [{"t": e["t"] - t0, "event": e["event"]} for e in events(path)]
    print("  ended at   dur   HID X/Y off  flags" + ("   (~ = heartbeat, still running)" if beats else ""))
    listed = cands + marks + (heartbeats if beats else [])
    for c in sorted(listed, key=lambda r: r["t"]):
        if "event" in c:
            print(f"  {c['t']:7.2f}s  -- link {c['event']}")
            continue
        flags = " ".join(f for f, on in (("armed", c["armed"]), ("ADOPTED", c["adopted"]),
                                         ("saturated", c["saturated"])) if on)
        would = "  <- production would adopt" if c["armed"] and c["adopted"] else ""
        # Past t_long with neither flag the rule held it back: the channel does
        # not say whether as NotLonger (an earlier adoption out-rests it) or
        # Unarmed; both leave the stick alone.
        if c["dur"] >= t_long_s and not c["adopted"] and not c["saturated"]:
            flags += " held back"
        tag = "~" if c["running"] else (">" if c.get("open") else " ")
        tail = "  (still running at capture end)" if c.get("open") else ""
        print(f"  {c['t']:7.2f}s {tag}{c['dur']:5.2f}s  {c['x']:+4d}/{c['y']:+4d}  {flags}{would}{tail}")
    if cands:
        held = [c for c in cands if not c["saturated"] and (abs(c["x"]) >= 5 or abs(c["y"]) >= 5)]
        neutral = [c for c in cands if abs(c["x"]) < 5 and abs(c["y"]) < 5]
        print(f"  longest off-centre, unsaturated: "
              f"{max((c['dur'] for c in held), default=0):.2f} s  "
              f"(t_long {t_long_s:.0f} s; {sum(c['dur'] >= t_long_s for c in held)} at or over)")
        sat = [c for c in cands if c["saturated"]]
        print(f"  saturated (at a stop): {len(sat)}, longest "
              f"{max((c['dur'] for c in sat), default=0):.2f} s "
              f"(t_saturated {t_sat_s:.0f} s; {sum(c['dur'] >= t_sat_s for c in sat)} at or over)")
        print(f"  longest neutral: {max((c['dur'] for c in neutral), default=0):.2f} s; "
              f"production would adopt: {sum(c['armed'] and c['adopted'] for c in cands)}; "
              f"armed at end: {sum(c['armed'] for c in cands)} of {len(cands)}")
    print()


def rate(path: pathlib.Path, gap_ms: float) -> None:
    """Report cadence over a capture taken while the stick was kept moving —
    the Batocera-side stand-in for `hid_capture.py`'s rate analysis. Reports
    arrive on change, so this only means something while the stick moves."""
    rows = load(path)
    if len(rows) < 3:
        print(f"{path}: too few reports ({len(rows)})"); return
    ts = [r["t"] for r in rows]
    span = ts[-1] - ts[0]
    d = sorted((b - a) * 1000 for a, b in zip(ts, ts[1:]))
    n = len(d)
    q = lambda p: d[min(n - 1, int(n * p))]
    print(f"== {path.name}: {len(rows)} reports over {span:.1f} s = {len(rows) / span:.1f}/s;"
          f" interval median {q(.5):.1f} ms  IQR {q(.75) - q(.25):.1f}  p90 {q(.9):.1f}"
          f"  p99 {q(.99):.1f}  max {d[-1]:.1f};  gaps > {gap_ms:.0f} ms: {sum(x > gap_ms for x in d)}")


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("files", nargs="+", type=pathlib.Path)
    ap.add_argument("--still", type=float, default=1.0,
                    help="minimum hold to list, seconds (default 1.0)")
    ap.add_argument("--seconds", type=float,
                    help="capture length, so the final hold's duration is known")
    ap.add_argument("--shadow", action="store_true",
                    help="decode the stick-zero-debug channel (bytes 4-7) instead")
    ap.add_argument("--t-long", type=float, default=10.0,
                    help="t_long to count candidates against, seconds (default 10)")
    ap.add_argument("--t-saturated", type=float, default=15.0,
                    help="t_saturated: stop holds at or over this would be adopted (default 15)")
    ap.add_argument("--no-beats", action="store_true",
                    help="with --shadow, hide the 0xE0 heartbeat rows (they still close an open candidate)")
    ap.add_argument("--rate", action="store_true",
                    help="report cadence of a capture taken with the stick moving")
    ap.add_argument("--gap-ms", type=float, default=60.0,
                    help="with --rate, count inter-report gaps above this (default 60)")
    args = ap.parse_args()
    for f in args.files:
        if args.shadow:
            shadow(f, args.t_long, args.t_saturated, not args.no_beats)
        elif args.rate:
            rate(f, args.gap_ms)
        else:
            analyze(f, args.still, args.seconds)
    return 0


if __name__ == "__main__":
    sys.exit(main())
