#!/usr/bin/env python3
"""Decode the LE bits of a btsnoop capture that BlueZ 5.84's cut-down hcidump drops.

We care about four things and nothing else:
  - how the link was established and with what parameters
  - every connection-parameter request, from either side, and its answer
  - every disconnect, with its reason code
  - PHY changes, which move the link budget and so bear on a range fault
"""
import struct
import sys
import datetime

EPOCH_DELTA = 0x00E03AB44A676000  # btsnoop µs (year 0) -> µs since 2000-01-01
Y2K_UNIX = 946_684_800              # ...and 2000-01-01 -> Unix seconds (BlueZ's writer)

DISCONNECT_REASON = {
    0x05: "Authentication Failure",
    0x08: "Connection Timeout (supervision timer expired — link died on air)",
    0x13: "Remote User Terminated (the peer hung up deliberately)",
    0x14: "Remote Device Terminated: Low Resources",
    0x15: "Remote Device Terminated: Power Off",
    0x16: "Local Host Terminated (this host hung up)",
    0x1A: "Unsupported Remote Feature",
    0x22: "LMP/LL Response Timeout",
    0x28: "Instant Passed",
    0x3B: "Unacceptable Connection Parameters",
    0x3D: "MIC Failure",
    0x3E: "Connection Failed to be Established",
}

PHY = {1: "1M", 2: "2M", 3: "Coded"}

CPUR_RESULT = {0x0000: "ACCEPTED", 0x0001: "REJECTED"}


def ts(us):
    return datetime.datetime.fromtimestamp((us - EPOCH_DELTA) / 1e6 + Y2K_UNIX).strftime("%H:%M:%S.%f")[:-3]


def params(interval, latency, timeout):
    return (f"interval {interval * 1.25:.2f} ms, latency {latency}, "
            f"supervision timeout {timeout * 10} ms")


def records(path):
    with open(path, "rb") as fh:
        blob = fh.read()
    assert blob[:8] == b"btsnoop\0", "not a btsnoop file"
    off = 16
    while off + 24 <= len(blob):
        olen, ilen, flags, _drops, when = struct.unpack_from(">IIIIq", blob, off)
        off += 24
        payload = blob[off:off + ilen]
        off += ilen
        if len(payload) < ilen:
            break
        yield when, flags, payload


def decode(path):
    for when, flags, pkt in records(path):
        if not pkt:
            continue
        kind, body = pkt[0], pkt[1:]
        t = ts(when)

        if kind == 0x04 and body:  # HCI event
            code, plen, data = body[0], body[1], body[2:]

            if code == 0x05 and len(data) >= 4:  # Disconnection Complete
                _status, handle, reason = data[0], struct.unpack_from("<H", data, 1)[0], data[3]
                why = DISCONNECT_REASON.get(reason, f"unknown 0x{reason:02x}")
                print(f"{t}  *** DISCONNECT  handle 0x{handle:04x}  reason 0x{reason:02x} — {why}")

            elif code == 0x3E and data:  # LE Meta
                sub, d = data[0], data[1:]

                if sub == 0x01 and len(d) >= 18:  # LE Connection Complete
                    status, handle, role = d[0], struct.unpack_from("<H", d, 1)[0], d[3]
                    addr = ":".join(f"{b:02X}" for b in reversed(d[5:11]))
                    iv, lat, to = struct.unpack_from("<HHH", d, 11)
                    print(f"{t}  CONNECTED  {addr}  handle 0x{handle:04x}  "
                          f"role {'central' if role == 0 else 'peripheral'}  status 0x{status:02x}")
                    print(f"{t}      -> {params(iv, lat, to)}")

                elif sub == 0x0A and len(d) >= 30:  # LE Enhanced Connection Complete
                    status, handle, role = d[0], struct.unpack_from("<H", d, 1)[0], d[3]
                    addr = ":".join(f"{b:02X}" for b in reversed(d[5:11]))
                    iv, lat, to = struct.unpack_from("<HHH", d, 23)
                    print(f"{t}  CONNECTED  {addr}  handle 0x{handle:04x}  "
                          f"role {'central' if role == 0 else 'peripheral'}  status 0x{status:02x}")
                    print(f"{t}      -> {params(iv, lat, to)}")

                elif sub == 0x03 and len(d) >= 9:  # LE Connection Update Complete
                    status, handle = d[0], struct.unpack_from("<H", d, 1)[0]
                    iv, lat, to = struct.unpack_from("<HHH", d, 3)
                    print(f"{t}  CONN UPDATE APPLIED  handle 0x{handle:04x}  status 0x{status:02x}")
                    print(f"{t}      -> {params(iv, lat, to)}")

                elif sub == 0x06 and len(d) >= 10:  # LE Remote Conn Param Request
                    handle = struct.unpack_from("<H", d, 0)[0]
                    imin, imax, lat, to = struct.unpack_from("<HHHH", d, 2)
                    print(f"{t}  PEER ASKS (LL) handle 0x{handle:04x}: "
                          f"{imin * 1.25:.2f}–{imax * 1.25:.2f} ms, latency {lat}, timeout {to * 10} ms")

                elif sub == 0x0C and len(d) >= 5:  # LE PHY Update Complete
                    handle = struct.unpack_from("<H", d, 1)[0]
                    print(f"{t}  PHY UPDATE  handle 0x{handle:04x}  "
                          f"tx {PHY.get(d[3], d[3])}  rx {PHY.get(d[4], d[4])}")

        elif kind == 0x02 and len(body) >= 8:  # ACL — look for LE signalling (CID 0x0005)
            handle_flags, _dlen = struct.unpack_from("<HH", body, 0)
            handle = handle_flags & 0x0FFF
            l2len, cid = struct.unpack_from("<HH", body, 4)
            if cid != 0x0005:
                continue
            sig = body[8:8 + l2len]
            if len(sig) < 4:
                continue
            code = sig[0]
            if code == 0x12 and len(sig) >= 12:  # Conn Param Update Request
                imin, imax, lat, to = struct.unpack_from("<HHHH", sig, 4)
                print(f"{t}  PULSAR ASKS (L2CAP) handle 0x{handle:04x}: "
                      f"{imin * 1.25:.2f}–{imax * 1.25:.2f} ms, latency {lat}, timeout {to * 10} ms")
            elif code == 0x13 and len(sig) >= 6:  # Conn Param Update Response
                result = struct.unpack_from("<H", sig, 4)[0]
                print(f"{t}  HOST ANSWERS handle 0x{handle:04x}: "
                      f"{CPUR_RESULT.get(result, f'0x{result:04x}')}")


if __name__ == "__main__":
    decode(sys.argv[1])
