# SPDX-License-Identifier: GPL-3.0-or-later
"""The sender reaches the unit it was asked for, with the report the firmware decodes.

hidapi's list order changes between runs, so a sender that picks by index
reaches the wrong controller. Selection is by
Bluetooth address through `ioreg`, and these hold it to refusing rather than
guessing. The report layout is the contract with
`maple_protocol::motor_drive::decode_report`.
"""
import pytest

import rumble_send as rs

UNIT = "02:44:43:00:00:01"
OTHER = "02:44:43:00:00:02"


def tree(address, hid_entry, under_child=True):
    """One `ioreg -r -k DeviceAddress` root with the HID service at `hid_entry`."""
    hid_node = {"IORegistryEntryID": hid_entry, "IOObjectClass": "AppleUserHIDDevice"}
    if under_child:
        return {"IORegistryEntryID": hid_entry - 1, "DeviceAddress": address,
                "IORegistryEntryChildren": [hid_node]}
    return {**hid_node, "DeviceAddress": address}


def test_addresses_reach_the_hid_service_under_the_node_that_carries_them():
    roots = [tree(bytes.fromhex("024443000001"), 4294967401),
             tree("02-44-43-00-00-02", 4294967501, under_child=False)]
    by_entry = rs.addresses_by_entry_id(roots)
    assert by_entry[4294967401] == UNIT
    assert by_entry[4294967501] == OTHER


def test_the_address_picks_its_own_path_whatever_the_list_order():
    by_entry = rs.addresses_by_entry_id([tree(UNIT, 4294967401), tree(OTHER, 4294967501)])
    paths = [b"DevSrvsID:4294967501", b"DevSrvsID:4294967401"]
    assert rs.paths_for_address(UNIT, paths, by_entry) == [b"DevSrvsID:4294967401"]
    assert rs.paths_for_address("02-44-43-00-00-02", list(reversed(paths)), by_entry) == [b"DevSrvsID:4294967501"]


def test_an_address_stored_little_endian_still_matches():
    by_entry = rs.addresses_by_entry_id([tree(bytes.fromhex("010000434402"), 4294967401)])
    assert rs.paths_for_address(UNIT, [b"DevSrvsID:4294967401"], by_entry) == [b"DevSrvsID:4294967401"]


def test_an_unknown_address_matches_nothing():
    by_entry = rs.addresses_by_entry_id([tree(OTHER, 4294967501)])
    assert rs.paths_for_address(UNIT, [b"DevSrvsID:4294967501"], by_entry) == []
    with pytest.raises(ValueError):
        rs.paths_for_address("02:44", [], by_entry)


class Args:
    def __init__(self, address=None, index=None):
        self.address, self.index = address, index


def test_two_gamepads_and_no_address_sends_nothing():
    devs = [{"path": b"DevSrvsID:1"}, {"path": b"DevSrvsID:2"}]
    assert rs.choose(devs, {}, Args()) is None
    assert rs.choose(devs, {}, Args(index=1)) is None


def test_one_gamepad_needs_no_selector():
    devs = [{"path": b"DevSrvsID:1"}]
    assert rs.choose(devs, {}, Args()) == devs[0]


def test_a_host_report_carries_the_level_in_every_magnitude():
    assert rs.host_report(50) == [0x03, 0x0F, 50, 50, 50, 50, 0xFF, 0, 0]
    assert rs.STOP[1] == 0


def test_a_tune_report_matches_the_firmware_layout():
    report, kick = rs.tune_report(70, pwm_khz=1, pulse_hz=8, kick_ms=30)
    # mask with bit 7, raw duty in byte 1, kHz / Hz / kick units in 5 / 6 / 7
    assert report == [0x03, 0x8F, 70, 0, 0, 0, 1, 8, 6]
    assert kick == 30


def test_a_kick_is_rounded_to_the_firmware_s_5_ms_steps():
    _, kick = rs.tune_report(70, kick_ms=12)
    assert kick == 10


@pytest.mark.parametrize("kwargs", [
    {"raw_duty": 256}, {"raw_duty": -1}, {"raw_duty": 70, "pwm_khz": 0},
    {"raw_duty": 70, "pwm_khz": 26}, {"raw_duty": 70, "pulse_hz": 256},
    {"raw_duty": 70, "kick_ms": 1280},
])
def test_out_of_range_tuning_is_refused_before_anything_is_sent(kwargs):
    with pytest.raises(ValueError):
        rs.tune_report(**kwargs)


@pytest.mark.parametrize("device, wanted", [
    ({"vendor_id": 0x045E, "product_id": 0x0B20, "usage_page": 1, "usage": 5}, True),
    ({"vendor_id": 0x045E, "product_id": 0x0B20}, True),     # Pulsar, usage not reported
    ({"vendor_id": 0x1209, "product_id": 0xDC01}, True),     # Pulsar, generic profile
    ({"vendor_id": 0x054C, "product_id": 0x09CC, "usage_page": 1, "usage": 5}, True),
    ({"vendor_id": 0x045E, "product_id": 0x07FD, "usage_page": 1, "usage": 2}, False),  # a mouse
    ({"vendor_id": 0x045E, "product_id": 0x07F8, "usage_page": 1, "usage": 6}, False),  # a keyboard
])
def test_a_microsoft_mouse_is_not_a_gamepad(device, wanted):
    assert rs.is_candidate(device) is wanted
