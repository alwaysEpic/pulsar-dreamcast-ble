// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright 2025-2026 alwaysEpic

//! How long the unit stays findable after its link ends.
//!
//! Two different things end a session, and they want opposite behaviour:
//!
//! - **The host hung up** (Disconnect in a menu, the host going to sleep), or
//!   the unit has only just been woken: advertise for one short burst and then
//!   go quiet, so a sleeping host is not woken again and again. The unit
//!   sleeps at [`SEARCH_MS`]. This is how it has always behaved.
//! - **The link was lost** — a supervision timeout, the edge of range. Nobody
//!   asked for that, and the host will take the unit back as soon as it hears
//!   it. One burst is too short for a host that scans rarely: Android
//!   reconnects a bonded pad from a background scan that listens for a few
//!   tens of milliseconds every second or so, and a link weak enough to drop
//!   is weak enough to miss advertisements too. A host that missed the burst
//!   found a unit that was not advertising at all, and the player had to wake
//!   it by hand.
//!
//! So after a lost link the unit keeps advertising, fast, until
//! [`LOST_LINK_SEARCH_MS`], and only then sleeps. `ble::task` owns the radio
//! and the sleep request; this module is the rule, reduced to numbers.

/// How long the unit stays awake with no link before it sleeps, when the link
/// was not lost: 60 s.
pub const SEARCH_MS: u64 = 60_000;

/// How long the unit keeps advertising, and stays awake, after a link it did
/// not mean to lose: 3 minutes.
///
/// Long enough for a player to notice and step closer or pick the handheld
/// back up; short enough that a unit whose host was switched off at the wall
/// is asleep a few minutes later.
pub const LOST_LINK_SEARCH_MS: u64 = 180_000;

// A lost link is never given less time than an ordinary search.
const _: () = assert!(LOST_LINK_SEARCH_MS >= SEARCH_MS);

/// When the unit sleeps, in ms since the session ended.
#[must_use]
pub const fn sleep_after_ms(link_lost: bool) -> u64 {
    if link_lost {
        LOST_LINK_SEARCH_MS
    } else {
        SEARCH_MS
    }
}

/// Whether to start another advertising burst once one has timed out with no
/// connection, `elapsed_ms` after the session ended.
///
/// Only a lost link advertises again, and only until its deadline. Everything
/// else has spent its one burst and waits for a gesture.
#[must_use]
pub const fn advertise_again(link_lost: bool, elapsed_ms: u64) -> bool {
    link_lost && elapsed_ms < LOST_LINK_SEARCH_MS
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_host_that_hung_up_gets_one_burst_and_the_old_deadline() {
        for elapsed in [0, 10_000, 59_999, 60_000, 200_000] {
            assert!(!advertise_again(false, elapsed));
        }
        assert_eq!(sleep_after_ms(false), 60_000);
    }

    #[test]
    fn a_lost_link_advertises_until_its_deadline_and_no_longer() {
        assert!(advertise_again(true, 10_000));
        assert!(advertise_again(true, 60_000));
        assert!(advertise_again(true, LOST_LINK_SEARCH_MS - 1));
        assert!(!advertise_again(true, LOST_LINK_SEARCH_MS));
        assert_eq!(sleep_after_ms(true), LOST_LINK_SEARCH_MS);
    }
}
