// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright 2025-2026 alwaysEpic

//! A link readout a player can read off any gamepad-tester page.
//!
//! A Dreamcast pad has no right stick, so the right-stick axes are free. The
//! `link-debug` build uses them to show four facts about the BLE link that no
//! host exposes and that we cannot capture on a host we do not own: the
//! granted connection interval, the PHY, why the last connection ended, and
//! the signal strength the unit hears the host at.
//!
//! This module is the encoding and the gate, reduced to numbers so it can be
//! tested here; `ble::hid` owns the report and `ble::task` gathers the values.
//!
//! # The gate
//!
//! The readout is shown only while **A, B, X and Y are all held**, and only
//! once they have been held for [`ARM_MS`]. Released, the right stick is at
//! centre and the report is byte-identical to a normal build's, so a game
//! played on this build never sees the stick move and the wire-level dedup
//! works as it always does. The buttons themselves still go to the host.
//!
//! # The encoding
//!
//! It has to survive being read by a person from a page that prints two
//! decimals, on hosts that reshape axes before a page sees them: Linux and
//! Android give a joystick axis a dead zone of 1/16 of its range around
//! centre and smooth changes smaller than 1/256 of it. So an axis carries one
//! of sixteen **levels**, a tenth of full scale apart, none of them inside
//! ±0.3:
//!
//! | level | 0 | 1 | … | 7 | 8 | 9 | … | 15 |
//! |---|---|---|---|---|---|---|---|---|
//! | axis | −1.0 | −0.9 | … | −0.3 | +0.3 | +0.4 | … | +1.0 |
//!
//! The right stick's **Y is the page number** (levels 0–7) and its **X is
//! that page's hex digit**. Pages advance once every [`PAGE_MS`], so any one
//! screenshot is a complete (page, digit) pair and eight seconds of recording
//! is the whole readout:
//!
//! | page | digit |
//! |---|---|
//! | 0 | [`MARKER`], constant: proves the build and the decoding |
//! | 1, 2 | granted interval, high then low digit, in 1.25 ms units (`0C` = 15 ms) |
//! | 3 | PHY: bits 0–1 transmit, bits 2–3 receive; 0 = never changed from 1M, 1 = 1M, 2 = 2M, 3 = Coded |
//! | 4, 5 | reason the last connection ended, the HCI code (`08` = timeout, `13` = host ended it); `00` = none yet |
//! | 6, 7 | signal strength as heard by the unit, in −dBm (`3E` = −62 dBm); `FF` = not measured yet |
//!
//! `scripts/hid_capture.py --link` decodes the same layout and must change
//! with it.
//!
//! # Surviving sleep
//!
//! The reason is the one value that describes the *previous* connection, and
//! the unit may sleep (System Off, a reset on wake) between the drop and the
//! player looking. It is kept in five bits of the retained register GPREGRET2
//! as a [`reason_to_code`] code. Five bits, because the others are spoken for:
//! bit 2 is the configuration-boot marker, and the Nordic secure bootloader
//! reads the register as "skip the CRC check" when its top five bits are
//! `10101` and bit 0 is set. No code is ever `10101`.

use crate::xbox_hid::buttons;

/// The four face buttons, all of which must be held to show the readout.
pub const CHORD: u16 = buttons::A | buttons::B | buttons::X | buttons::Y;

/// How long the chord must be held before the stick moves (ms). Long enough
/// that mashing the face buttons in a game does not flick the camera.
pub const ARM_MS: u64 = 1000;

/// How long each page is shown (ms).
pub const PAGE_MS: u64 = 1000;

/// Number of pages in one pass of the readout.
pub const PAGES: u8 = 8;
/// The first of the two pages that carry the signal strength.
const RSSI_PAGE: u8 = 6;

/// The constant digit on page 0.
pub const MARKER: u8 = 0xA;

/// Interval digits shown when the interval does not fit in two (above 318.75 ms).
const INTERVAL_SATURATED: u8 = 0xFF;

/// Signal-strength digits shown before the first measurement.
pub const RSSI_NONE: u8 = 0xFF;

/// Whether the report's buttons hold the whole chord.
#[must_use]
pub const fn chord_held(report_buttons: u16) -> bool {
    report_buttons & CHORD == CHORD
}

/// What the readout shows, gathered by the firmware.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Snapshot {
    /// Granted connection interval, in 1.25 ms units.
    pub interval: u16,
    /// Transmit PHY as the stack reports it (`BLE_GAP_PHY_*`: 1, 2 or 4), or
    /// 0 when no PHY update has completed on this connection.
    pub tx_phy: u8,
    /// Receive PHY, same values as `tx_phy`.
    pub rx_phy: u8,
    /// HCI reason the last connection ended with; 0 when none is recorded.
    pub last_reason: u8,
    /// Signal strength in −dBm ([`rssi_magnitude`]), or [`RSSI_NONE`].
    pub rssi: u8,
}

/// Signal strength as the readout carries it: the magnitude of a (negative)
/// dBm figure. A reading at or above 0 dBm shows as 0.
#[must_use]
pub const fn rssi_magnitude(dbm: i8) -> u8 {
    if dbm >= 0 {
        0
    } else {
        dbm.unsigned_abs()
    }
}

/// Two bits for one direction's PHY.
const fn phy_bits(phy: u8) -> u8 {
    match phy {
        1 => 1,
        2 => 2,
        4 => 3,
        _ => 0,
    }
}

/// The hex digit shown on `page`.
#[must_use]
pub fn digit(page: u8, snapshot: &Snapshot) -> u8 {
    let interval = u8::try_from(snapshot.interval).unwrap_or(INTERVAL_SATURATED);
    match page % PAGES {
        0 => MARKER,
        1 => interval >> 4,
        2 => interval & 0x0F,
        3 => phy_bits(snapshot.tx_phy) | (phy_bits(snapshot.rx_phy) << 2),
        4 => snapshot.last_reason >> 4,
        5 => snapshot.last_reason & 0x0F,
        RSSI_PAGE => snapshot.rssi >> 4,
        _ => snapshot.rssi & 0x0F,
    }
}

/// The 16-bit axis value for a level (0–15): a tenth of full scale per level,
/// skipping everything within ±0.3 of centre.
#[must_use]
pub fn level_to_axis(level: u8) -> u16 {
    let level = i32::from(level & 0x0F);
    // Tenths of full scale: −10..=−3 for levels 0–7, +3..=+10 for 8–15.
    let tenths = if level < 8 { level - 10 } else { level - 5 };
    u16::try_from(32768 + tenths * 32767 / 10).unwrap_or(32768)
}

/// The four right-stick report bytes (X then Y, little-endian) for `page`.
#[must_use]
pub fn stick_bytes(page: u8, snapshot: &Snapshot) -> [u8; 4] {
    let x = level_to_axis(digit(page, snapshot)).to_le_bytes();
    let y = level_to_axis(page % PAGES).to_le_bytes();
    [x[0], x[1], y[0], y[1]]
}

/// Decides when the readout is shown and which page it is on.
#[derive(Clone, Copy, Debug, Default)]
pub struct Gate {
    held_since: Option<u64>,
    /// The signal strength the two RSSI pages are showing.
    rssi_shown: u8,
    /// Whether the last page fed to [`Gate::rssi`] was an RSSI page.
    on_rssi: bool,
}

impl Gate {
    /// A gate with the chord not held.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            held_since: None,
            rssi_shown: RSSI_NONE,
            on_rssi: false,
        }
    }

    /// Feed one report's chord state; returns the page to show, or `None`
    /// while the readout is hidden.
    ///
    /// Pages start at 0 when the chord arms and wrap after [`PAGES`].
    pub fn page(&mut self, chord: bool, now_ms: u64) -> Option<u8> {
        if !chord {
            self.held_since = None;
            return None;
        }
        let since = *self.held_since.get_or_insert(now_ms);
        let shown_for = now_ms.saturating_sub(since).checked_sub(ARM_MS)?;
        u8::try_from((shown_for / PAGE_MS) % u64::from(PAGES)).ok()
    }

    /// The signal strength to show on `page`, given the `live` reading.
    ///
    /// RSSI is refreshed every second and its two digits sit on two
    /// one-second pages, so reading it afresh for each report can pair the
    /// high digit of one measurement with the low digit of the next (63 then
    /// 64 reads back as 0x30). The reading is taken once, on arrival at the
    /// first RSSI page, and held until both pages have been shown.
    pub const fn rssi(&mut self, page: u8, live: u8) -> u8 {
        let on_rssi = page % PAGES >= RSSI_PAGE;
        if !(on_rssi && self.on_rssi) {
            self.rssi_shown = live;
        }
        self.on_rssi = on_rssi;
        self.rssi_shown
    }
}

/// HCI reasons that keep their own identity across sleep, in code order.
/// Anything else comes back as [`REASON_OTHER`].
const RETAINED_REASONS: [u8; 20] = [
    0x08, // connection timeout
    0x13, // remote user terminated connection
    0x14, // remote device terminated: low resources
    0x15, // remote device terminated: power off
    0x16, // connection terminated by local host
    0x22, // LL response timeout
    0x28, // instant passed
    0x2A, // different transaction collision
    0x3B, // unacceptable connection parameters
    0x3D, // connection terminated due to MIC failure
    0x3E, // connection failed to be established
    0x05, // authentication failure
    0x06, // PIN or key missing
    0x1A, // unsupported remote feature
    0x1E, // invalid LMP / LL parameters
    0x1F, // unspecified error
    0x23, // LL procedure collision
    0x24, // LMP PDU not allowed
    0x3A, // controller busy
    0x3C, // advertising timeout
];

/// What a reason outside [`RETAINED_REASONS`] reads as after a sleep.
pub const REASON_OTHER: u8 = 0xFF;

/// Code for "some reason we do not keep a slot for".
const CODE_OTHER: u8 = 31;

/// The pattern the Nordic secure bootloader looks for in the retained
/// register's top five bits.
const CODE_BOOTLOADER: u8 = 0b1_0101;

// Codes are 1..=20, so none can be the bootloader's pattern or CODE_OTHER.
const _: () = assert!(RETAINED_REASONS.len() < CODE_BOOTLOADER as usize);

/// Which bits of GPREGRET2 hold the code.
pub const RETAINED_MASK: u32 = 0xF8;
const RETAINED_SHIFT: u32 = 3;

/// The five-bit code a disconnect reason is retained as. 0 means none.
#[must_use]
pub fn reason_to_code(reason: u8) -> u8 {
    if reason == 0 {
        return 0;
    }
    RETAINED_REASONS
        .iter()
        .position(|&known| known == reason)
        .and_then(|index| u8::try_from(index + 1).ok())
        .unwrap_or(CODE_OTHER)
}

/// The reason a retained code stands for: 0 for none, [`REASON_OTHER`] for
/// one that had no slot (or for a value this build never writes).
#[must_use]
pub fn code_to_reason(code: u8) -> u8 {
    match code {
        0 => 0,
        _ => RETAINED_REASONS
            .get(usize::from(code) - 1)
            .copied()
            .unwrap_or(REASON_OTHER),
    }
}

/// The GPREGRET2 bits to set for `reason`, after clearing [`RETAINED_MASK`].
#[must_use]
pub fn retained_bits(reason: u8) -> u32 {
    u32::from(reason_to_code(reason)) << RETAINED_SHIFT
}

/// The reason held in a GPREGRET2 value.
#[must_use]
pub fn retained_reason(register: u32) -> u8 {
    u8::try_from((register & RETAINED_MASK) >> RETAINED_SHIFT).map_or(REASON_OTHER, code_to_reason)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SNAPSHOT: Snapshot = Snapshot {
        interval: 12,
        tx_phy: 1,
        rx_phy: 2,
        last_reason: 0x08,
        rssi: 62,
    };

    #[test]
    fn hidden_until_the_whole_chord_has_been_held_for_the_arm_time() {
        let mut gate = Gate::new();
        assert_eq!(gate.page(false, 0), None);
        assert_eq!(gate.page(true, 100), None);
        assert_eq!(gate.page(true, 100 + ARM_MS - 1), None);
        assert_eq!(gate.page(true, 100 + ARM_MS), Some(0));
        assert!(!chord_held(CHORD & !buttons::Y));
        assert!(chord_held(CHORD | buttons::START));
    }

    #[test]
    fn both_rssi_pages_show_one_measurement() {
        let mut gate = Gate::new();
        assert_eq!(gate.rssi(5, 63), 63);
        assert_eq!(gate.rssi(6, 63), 63);
        assert_eq!(gate.rssi(6, 64), 63);
        assert_eq!(gate.rssi(7, 64), 63);
        assert_eq!(gate.rssi(0, 64), 64);
        // The next pass takes a fresh reading on arrival at the first page.
        assert_eq!(gate.rssi(6, 70), 70);
        assert_eq!(gate.rssi(7, 71), 70);
    }

    #[test]
    fn releasing_hides_it_at_once_and_the_next_hold_starts_over() {
        let mut gate = Gate::new();
        assert_eq!(gate.page(true, 0), None);
        assert_eq!(gate.page(true, ARM_MS + 3 * PAGE_MS), Some(3));
        assert_eq!(gate.page(false, ARM_MS + 3 * PAGE_MS + 10), None);
        assert_eq!(gate.page(true, 10_000), None);
        assert_eq!(gate.page(true, 10_000 + ARM_MS), Some(0));
    }

    #[test]
    fn pages_advance_once_a_page_time_and_wrap() {
        let mut gate = Gate::new();
        assert_eq!(gate.page(true, 0), None);
        for page in 0..u64::from(PAGES) * 2 {
            let at = ARM_MS + page * PAGE_MS;
            let expect = u8::try_from(page % u64::from(PAGES)).unwrap();
            assert_eq!(gate.page(true, at), Some(expect));
            assert_eq!(gate.page(true, at + PAGE_MS - 1), Some(expect));
        }
    }

    #[test]
    fn levels_are_a_tenth_apart_and_stay_out_of_the_dead_zone() {
        // What a page shows: (axis - 32768) / 32768, to two decimals.
        let shown = |level: u8| (f64::from(level_to_axis(level)) - 32768.0) / 32768.0;
        for level in 0..16u8 {
            let tenths = if level < 8 {
                f64::from(level) - 10.0
            } else {
                f64::from(level) - 5.0
            };
            assert!(
                (shown(level) - tenths / 10.0).abs() < 0.001,
                "level {level}"
            );
            // Linux and Android zero a joystick axis within 1/16 of its range
            // of centre: 0.125 on this scale.
            assert!(shown(level).abs() > 0.25);
        }
        assert_eq!(level_to_axis(0), 1);
        assert_eq!(level_to_axis(15), 65535);
    }

    #[test]
    fn the_eight_pages_spell_out_the_snapshot() {
        let digits: [u8; 8] =
            core::array::from_fn(|page| digit(u8::try_from(page).unwrap(), &SNAPSHOT));
        // marker, interval 0x0C, phy tx 1M | rx 2M << 2, reason 0x08, rssi 0x3E
        assert_eq!(digits, [0xA, 0x0, 0xC, 0x9, 0x0, 0x8, 0x3, 0xE]);
    }

    #[test]
    fn the_stick_carries_the_digit_on_x_and_the_page_on_y() {
        let bytes = stick_bytes(2, &SNAPSHOT);
        assert_eq!(u16::from_le_bytes([bytes[0], bytes[1]]), level_to_axis(0xC));
        assert_eq!(u16::from_le_bytes([bytes[2], bytes[3]]), level_to_axis(2));
    }

    #[test]
    fn an_interval_too_long_for_two_digits_reads_ff() {
        let slow = Snapshot {
            interval: 400,
            ..SNAPSHOT
        };
        assert_eq!((digit(1, &slow), digit(2, &slow)), (0xF, 0xF));
    }

    #[test]
    fn signal_strength_is_carried_as_a_magnitude() {
        assert_eq!(rssi_magnitude(-62), 62);
        assert_eq!(rssi_magnitude(-128), 128);
        assert_eq!(rssi_magnitude(4), 0);
    }

    #[test]
    fn a_known_reason_survives_the_retained_register() {
        for &reason in &RETAINED_REASONS {
            assert_eq!(retained_reason(retained_bits(reason)), reason);
        }
        assert_eq!(retained_reason(retained_bits(0)), 0);
        assert_eq!(retained_reason(retained_bits(0x77)), REASON_OTHER);
    }

    #[test]
    fn no_reason_can_write_the_bootloaders_pattern_or_leave_its_bits() {
        for reason in 0..=u8::MAX {
            let bits = retained_bits(reason);
            assert_eq!(bits & !RETAINED_MASK, 0);
            assert_ne!(bits >> RETAINED_SHIFT, u32::from(CODE_BOOTLOADER));
        }
    }

    #[test]
    fn the_other_bits_of_the_register_do_not_change_the_reason() {
        // Bit 2 is the configuration-boot marker, bit 0 the bootloader's.
        assert_eq!(retained_reason(retained_bits(0x08) | 0x05), 0x08);
        assert_eq!(retained_reason(0x05), 0);
    }
}
