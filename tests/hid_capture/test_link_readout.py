# SPDX-License-Identifier: GPL-3.0-or-later
"""The link readout's signal strength is two digits on two pages.

It is the one value that changes between passes, so the decoder may only join
a page 6 to the page 7 of the same pass.
"""
import hid_capture as hc


def axis(level):
    tenths = level - 10 if level < 8 else level - 5
    return 32768 + int(tenths * 32767 / 10)


def page(number, digit):
    p = bytearray(16)
    p[4:6] = axis(digit).to_bytes(2, "little")
    p[6:8] = axis(number).to_bytes(2, "little")
    return (0.0, bytes(p))


def test_a_complete_pair_is_read():
    digits = hc.analyze_link([page(6, 3), page(7, 0xF)])["digits"]
    assert (digits[6], digits[7]) == (3, 0xF)


def test_a_capture_that_stops_on_a_new_high_digit_keeps_the_last_pair():
    samples = [page(6, 3), page(7, 0xF), page(0, 0), page(6, 4)]
    digits = hc.analyze_link(samples)["digits"]
    assert (digits[6], digits[7]) == (3, 0xF)


def test_a_low_digit_with_no_high_digit_before_it_is_not_a_reading():
    digits = hc.analyze_link([page(7, 0xF), page(0, 0)])["digits"]
    assert 6 not in digits and 7 not in digits
