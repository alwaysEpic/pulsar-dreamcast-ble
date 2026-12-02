// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright 2025-2026 alwaysEpic

//! Host rumble onto a vibration pack (Sega Jump Pack / Puru Puru Pack).
//!
//! The rule only: which slot holds the pack, what power the host is asking for,
//! what the pack was last heard to accept, and therefore which command — if any
//! — the poll loop owes the bus now. `maple::host` puts the command on the wire
//! and `main.rs` gives it a quiet window; neither decides anything.
//!
//! The pack holds whatever it was last told, so the dangerous failure is a lost
//! "off". Everything here follows from that: the pack's state counts as unknown
//! until a command is acknowledged, an unacknowledged command is owed again, and
//! every stop is a command like any other rather than an assumption.

/// Function code of a vibration pack in a device-info reply.
pub const VIBRATION_FUNCTION: u32 = 0x0000_0100;

/// The highest magnitude the Xbox rumble Output report carries: its descriptor
/// declares the four magnitudes as 0-100 (`xbox_hid`, Logical Maximum `0x64`).
pub const HOST_LEVEL_MAX: u8 = 100;

/// The pack's strongest steady power. The condition word has three bits for it.
pub const POWER_MAX: u8 = 7;

/// An unacknowledged command is sent again after this long.
///
/// Each attempt takes a radio-quiet window from the controller poll, so a pack
/// that has stopped answering must not be asked every window; at 100 ms a lost
/// "off" is retried about ten times a second until the controller's own reply
/// says the slot is empty.
pub const RETRY_MS: u64 = 100;

/// This many commands in a row unacknowledged, and the slot is asked again what
/// it holds.
///
/// The controller's slot bits are read every few seconds, so a pack pulled and
/// a VMU pushed into the same slot between two readings is not seen as a
/// change. Without this the VMU would be sent stop commands for good, a window
/// each. Twenty is two seconds of retries — past any run of collisions
/// measured (two in a row).
pub const FORGET_AFTER: u8 = 20;

/// Two commands are never closer than this, whatever the host sends.
///
/// A game ramping its rumble writes a report per frame; one command per power
/// step is the most the pack can use and each costs the poll a window.
pub const MIN_GAP_MS: u64 = 50;

/// A running level is sent again this often.
///
/// The Maple vibration function has an auto-stop time, and a continuous effect
/// runs only that long: Flycast's model of the Sega pack defaults it to 5 s
/// (`maple_sega_purupuru`, `AST = 19`, `AST * 250 + 250` ms). **Not measured on
/// a real pack** — the test runs were 3 s and 4 s, inside it either way. Two
/// seconds leaves room for a lost repeat and its retry; if the
/// repeat is felt as a hitch, lengthen it toward the measured auto-stop.
pub const REFRESH_MS: u64 = 2_000;

/// The pack's power step for a host magnitude: 0 is stop, anything else is 1-7.
///
/// Rounded up, so the faintest request still turns the motor — a host level of
/// 1 that produced nothing would read as broken rumble. Magnitudes above the
/// descriptor's 100 are taken as 100.
#[must_use]
#[expect(
    clippy::cast_possible_truncation,
    reason = "level is clamped to 100, so the quotient is at most POWER_MAX"
)]
pub const fn power_for_level(level: u8) -> u8 {
    let level = if level > HOST_LEVEL_MAX {
        HOST_LEVEL_MAX
    } else {
        level
    };
    // 1..=100 → 1..=7. Widened: 100 * 7 does not fit a u8.
    let steps = (level as u16 * POWER_MAX as u16).div_ceil(HOST_LEVEL_MAX as u16);
    steps as u8
}

/// The `SET_CONDITION` word for a steady vibration at `power`, or for stop.
///
/// Most significant byte first: mode (source 1 in the high nibble, bit 0
/// continuous), power in the high nibble, frequency, cycles.
///
/// - Frequency `0x1A` is the value a Sega pack ran at on hardware.
/// - **Cycles stays 0.** The Sega pack refuses a word with cycles set and no
///   ramp asked for: with cycles = 1 nothing moved.
/// - Stop is power 0 with continuous cleared, `0x1000_0000`.
#[must_use]
pub const fn condition_word(power: u8) -> u32 {
    const SOURCE_1: u32 = 0x1000_0000;
    const CONTINUOUS: u32 = 0x0100_0000;
    const FREQUENCY: u32 = 0x0000_1A00;
    let power = if power > POWER_MAX { POWER_MAX } else { power };
    if power == 0 {
        SOURCE_1
    } else {
        SOURCE_1 | CONTINUOUS | ((power as u32) << 20) | FREQUENCY
    }
}

/// One command owed to the bus.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Command {
    /// The pack's slot address.
    pub slot: u8,
    /// The power it carries, to hand back to [`PackLink::note_result`].
    pub power: u8,
    /// The condition word to send.
    pub word: u32,
}

/// What the poll loop knows about a vibration pack, and what it owes it.
#[derive(Clone, Copy, Debug)]
pub struct PackLink {
    /// Slot address of the pack, once a slot has answered with the function.
    slot: Option<u8>,
    /// Slots that have answered device info since they were last seen empty.
    classified: u8,
    /// The slots the controller last reported occupied.
    occupied: u8,
    /// The power the host is asking for.
    want: u8,
    /// The power the pack last acknowledged; `None` when that is not known.
    acked: Option<u8>,
    /// When the last command went out, acknowledged or not.
    last_sent_ms: Option<u64>,
    /// Whether that command was acknowledged.
    last_acked: bool,
    /// Commands unacknowledged in a row.
    misses: u8,
}

impl Default for PackLink {
    fn default() -> Self {
        Self::new()
    }
}

impl PackLink {
    /// No pack known, nothing asked for.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            slot: None,
            classified: 0,
            occupied: 0,
            want: 0,
            acked: None,
            last_sent_ms: None,
            last_acked: false,
            misses: 0,
        }
    }

    /// The pack's slot address, if one has been found.
    #[must_use]
    pub const fn slot(&self) -> Option<u8> {
        self.slot
    }

    /// The controller's device-info reply decoded: `mask` is its sub-peripheral
    /// bits. A slot that has emptied is forgotten — and with it everything
    /// believed about a pack that was there, since the next thing in that slot
    /// is a different device or the same one freshly powered.
    pub const fn note_mask(&mut self, mask: u8) {
        self.occupied = mask;
        self.classified &= mask;
        if matches!(self.slot, Some(slot) if mask & slot == 0) {
            self.slot = None;
            self.acked = None;
            self.last_sent_ms = None;
            self.misses = 0;
        }
    }

    /// The next occupied slot that has not yet said what it is, lowest first.
    ///
    /// `skip` holds slots the caller must not ask on this pass (slot 1 while
    /// saves are draining onto the card in it). `None` once a pack is known:
    /// one is all that is driven.
    #[must_use]
    pub const fn slot_to_classify(&self, skip: u8) -> Option<u8> {
        if self.slot.is_some() {
            return None;
        }
        let pending = self.occupied & !self.classified & !skip;
        if pending == 0 {
            None
        } else {
            // Lowest set bit.
            Some(pending & pending.wrapping_neg())
        }
    }

    /// The answer to a device-info request sent to `slot`: its function bitmap,
    /// or `None` when it did not answer — which leaves the slot to be asked
    /// again on a later pass.
    ///
    /// A pack found here has unknown state: this session may have begun inside
    /// the rail's grace after one that left it running, so a stop is owed
    /// before anything is assumed.
    pub const fn note_functions(&mut self, slot: u8, functions: Option<u32>) {
        let Some(functions) = functions else {
            return;
        };
        self.classified |= slot;
        if self.slot.is_none() && functions & VIBRATION_FUNCTION != 0 {
            self.slot = Some(slot);
            self.acked = None;
            self.last_sent_ms = None;
        }
    }

    /// The host asked for `level` (0-100, 0 is stop).
    pub const fn set_level(&mut self, level: u8) {
        self.want = power_for_level(level);
    }

    /// Stop: the host is gone, or the unit is on its way down.
    pub const fn stop(&mut self) {
        self.want = 0;
    }

    /// The controller stopped answering. It may have lost power and taken the
    /// pack with it, or only glitched with the motor still turning; either way
    /// what the pack is doing is no longer known.
    pub const fn note_controller_lost(&mut self) {
        self.acked = None;
    }

    /// Whether the pack is known to be doing what is wanted.
    #[must_use]
    pub const fn settled(&self) -> bool {
        match (self.slot, self.acked) {
            (None, _) => true,
            (Some(_), Some(acked)) => acked == self.want,
            (Some(_), None) => false,
        }
    }

    /// The command that would bring the pack to what is wanted, pacing aside:
    /// for a stop on the way out of a session, where there is no later window
    /// to wait for. `None` when the pack is settled or there is none.
    #[must_use]
    pub const fn owed(&self) -> Option<Command> {
        match self.slot {
            Some(slot) if !self.settled() => Some(Command {
                slot,
                power: self.want,
                word: condition_word(self.want),
            }),
            _ => None,
        }
    }

    /// The command owed at `now_ms`, if any.
    #[must_use]
    pub const fn due(&self, now_ms: u64) -> Option<Command> {
        let Some(slot) = self.slot else {
            return None;
        };
        let since = match self.last_sent_ms {
            Some(at) => Some(now_ms.saturating_sub(at)),
            None => None,
        };
        let owed = if self.settled() {
            // Keep a running level alive against the pack's auto-stop.
            self.want > 0 && matches!(since, Some(ms) if ms >= REFRESH_MS)
        } else {
            let wait = if self.last_acked {
                MIN_GAP_MS
            } else {
                RETRY_MS
            };
            match since {
                Some(ms) => ms >= wait,
                None => true,
            }
        };
        if owed {
            Some(Command {
                slot,
                power: self.want,
                word: condition_word(self.want),
            })
        } else {
            None
        }
    }

    /// What became of `command`, sent at `now_ms`.
    pub const fn note_result(&mut self, command: Command, acked: bool, now_ms: u64) {
        // A pack that left, or was replaced, while the command was on the wire
        // owes nothing to this result.
        if !matches!(self.slot, Some(slot) if slot == command.slot) {
            return;
        }
        self.last_sent_ms = Some(now_ms);
        self.last_acked = acked;
        if acked {
            self.acked = Some(command.power);
            self.misses = 0;
            return;
        }
        self.acked = None;
        self.misses = self.misses.saturating_add(1);
        if self.misses >= FORGET_AFTER {
            // Whatever is in that slot is not answering as a pack. Let it say
            // what it is again; a pack that was only unlucky comes straight back.
            self.slot = None;
            self.classified &= !command.slot;
            self.last_sent_ms = None;
            self.misses = 0;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SLOT_1: u8 = 0x01;
    const SLOT_2: u8 = 0x02;

    /// A link with a pack found in slot 2 and its opening stop acknowledged.
    fn idle_pack() -> PackLink {
        let mut link = PackLink::new();
        link.note_mask(SLOT_1 | SLOT_2);
        link.note_functions(SLOT_2, Some(VIBRATION_FUNCTION));
        let stop = link.due(0).unwrap();
        link.note_result(stop, true, 0);
        link
    }

    #[test]
    fn level_maps_onto_seven_steps() {
        assert_eq!(power_for_level(0), 0);
        assert_eq!(power_for_level(1), 1);
        assert_eq!(power_for_level(14), 1);
        assert_eq!(power_for_level(15), 2);
        assert_eq!(power_for_level(50), 4);
        assert_eq!(power_for_level(86), 7);
        assert_eq!(power_for_level(100), 7);
    }

    #[test]
    fn level_above_the_descriptor_maximum_is_full_power() {
        assert_eq!(power_for_level(101), 7);
        assert_eq!(power_for_level(255), 7);
    }

    #[test]
    fn level_is_monotonic() {
        let mut last = 0;
        for level in 0..=u8::MAX {
            let power = power_for_level(level);
            assert!(power >= last && power <= POWER_MAX);
            last = power;
        }
    }

    #[test]
    fn full_power_and_stop_are_the_words_a_real_pack_accepted() {
        // A Sega pack spun on the first and stopped on the second.
        assert_eq!(condition_word(7), 0x1170_1A00);
        assert_eq!(condition_word(0), 0x1000_0000);
    }

    #[test]
    fn no_word_sets_cycles() {
        // With cycles = 1 the Sega pack does not move.
        for power in 0..=u8::MAX {
            assert_eq!(condition_word(power) & 0xFF, 0);
        }
    }

    #[test]
    fn power_sits_in_the_high_nibble_of_its_byte() {
        assert_eq!(condition_word(1), 0x1110_1A00);
        assert_eq!(condition_word(4), 0x1140_1A00);
        assert_eq!(condition_word(9), condition_word(7));
    }

    #[test]
    fn nothing_is_owed_without_a_pack() {
        let mut link = PackLink::new();
        link.set_level(100);
        assert_eq!(link.due(0), None);
        assert!(link.settled());
    }

    #[test]
    fn occupied_slots_are_classified_lowest_first_skipping_the_vmu() {
        let mut link = PackLink::new();
        link.note_mask(SLOT_1 | SLOT_2);
        assert_eq!(link.slot_to_classify(SLOT_1), Some(SLOT_2));
        assert_eq!(link.slot_to_classify(0), Some(SLOT_1));
    }

    #[test]
    fn a_silent_slot_is_asked_again() {
        let mut link = PackLink::new();
        link.note_mask(SLOT_2);
        link.note_functions(SLOT_2, None);
        assert_eq!(link.slot_to_classify(SLOT_1), Some(SLOT_2));
    }

    #[test]
    fn a_slot_that_is_not_a_pack_is_asked_once() {
        let mut link = PackLink::new();
        link.note_mask(SLOT_2);
        link.note_functions(SLOT_2, Some(0x0000_0002));
        assert_eq!(link.slot(), None);
        assert_eq!(link.slot_to_classify(SLOT_1), None);
    }

    #[test]
    fn a_pack_swapped_in_for_a_classified_device_is_found_by_a_later_answer() {
        // A VMU, classified once; then a pack takes its place between two
        // presence probes, so the slot never reads empty.
        let mut link = PackLink::new();
        link.note_mask(SLOT_1);
        link.note_functions(SLOT_1, Some(0x0000_000E));
        link.note_mask(SLOT_1);
        assert_eq!(link.slot(), None);
        assert_eq!(link.slot_to_classify(0), None);
        // The periodic device-info reply the firmware reads anyway. A lost one
        // changes nothing and asks for nothing.
        link.note_functions(SLOT_1, None);
        assert_eq!(link.slot(), None);
        assert_eq!(link.slot_to_classify(0), None);
        link.note_functions(SLOT_1, Some(VIBRATION_FUNCTION));
        assert_eq!(link.slot(), Some(SLOT_1));
        assert_eq!(
            link.due(0),
            Some(Command {
                slot: SLOT_1,
                power: 0,
                word: 0x1000_0000
            })
        );
    }

    #[test]
    fn a_found_pack_is_stopped_before_anything_is_assumed() {
        let mut link = PackLink::new();
        link.note_mask(SLOT_2);
        link.note_functions(SLOT_2, Some(VIBRATION_FUNCTION));
        assert_eq!(link.slot(), Some(SLOT_2));
        assert_eq!(link.slot_to_classify(SLOT_1), None);
        assert_eq!(
            link.due(0),
            Some(Command {
                slot: SLOT_2,
                power: 0,
                word: 0x1000_0000
            })
        );
    }

    #[test]
    fn a_level_is_sent_once_and_then_only_on_a_change_of_step() {
        let mut link = idle_pack();
        assert_eq!(link.due(1_000), None);

        link.set_level(100);
        let on = link.due(1_000).unwrap();
        assert_eq!(on.word, 0x1170_1A00);
        link.note_result(on, true, 1_000);
        assert_eq!(link.due(1_100), None);

        // 90 is still step 7: nothing to say.
        link.set_level(90);
        assert_eq!(link.due(1_100), None);

        link.set_level(50);
        assert_eq!(link.due(1_100).unwrap().power, 4);
    }

    #[test]
    fn commands_keep_their_distance() {
        let mut link = idle_pack();
        link.set_level(100);
        let on = link.due(1_000).unwrap();
        link.note_result(on, true, 1_000);

        link.set_level(10);
        assert_eq!(link.due(1_000 + MIN_GAP_MS - 1), None);
        assert_eq!(link.due(1_000 + MIN_GAP_MS).unwrap().power, 1);
    }

    #[test]
    fn a_lost_stop_is_retried_until_it_is_acknowledged() {
        let mut link = idle_pack();
        link.set_level(100);
        let on = link.due(1_000).unwrap();
        link.note_result(on, true, 1_000);

        link.stop();
        let mut now = 2_000;
        for _ in 0..5 {
            let stop = link.due(now).unwrap();
            assert_eq!(stop.word, 0x1000_0000);
            link.note_result(stop, false, now);
            assert!(!link.settled());
            assert_eq!(link.due(now + RETRY_MS - 1), None);
            now += RETRY_MS;
        }
        let stop = link.due(now).unwrap();
        link.note_result(stop, true, now);
        assert!(link.settled());
        assert_eq!(link.due(now + 10_000), None);
    }

    #[test]
    fn a_stop_on_the_way_out_does_not_wait_for_the_retry_gap() {
        let mut link = idle_pack();
        link.set_level(100);
        let on = link.due(1_000).unwrap();
        link.note_result(on, true, 1_000);

        link.stop();
        let stop = link.owed().unwrap();
        link.note_result(stop, false, 1_001);
        assert_eq!(link.due(1_002), None);
        assert_eq!(link.owed(), Some(stop));
        link.note_result(stop, true, 1_002);
        assert_eq!(link.owed(), None);
    }

    #[test]
    fn a_slot_that_stops_answering_as_a_pack_is_asked_what_it_is_again() {
        let mut link = idle_pack();
        link.stop();
        link.note_controller_lost();
        let mut now = 1_000;
        for _ in 0..FORGET_AFTER {
            let stop = link.due(now).unwrap();
            link.note_result(stop, false, now);
            now += RETRY_MS;
        }
        assert_eq!(link.slot(), None);
        assert_eq!(link.due(now), None);
        assert_eq!(link.slot_to_classify(0), Some(SLOT_1));
        assert_eq!(link.slot_to_classify(SLOT_1), Some(SLOT_2));
    }

    #[test]
    fn an_acknowledgement_clears_the_run_of_misses() {
        let mut link = idle_pack();
        link.set_level(100);
        let mut now = 1_000;
        for _ in 0..3 {
            for _ in 0..FORGET_AFTER - 1 {
                let on = link.due(now).unwrap();
                link.note_result(on, false, now);
                now += RETRY_MS;
            }
            let on = link.due(now).unwrap();
            link.note_result(on, true, now);
            now += RETRY_MS;
            link.note_controller_lost();
        }
        assert_eq!(link.slot(), Some(SLOT_2));
    }

    #[test]
    fn a_running_level_is_refreshed_and_a_stopped_pack_is_left_alone() {
        let mut link = idle_pack();
        assert_eq!(link.due(REFRESH_MS * 10), None);

        link.set_level(100);
        let on = link.due(1_000).unwrap();
        link.note_result(on, true, 1_000);
        assert_eq!(link.due(1_000 + REFRESH_MS - 1), None);
        assert_eq!(link.due(1_000 + REFRESH_MS), Some(on));
    }

    #[test]
    fn a_pack_docked_after_one_left_starts_its_own_run_of_misses() {
        let mut link = idle_pack();
        link.set_level(50);
        for _ in 0..FORGET_AFTER - 1 {
            let command = link.due(u64::MAX).unwrap();
            link.note_result(command, false, 0);
        }
        // The pack leaves one miss short of being forgotten, and another docks.
        link.note_mask(SLOT_1);
        link.note_mask(SLOT_1 | SLOT_2);
        link.note_functions(SLOT_2, Some(VIBRATION_FUNCTION));
        let command = link.due(u64::MAX).unwrap();
        link.note_result(command, false, 0);
        assert_eq!(
            link.slot(),
            Some(SLOT_2),
            "one miss must not forget a new pack"
        );
    }

    #[test]
    fn a_removed_pack_is_forgotten_and_a_new_one_starts_from_a_stop() {
        let mut link = idle_pack();
        link.set_level(100);
        let on = link.due(1_000).unwrap();
        link.note_result(on, true, 1_000);

        link.note_mask(SLOT_1);
        assert_eq!(link.slot(), None);
        assert_eq!(link.due(2_000), None);

        // Back in: it has to say what it is again, and the host still wants 7.
        link.note_mask(SLOT_1 | SLOT_2);
        assert_eq!(link.slot_to_classify(SLOT_1), Some(SLOT_2));
        link.note_functions(SLOT_2, Some(VIBRATION_FUNCTION));
        assert_eq!(link.due(2_000).unwrap().power, 7);
    }

    #[test]
    fn a_result_for_a_pack_that_left_is_ignored() {
        let mut link = idle_pack();
        link.set_level(100);
        let on = link.due(1_000).unwrap();
        link.note_mask(0);
        link.note_result(on, true, 1_000);
        assert_eq!(link.slot(), None);
        assert!(link.settled());
    }

    #[test]
    fn a_lost_controller_leaves_the_pack_unknown() {
        let mut link = idle_pack();
        link.note_controller_lost();
        assert!(!link.settled());
        // Whatever the host still wants goes out again once the bus is back.
        assert_eq!(link.due(5_000).unwrap().power, 0);

        link.set_level(100);
        assert_eq!(link.due(5_000).unwrap().power, 7);
    }
}
