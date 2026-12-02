// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright 2025-2026 alwaysEpic

//! When to ask the host again for a fast connection interval.
//!
//! The firmware asks once, 500 ms after connecting, for the interval in
//! [`WANT_MIN`]..=[`WANT_MAX`]. A host that is still discovering services or
//! pairing can refuse a request that early and never revisit it — Android's
//! stack locks out peripheral parameter updates for exactly that window — and
//! the link then runs on the host's connect-time interval (30–50 ms on
//! Android) for the whole session: fewer chances per second to get a report
//! through, on a link with little margin to spare.
//!
//! This module is the rule for asking again, reduced to numbers so it can be
//! tested here; `ble::task` owns the link and makes the request.
//!
//! # The rule
//!
//! Ask again only when the interval in force is **slower than
//! [`SLOW_ABOVE`]**, and only at the ticks in [`RETRY_TICKS`].
//!
//! The threshold is what keeps known hosts untouched. macOS answers every
//! request with 15 ms and `BlueZ` grants what we ask for, so neither is ever
//! above it; a second request to them would be a change in behaviour with
//! nothing to gain. A host above it has either not acted on the first request
//! or refused it, and the worst a repeat can do is be refused again.
//!
//! The first retry comes sooner than the 30 s the Core specification asks a
//! peripheral to wait after a *rejected* request. That is deliberate: the case
//! this exists for is a request that landed inside a discovery lock, and 30 s
//! of a slow link is most of what a player notices. The second retry honours
//! the 30 s, measured from the first.
//!
//! # The retries ask for a different window
//!
//! The first request (and PPCP) asks for [`WANT_MIN`]..=[`WANT_MAX`],
//! 8.75–11.25 ms. Android will not run a HID link faster than 11.25 ms: it
//! raises the minimum of whatever a peripheral asks for to that floor, which
//! squeezes our window to a single value, 11.25–11.25 ms, and leaves its
//! scheduler nowhere to place the link among its other radio work. The retries
//! therefore ask for [`RETRY_MIN`]..=[`RETRY_MAX`], 11.25–15 ms: still at or
//! below the interval macOS runs us at, and a window Android can grant from.
//! Only a link already slower than [`SLOW_ABOVE`] ever sees it, so the hosts
//! that granted the first request are not asked for anything new.

/// Lowest interval we ask for, in 1.25 ms units (8.75 ms).
pub const WANT_MIN: u16 = 7;
/// Highest interval we ask for, in 1.25 ms units (11.25 ms).
pub const WANT_MAX: u16 = 9;
/// Slave latency we ask for: none, every event carries the freshest report.
pub const WANT_LATENCY: u16 = 0;
/// Supervision timeout we ask for, in 10 ms units (4 s).
pub const WANT_SUP_TIMEOUT: u16 = 400;

/// Lowest interval a retry asks for, in 1.25 ms units (11.25 ms): Android's
/// floor for a HID link, so the host does not have to raise it.
pub const RETRY_MIN: u16 = 9;
/// Highest interval a retry asks for, in 1.25 ms units (15 ms).
pub const RETRY_MAX: u16 = 12;

/// An interval above this (1.25 ms units; 12 = 15 ms) means the host has not
/// given us anything like what we asked for. 15 ms itself is macOS's standing
/// answer and is left alone.
pub const SLOW_ABOVE: u16 = 12;

/// Session ticks (100 ms each) at which a slow link is asked again: 5 s and 35 s.
pub const RETRY_TICKS: [u32; 2] = [50, 350];

// The second retry honours the specification's 30 s, measured from the first.
const _: () = assert!(RETRY_TICKS[1] - RETRY_TICKS[0] >= 300);
// What we ask for is a legal request: interval within the specification's
// floor, and a supervision timeout longer than (1 + latency) * interval * 2
// (both sides in units of 10 µs).
const _: () = assert!(WANT_MIN >= 6 && WANT_MIN <= WANT_MAX);
const _: () = assert!(
    WANT_SUP_TIMEOUT as u32 * 1000 > (1 + WANT_LATENCY as u32) * (WANT_MAX as u32 * 125) * 2
);

// The retry is a legal request too, and it is a real window, not a point.
const _: () = assert!(RETRY_MIN >= 6 && RETRY_MIN < RETRY_MAX);
const _: () = assert!(
    WANT_SUP_TIMEOUT as u32 * 1000 > (1 + WANT_LATENCY as u32) * (RETRY_MAX as u32 * 125) * 2
);
// A host that grants anything inside the retry window is not slow by our own
// rule, so the second retry never chases a link the first one fixed.
const _: () = assert!(RETRY_MAX <= SLOW_ABOVE);
// The retry does not ask for anything faster than the first request did.
const _: () = assert!(RETRY_MIN >= WANT_MAX);

/// Whether to repeat the connection-parameter request on this session tick.
///
/// `granted_max_interval` is the interval the link is running at, in 1.25 ms
/// units, as the stack last reported it.
#[must_use]
pub fn should_retry(tick: u32, granted_max_interval: u16) -> bool {
    granted_max_interval > SLOW_ABOVE && RETRY_TICKS.contains(&tick)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_host_that_granted_the_request_is_never_asked_again() {
        for tick in 0..1000 {
            assert!(!should_retry(tick, WANT_MIN));
            assert!(!should_retry(tick, WANT_MAX));
        }
    }

    #[test]
    fn macos_at_15_ms_is_never_asked_again() {
        for tick in 0..1000 {
            assert!(!should_retry(tick, 12));
        }
    }

    #[test]
    fn a_host_that_grants_the_retry_window_is_not_asked_a_second_time() {
        // Granted at the 5 s retry: nothing in 11.25–15 ms is slow at 35 s.
        for granted in RETRY_MIN..=RETRY_MAX {
            assert!(!should_retry(RETRY_TICKS[1], granted));
        }
    }

    #[test]
    fn the_retry_window_survives_androids_floor() {
        // Android raises a requested minimum below 11.25 ms (9 units) to it.
        // The first request collapses to a point under that; the retry must not.
        const ANDROID_FLOOR: u16 = 9;
        assert_eq!(WANT_MIN.max(ANDROID_FLOOR), WANT_MAX);
        assert!(RETRY_MIN.max(ANDROID_FLOOR) < RETRY_MAX);
    }

    #[test]
    fn a_link_left_on_androids_connect_interval_is_asked_twice() {
        // 24 = 30 ms and 40 = 50 ms, AOSP's connect-time range.
        for granted in [13, 24, 40] {
            let mut asked = (0..1000).filter(|&t| should_retry(t, granted));
            assert_eq!(asked.next(), Some(RETRY_TICKS[0]));
            assert_eq!(asked.next(), Some(RETRY_TICKS[1]));
            assert_eq!(asked.next(), None);
        }
    }
}
