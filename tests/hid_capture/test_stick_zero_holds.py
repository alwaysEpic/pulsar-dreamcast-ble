# SPDX-License-Identifier: GPL-3.0-or-later
"""A hold is only as long as it was observed.

Reports arrive only on change, so the analysis infers every duration from the
gaps between them. Two inferences were wrong: the last hold was measured from
the first report instead of the start of the capture, and a hold ran straight
across a link drop. Both invent rest, and rest is what the stick rule adopts on.
"""
import stick_zero_analyze as sz

OFF = 100 * sz.SCALE


def row(t, lx=sz.CENTER_HID, ly=sz.CENTER_HID):
    return {"t": t, "lx": lx, "ly": ly}


def test_the_last_hold_ends_at_the_capture_length_not_first_report_plus_length():
    rows = [row(37.0, lx=OFF)]
    assert sz.capture_end(rows, 45.0) == 45.0
    (hold,) = sz.holds(rows, sz.capture_end(rows, 45.0))
    assert hold["dur"] == 8.0


def test_a_dump_on_another_clock_ends_at_its_last_report():
    rows = [row(5037.0), row(5038.0, lx=OFF)]
    assert sz.capture_end(rows, 45.0) == 5038.0


def test_predicted_ends_mirror_with_the_side_of_the_offset():
    assert sz.endpoints(64) == "far right reaches 191, far left clips at 0"
    assert sz.endpoints(-64) == "far left reaches 64, far right clips at 255"


def test_without_a_length_the_capture_ends_at_its_last_report():
    assert sz.capture_end([row(1.0), row(4.0, lx=OFF)], None) == 4.0


def test_a_hold_stops_where_the_link_was_lost():
    rows = [row(0.0, lx=OFF), row(31.0)]
    first, second = sz.holds(rows, 40.0, lost=[1.0])
    assert first["dur"] == 1.0 and first["cut"]
    assert second["t"] == 31.0 and second["dur"] == 9.0


def test_the_same_state_after_a_drop_is_a_new_hold():
    rows = [row(0.0, lx=OFF), row(31.0, lx=OFF)]
    first, second = sz.holds(rows, 40.0, lost=[1.0])
    assert first["dur"] == 1.0
    assert second["dur"] == 9.0


def test_reopened_is_not_a_break_and_lost_is():
    evts = [{"t": 1.0, "event": "lost"}, {"t": 20.0, "event": "reopened /dev/hidraw3"}]
    assert sz.lost_times(evts) == [1.0]


def test_with_no_drop_identical_reports_stay_one_hold():
    rows = [row(0.0, lx=OFF), row(2.0, lx=OFF), row(5.0)]
    first, second = sz.holds(rows, 6.0)
    assert first["dur"] == 5.0 and not first["cut"]
    assert second["dur"] == 1.0


def test_the_d_pad_splits_a_hold_as_a_button_does():
    rows = [row(0.0, lx=OFF), {**row(10.0, lx=OFF), "hat": 1}, row(12.0, lx=OFF)]
    a, b, c = sz.holds(rows, 20.0)
    assert [h["dur"] for h in (a, b, c)] == [10.0, 2.0, 8.0]
    assert [h["state"][5] for h in (a, b, c)] == [0, 1, 0]

