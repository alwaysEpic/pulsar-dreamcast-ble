#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.10"
# dependencies = ["hidapi>=0.14"]
# ///
"""Send the Xbox BLE rumble Output report (ID 3) to a connected Pulsar, then stop it.

    uv run scripts/rumble_send.py --list
    uv run scripts/rumble_send.py --address 02:44:43:00:00:01 --level 50 --seconds 2
    uv run scripts/rumble_send.py --address 02:44:43:00:00:01 --raw-duty 70 --pwm-khz 1
    uv run scripts/rumble_send.py --address 02:44:43:00:00:01 --raw-duty 100 --pulse-hz 6

Select the unit by its Bluetooth address. hidapi's list order changes between
runs, so selecting by index reaches the wrong controller; with more than one gamepad connected this refuses to guess. The
address is matched through `ioreg`: the IORegistry node carrying
`DeviceAddress`, and the HID service under it whose entry ID is hidapi's
`DevSrvsID:` path. `--list` shows each path's address without sending anything.

What the firmware does with a report:
- `--level N`: a host level, the strongest magnitude, 0-100 through the
  drive rule (20-40 % duty, a 30 ms kick from rest, 20 kHz); levels above 100
  are 100.
- `--raw-duty N` (a `rumble-tune` bench build only): sets enable-mask bit 7 and
  overrides the rule — byte 1 the raw duty 0-255, the duration byte the PWM kHz,
  the start-delay byte the pulse rate in Hz, the loop-count byte the kick in
  5 ms units. A build without `rumble-tune` reads the same report as level N.

It holds whatever it was last sent, so this always sends an explicit stop.
CN3 switches the +5V rail: raw duty above about 150 (59 %) overdrives a single
3 V motor, and 255 puts nearly 5 V across it.
"""
import argparse
import plistlib
import re
import subprocess
import sys
import time

REPORT_ID = 0x03
ENABLE_ALL = 0x0F
TUNE_FLAG = 0x80
KICK_UNIT_MS = 5
PWM_KHZ_MAX = 25
RAW_DUTY_WARN = 150
# Pulsar's two BLE identities (src/ble/profile.rs): the Xbox profile and the
# generic one. A device with neither and no gamepad usage is not a candidate —
# the Microsoft VID alone would admit a Microsoft mouse as "the one gamepad".
PULSAR_IDS = {(0x045E, 0x0B20), (0x1209, 0xDC01)}

STOP = [REPORT_ID, 0x00, 0, 0, 0, 0, 0, 0, 0]


def host_report(level):
    """A host rumble report: all four magnitudes at `level` (0-255 on the wire)."""
    level = max(0, min(255, level))
    return [REPORT_ID, ENABLE_ALL, level, level, level, level, 0xFF, 0x00, 0x00]


def tune_report(raw_duty, pwm_khz=20, pulse_hz=0, kick_ms=0):
    """A tuning report for a `rumble-tune` build, and the kick it actually carries."""
    if not 0 <= raw_duty <= 255:
        raise ValueError(f"raw duty {raw_duty} is outside 0-255")
    if not 1 <= pwm_khz <= PWM_KHZ_MAX:
        raise ValueError(f"PWM {pwm_khz} kHz is outside 1-{PWM_KHZ_MAX}")
    if not 0 <= pulse_hz <= 255:
        raise ValueError(f"pulse rate {pulse_hz} Hz is outside 0-255")
    units = round(kick_ms / KICK_UNIT_MS)
    if not 0 <= units <= 255:
        raise ValueError(f"kick {kick_ms} ms is outside 0-{255 * KICK_UNIT_MS}")
    report = [REPORT_ID, TUNE_FLAG | ENABLE_ALL, raw_duty, 0, 0, 0, pwm_khz, pulse_hz, units]
    return report, units * KICK_UNIT_MS


def normalize_address(value):
    """"02:44:43:00:00:01", "02-44-43-00-00-01" or 6 raw bytes -> "02:44:43:00:00:01"."""
    if isinstance(value, (bytes, bytearray)):
        digits = value.hex()
    elif isinstance(value, str):
        digits = re.sub(r"[^0-9a-fA-F]", "", value)
    else:
        return None
    if len(digits) != 12:
        return None
    digits = digits.upper()
    return ":".join(digits[i:i + 2] for i in range(0, 12, 2))


def reversed_address(address):
    return ":".join(reversed(address.split(":")))


def addresses_by_entry_id(roots):
    """Map each IORegistry entry ID to the `DeviceAddress` of it or its nearest ancestor.

    `roots` is the parsed `ioreg -a -l -r -k DeviceAddress` plist. The HID
    service hidapi opens may carry the address itself or sit under the node
    that does, so every entry in each subtree inherits it.
    """
    found = {}

    def walk(node, address):
        address = normalize_address(node.get("DeviceAddress")) or address
        entry_id = node.get("IORegistryEntryID")
        if address and isinstance(entry_id, int):
            found[entry_id] = address
        for child in node.get("IORegistryEntryChildren", []):
            walk(child, address)

    for root in roots:
        walk(root, None)
    return found


def entry_id_of(path):
    """hidapi's macOS path `DevSrvsID:<id>` -> id, or None for any other form."""
    if isinstance(path, (bytes, bytearray)):
        path = path.decode(errors="replace")
    match = re.fullmatch(r"DevSrvsID:(\d+)", path)
    return int(match.group(1)) if match else None


def address_of(path, by_entry):
    entry_id = entry_id_of(path)
    return by_entry.get(entry_id) if entry_id is not None else None


def paths_for_address(target, paths, by_entry):
    """The listed paths whose address is `target`, in either byte order."""
    target = normalize_address(target)
    if target is None:
        raise ValueError("a Bluetooth address is six bytes, e.g. 02:44:43:00:00:01")
    wanted = {target, reversed_address(target)}
    return [p for p in paths if address_of(p, by_entry) in wanted]


def ioreg_addresses():
    try:
        out = subprocess.run(
            ["ioreg", "-a", "-l", "-r", "-k", "DeviceAddress"],
            check=True, capture_output=True,
        ).stdout
    except (OSError, subprocess.CalledProcessError) as e:
        print(f"ioreg failed ({e}); addresses unavailable", file=sys.stderr)
        return {}
    if not out.strip():
        return {}
    roots = plistlib.loads(out)
    return addresses_by_entry_id(roots if isinstance(roots, list) else [roots])


def is_candidate(d):
    """A gamepad by usage, or a device presenting one of Pulsar's identities."""
    gamepad = d.get("usage_page") == 0x01 and d.get("usage") == 0x05
    return gamepad or (d.get("vendor_id"), d.get("product_id")) in PULSAR_IDS


def gamepads(hid):
    seen = set()
    for d in hid.enumerate():
        if not is_candidate(d):
            continue
        if d["path"] in seen:
            continue
        seen.add(d["path"])
        yield d


def choose(devs, by_entry, args):
    """The one device to send to, or None after saying why not."""
    if args.address:
        try:
            matches = paths_for_address(args.address, [d["path"] for d in devs], by_entry)
        except ValueError as e:
            print(e)
            return None
        if len(matches) != 1:
            print(f"{args.address}: {len(matches)} matching gamepads; sending nothing")
            return None
        return next(d for d in devs if d["path"] == matches[0])
    if len(devs) > 1:
        print(f"{len(devs)} gamepads connected; pass --address (the list order is not stable)")
        return None
    if args.index not in (None, 0):
        print(f"--index {args.index} with one gamepad connected; sending nothing")
        return None
    return devs[0]


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--list", action="store_true", help="list gamepads and their addresses, send nothing")
    ap.add_argument("--address", help="Bluetooth address of the unit, e.g. 02:44:43:00:00:01")
    ap.add_argument("--index", type=int, help="deprecated: only accepted with one gamepad connected")
    ap.add_argument("--level", type=int, default=100,
                    help="host level, 0-100 (the drive rule)")
    ap.add_argument("--seconds", type=float, default=2.0)
    tune = ap.add_argument_group("tuning channel (a rumble-tune bench build only)")
    tune.add_argument("--raw-duty", type=int, help="raw duty 0-255, bypassing the rule")
    tune.add_argument("--pwm-khz", type=int, default=20, help=f"PWM frequency, 1-{PWM_KHZ_MAX} kHz (default 20)")
    tune.add_argument("--pulse-hz", type=int, default=0, help="pulse at 50%% on-time; 0 is steady (default)")
    tune.add_argument("--kick-ms", type=int, default=0, help="full-duty kick at each start, in 5 ms steps (default 0)")
    args = ap.parse_args()

    if args.raw_duty is None:
        if args.pwm_khz != 20 or args.pulse_hz or args.kick_ms:
            ap.error("--pwm-khz, --pulse-hz and --kick-ms ride the tuning channel: add --raw-duty")
        on = host_report(args.level)
        what = f"level {on[2]}"
    else:
        try:
            on, kick_ms = tune_report(args.raw_duty, args.pwm_khz, args.pulse_hz, args.kick_ms)
        except ValueError as e:
            ap.error(str(e))
        what = (f"raw duty {args.raw_duty} ({args.raw_duty * 100 // 255} %), {args.pwm_khz} kHz, "
                + (f"pulsed at {args.pulse_hz} Hz" if args.pulse_hz else "steady")
                + f", kick {kick_ms} ms")
        if args.raw_duty > RAW_DUTY_WARN:
            print(f"warning: raw duty {args.raw_duty} overdrives a single 3 V motor on CN3", file=sys.stderr)

    import hid  # here, not at the top: the report and address helpers test without it

    by_entry = ioreg_addresses()
    devs = list(gamepads(hid))
    for i, d in enumerate(devs):
        path = d["path"].decode(errors="replace") if isinstance(d["path"], bytes) else d["path"]
        print(f"[{i}] {address_of(d['path'], by_entry) or 'address unknown':17} {path} "
              f"{d['vendor_id']:04x}:{d['product_id']:04x} {d.get('product_string')!r}")
    if args.list:
        return 0
    if not devs:
        print("no gamepad found")
        return 1
    dev = choose(devs, by_entry, args)
    if dev is None:
        return 1

    h = hid.device()
    h.open_path(dev["path"])
    stopped = False
    try:
        n = h.write(on)
        print(f"rumble on, {what}: write returned {n}" + ("" if n > 0 else f" ({h.error()})"))
        sent = n > 0
        if sent:
            time.sleep(max(0.0, args.seconds))
    finally:
        n = h.write(STOP)
        stopped = n > 0
        print(f"rumble off: write returned {n}" + ("" if stopped else f" ({h.error()})"))
        h.close()
    if not stopped:
        # The firmware holds the last command it got, so this one matters most.
        print("STOP WAS NOT DELIVERED: the motor may still be running. Power the unit "
              "down or send `--level 0` again.", file=sys.stderr)
        return 2
    return 0 if sent else 1


if __name__ == "__main__":
    sys.exit(main())
