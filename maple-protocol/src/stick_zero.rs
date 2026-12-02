// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright 2025-2026 alwaysEpic

//! The stick re-zeroes itself after a power loss.
//!
//! A Dreamcast pad zeroes its stick at power-on. When the rail dips mid-game
//! the pad zeroes on wherever the thumb is, and from then on rest reads
//! `128 − d` with the far side clipped: the stick "pulls" until someone
//! power-cycles the pad hands-off. Measured: a rail cycle with the stick
//! held fully right left `d ≈ 127`
//! on X — rest at 0, full right at ~128, full left at 0. Additive, as Sega
//! documents. This module finds `d` from the pad's own rest and hands the
//! caller a correction to apply before anything downstream sees the sample.
//!
//! It lives here, in the shape of `battery-policy`, because the firmware
//! crate cannot run a test: events and samples in, a correction out. `main.rs`
//! feeds it from the poll loop and applies [`StickZero::correct`] before the
//! sample reaches the HID path; the `stick-zero-debug` build also publishes
//! what it decided.
//!
//! # The rule
//!
//! A **candidate** is a run of samples with no button down, both triggers
//! below [`Config::trigger_max`], and both axes within [`Config::tolerance`]
//! of an anchor taken at its first sample. Tolerance cannot separate a thumb
//! hold from rest — a deliberate hold stayed within ±1 for 6.4 s and a
//! mis-zeroed rest jitters ±1 — so **duration** is the only
//! discriminator: a candidate becomes adoptable at [`Config::t_long`] — 10 s,
//! which a tuning run on recorded play held (see [`Config::PRODUCTION`]).
//!
//! An adoptable candidate is **saturated** when either anchor axis sits at
//! exactly 0 or 255 (a stick against its stop read exactly 255 for 7 s),
//! or within [`Config::extreme_margin`] of an observed extreme on an
//! axis whose observed span is established — at least
//! [`Config::span_established`] counts between the lowest and highest value
//! seen since the last `rail_up`. At rail-up the resting value *is* both
//! extremes, so an unswept axis accepts its own rest rather than rejecting it
//! forever. A saturated candidate is held, not rejected: it is adopted at
//! [`Config::t_saturated`] instead of [`Config::t_long`]. Nothing in the
//! numbers separates a pad zeroed at full deflection — its rest reads exactly
//! 0, and the first trial on a real pad produced exactly that — from a
//! stick pinned at its stop; only how long a player leaves a stick pinned
//! with no button down does. 15 min of recorded play held no such hold, and
//! a stop parked past [`Config::t_saturated`] adopting is the accepted bound.
//!
//! **Arming.** Only an armed estimator adopts. It arms for [`Config::window`]
//! at `rail_up` and at `redetected` — the two moments after which the pad may
//! have zeroed on a thumb — and only the window's end disarms. A healthy pad
//! is exposed to a false adoption for the window and no longer; the
//! `stick-zero-debug` build re-arms on a timer so a whole session exercises
//! adoption.
//!
//! **Commitment.** An accepted candidate whose implied offset lies outside the
//! deadzone on either axis establishes a correction. One inside the deadzone
//! establishes nothing and does not disarm. After adoption a *longer* accepted
//! candidate replaces the correction with its own implied offset, inside the
//! deadzone meaning none — so a healthy pad that falsely adopted during
//! steering is cleared by its next, longer menu rest. Candidates shorter than
//! the one adopted change nothing.
//!
//! **Correction** is offset-and-clamp: `clamp(raw − offset)`. Full deflection
//! on the clipped side reads `255 − d` raw and comes back as 255; the travel
//! lost to clipping on the near side is gone. The synthetic neutral the
//! firmware publishes at controller loss never passes through here.
//!
//! Time is RTC1 ticks (32,768 Hz), the clock the poll loop already reads. Per
//! sample this is a handful of `u8` compares, one `u64` subtraction and a
//! min/max — integer only, no division, no allocation — and must stay so: it
//! runs inside the poll loop, after `get_condition` returns.

use crate::controller_state::{ControllerState, DC_STICK_CENTER, STICK_DEADZONE};

/// RTC1 ticks in a second, the unit every duration here is in.
pub const TICKS_PER_SECOND: u64 = 32_768;

/// The tunable part of the rule.
#[derive(Clone, Copy, Debug)]
pub struct Config {
    /// How long a candidate must last to be adoptable, in ticks.
    pub t_long: u64,
    /// How long the estimator stays armed after `rail_up` or `redetected`.
    pub window: u64,
    /// How far either axis may wander from the candidate's anchor, in counts.
    pub tolerance: u8,
    /// A trigger at or above this ends a candidate: a resting finger is not
    /// pressure, and 8 is clear of the trigger noise floor.
    pub trigger_max: u8,
    /// Observed span (max − min since `rail_up`) from which an axis's extremes
    /// are trusted enough to reject a rest near them.
    pub span_established: u8,
    /// A candidate this close to an established extreme is saturated.
    pub extreme_margin: u8,
    /// How long a saturated candidate must last to be adopted. At least
    /// `t_long`; the gap is the margin against a pinned stick on a healthy pad.
    pub t_saturated: u64,
}

impl Config {
    /// The values in force. A tuning run moved none of the values the rule
    /// started with: 15 min of play on a healthy pad held no button-free off-centre
    /// rest over 3.25 s against `t_long` 10 s, and neutral rests over 10 s
    /// arrived every few minutes.
    pub const PRODUCTION: Self = Self {
        t_long: 10 * TICKS_PER_SECOND,
        window: 10 * 60 * TICKS_PER_SECOND,
        // ±3, from ±1: the first genuine partial mis-zero (rest at raw 43,
        // d ≈ 85) jittered 41–46 at rest — the pad's ADC is noisier
        // off-centre than the ±1 measured at the clip,
        // which is stable *because* it is clipped. At ±1 that rest never held
        // over 1.7 s; at ±2 it held 8.5 s, at ±3 the whole 9.4 s of the rest.
        // A replay of healthy-pad play found no
        // button-free off-centre hold over 1.4 s at ±1 through ±4, so ±3
        // costs nothing observed.
        tolerance: 3,
        trigger_max: 8,
        span_established: 128,
        // 12, from 4: a left stop held at an angle for 13 s on a healthy pad
        // read 3–9 on X with the anchor at 8 and
        // the observed minimum at 3 — one count outside a margin of 4 — and
        // the rule adopted it at `t_long` as a mid-travel rest. A stop is a
        // band a few counts wide, and a thumb at an angle sits a few more
        // inside it; 12 covers both. Cost: a mis-zero resting within 12 of
        // the clip (d ≥ 116) waits for `t_saturated`, as the pinned ones do.
        extreme_margin: 12,
        // 15 s: a measured stop hold lasted 7.3 s, and 30 s is too long to
        // live with a pull.
        t_saturated: 15 * TICKS_PER_SECOND,
    };
}

/// A stick offset in raw counts: what the pad's rest reads minus centre.
/// `NONE` is no correction.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Offset {
    pub x: i8,
    pub y: i8,
}

impl Offset {
    pub const NONE: Self = Self { x: 0, y: 0 };

    /// The offset a rest at `anchor` implies: `anchor − 128` per axis. The
    /// byte trick is the lint-free `as i8`: 0 → −128, 255 → 127.
    #[must_use]
    pub const fn implied(anchor: &ControllerState) -> Self {
        Self {
            x: i8::from_ne_bytes([anchor.stick_x.wrapping_sub(DC_STICK_CENTER)]),
            y: i8::from_ne_bytes([anchor.stick_y.wrapping_sub(DC_STICK_CENTER)]),
        }
    }

    /// Whether both axes lie inside the HID deadzone — the rest a healthy pad
    /// reads, which establishes nothing.
    #[must_use]
    pub const fn inside_deadzone(self) -> bool {
        (self.x.unsigned_abs() as u16) < STICK_DEADZONE
            && (self.y.unsigned_abs() as u16) < STICK_DEADZONE
    }
}

/// What became of a candidate. Decided once it reaches `t_long`; `Short` if
/// it never did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// Ended before `t_long`.
    Short,
    /// Reached `t_long` at or near a stop, and not yet `t_saturated`.
    Saturated,
    /// Reached `t_long`, accepted, but the estimator was not armed.
    Unarmed,
    /// Reached `t_long`, accepted, armed, but a longer candidate holds the
    /// correction.
    NotLonger,
    /// Inside the deadzone with no correction held: nothing to establish and
    /// nothing to clear.
    Neutral,
    /// Set, replaced or cleared the correction.
    Adopted,
}

/// A candidate that has ended, for the `stick-zero-debug` channel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ended {
    /// First sample to the sample that ended it, in ticks.
    pub duration: u64,
    /// The offset its anchor implied.
    pub offset: Offset,
    pub verdict: Verdict,
}

#[derive(Clone, Copy, Debug)]
struct Candidate {
    anchor: ControllerState,
    since: u64,
    verdict: Verdict,
    /// The verdict will not change: an adoption or a neutral stands.
    /// `Saturated`, `Unarmed` and `NotLonger` stay open, because time, arming
    /// and the length bar can all move under them.
    settled: bool,
}

/// The correction in force, and how long the rest that set it lasted — the
/// bar a replacement has to clear. `offset == NONE` is a cleared correction
/// that still sets the bar.
#[derive(Clone, Copy, Debug)]
struct Adopted {
    offset: Offset,
    duration: u64,
}

/// Lowest and highest raw value seen on each axis since `rail_up`.
#[derive(Clone, Copy, Debug)]
struct Span {
    min_x: u8,
    max_x: u8,
    min_y: u8,
    max_y: u8,
}

impl Span {
    const fn at(s: &ControllerState) -> Self {
        Self {
            min_x: s.stick_x,
            max_x: s.stick_x,
            min_y: s.stick_y,
            max_y: s.stick_y,
        }
    }

    const fn note(&mut self, s: &ControllerState) {
        if s.stick_x < self.min_x {
            self.min_x = s.stick_x;
        }
        if s.stick_x > self.max_x {
            self.max_x = s.stick_x;
        }
        if s.stick_y < self.min_y {
            self.min_y = s.stick_y;
        }
        if s.stick_y > self.max_y {
            self.max_y = s.stick_y;
        }
    }
}

/// Whether `v` is at a stop, or near an extreme the span vouches for.
const fn saturated(v: u8, min: u8, max: u8, config: &Config) -> bool {
    if v == 0 || v == u8::MAX {
        return true;
    }
    (max - min) >= config.span_established
        && ((v - min) <= config.extreme_margin || (max - v) <= config.extreme_margin)
}

/// The estimator. One per rail-up; fed every fresh sample.
#[derive(Clone, Copy, Debug)]
pub struct StickZero {
    config: Config,
    /// The tick the arming window ends at; `None` before the first arm.
    armed_until: Option<u64>,
    candidate: Option<Candidate>,
    adopted: Option<Adopted>,
    /// `None` until the first sample since `rail_up` or `redetected`.
    span: Option<Span>,
    last_sample: Option<ControllerState>,
    /// What the pad last answered before it was lost — a diagnostic, never a
    /// seed.
    last_before_loss: Option<ControllerState>,
}

impl StickZero {
    /// Fresh, unarmed, with nothing observed. `rail_up` is what starts a
    /// session.
    #[must_use]
    pub const fn new(config: Config) -> Self {
        Self {
            config,
            armed_until: None,
            candidate: None,
            adopted: None,
            span: None,
            last_sample: None,
            last_before_loss: None,
        }
    }

    /// The rail came up: the pad has zeroed, correctly or not, and nothing
    /// observed before now describes it. Forgets everything and arms.
    pub const fn rail_up(&mut self, now: u64) {
        *self = Self::new(self.config);
        self.arm(now);
    }

    /// The controller stopped answering. Keeps the last good sample as a
    /// diagnostic and drops the running candidate: the firmware publishes a
    /// synthetic neutral from here, and that is not a rest.
    pub const fn controller_lost(&mut self) {
        self.last_before_loss = self.last_sample;
        self.candidate = None;
    }

    /// The controller answered again after a loss. It may have rebooted on a
    /// thumb, so arm; the correction in force is kept — a bus glitch without
    /// a reboot would otherwise bring the pull back until the next long rest,
    /// and a reboot hands-off is cleared by that same rest. The span restarts:
    /// extremes observed before the loss no longer vouch for anything.
    pub const fn redetected(&mut self, now: u64) {
        self.candidate = None;
        self.span = None;
        self.arm(now);
    }

    /// Arm for the window from `now`. The `stick-zero-debug` build calls this on a timer
    /// so adoption is exercised across a session; production arms only from
    /// `rail_up` and `redetected`.
    pub const fn arm(&mut self, now: u64) {
        self.armed_until = Some(now.saturating_add(self.config.window));
    }

    /// Whether a candidate reaching `t_long` now would be adopted.
    #[must_use]
    pub const fn armed(&self, now: u64) -> bool {
        match self.armed_until {
            Some(until) => now < until,
            None => false,
        }
    }

    /// The correction in force, `NONE` when there is none.
    #[must_use]
    pub const fn offset(&self) -> Offset {
        match self.adopted {
            Some(a) => a.offset,
            None => Offset::NONE,
        }
    }

    /// The candidate running now, as it would be reported if it ended here.
    #[must_use]
    pub const fn candidate(&self, now: u64) -> Option<Ended> {
        match self.candidate {
            Some(c) => Some(Ended {
                duration: now.saturating_sub(c.since),
                offset: Offset::implied(&c.anchor),
                verdict: c.verdict,
            }),
            None => None,
        }
    }

    /// What the pad last answered before it was lost.
    #[must_use]
    pub const fn last_before_loss(&self) -> Option<ControllerState> {
        self.last_before_loss
    }

    /// Apply the correction in force to a fresh sample. Buttons and triggers
    /// pass through.
    #[must_use]
    pub fn correct(&self, raw: ControllerState) -> ControllerState {
        let offset = self.offset();
        ControllerState {
            stick_x: shift(raw.stick_x, offset.x),
            stick_y: shift(raw.stick_y, offset.y),
            ..raw
        }
    }

    /// Take a fresh sample at tick `now`. Returns the candidate this sample
    /// ended, if it ended one.
    ///
    /// Fresh samples only: a window that read no controller state must not
    /// age a candidate forward, and the synthetic neutral at loss must not
    /// start one.
    pub fn sample(&mut self, state: &ControllerState, now: u64) -> Option<Ended> {
        self.last_sample = Some(*state);
        match &mut self.span {
            Some(span) => span.note(state),
            None => self.span = Some(Span::at(state)),
        }

        let at_rest = !state.buttons.any_pressed()
            && state.trigger_l < self.config.trigger_max
            && state.trigger_r < self.config.trigger_max;
        let held = self.candidate.is_some_and(|c| {
            c.anchor.stick_x.abs_diff(state.stick_x) <= self.config.tolerance
                && c.anchor.stick_y.abs_diff(state.stick_y) <= self.config.tolerance
        });

        if at_rest && held {
            self.judge(now);
            return None;
        }

        let ended = self.end_candidate(now);
        if at_rest {
            self.candidate = Some(Candidate {
                anchor: *state,
                since: now,
                verdict: Verdict::Short,
                settled: false,
            });
        }
        ended
    }

    /// Decide the running candidate once it is long enough, and keep
    /// deciding while the verdict can still move.
    fn judge(&mut self, now: u64) {
        let armed = self.armed(now);
        let config = self.config;
        let Some(span) = self.span else {
            return;
        };
        let Some(c) = &mut self.candidate else {
            return;
        };
        if c.settled {
            return;
        }
        let duration = now.saturating_sub(c.since);
        if duration < config.t_long {
            return;
        }
        let at_a_stop = saturated(c.anchor.stick_x, span.min_x, span.max_x, &config)
            || saturated(c.anchor.stick_y, span.min_y, span.max_y, &config);
        if at_a_stop && duration < config.t_saturated {
            c.verdict = Verdict::Saturated;
            return;
        }
        if !armed {
            c.verdict = Verdict::Unarmed;
            return;
        }
        if self.adopted.is_some_and(|a| duration <= a.duration) {
            c.verdict = Verdict::NotLonger;
            return;
        }
        let implied = Offset::implied(&c.anchor);
        if implied.inside_deadzone() {
            if self.adopted.is_none() {
                c.verdict = Verdict::Neutral;
                c.settled = true;
                return;
            }
            self.adopted = Some(Adopted {
                offset: Offset::NONE,
                duration,
            });
        } else {
            self.adopted = Some(Adopted {
                offset: implied,
                duration,
            });
        }
        c.verdict = Verdict::Adopted;
        c.settled = true;
    }

    /// Close the running candidate. An adopted one leaves its whole length
    /// as the bar, not the length it had when it was adopted.
    fn end_candidate(&mut self, now: u64) -> Option<Ended> {
        let c = self.candidate.take()?;
        let duration = now.saturating_sub(c.since);
        if c.verdict == Verdict::Adopted {
            if let Some(a) = &mut self.adopted {
                a.duration = duration;
            }
        }
        Some(Ended {
            duration,
            offset: Offset::implied(&c.anchor),
            verdict: c.verdict,
        })
    }
}

/// `clamp(raw − offset)` on one axis. The `unwrap_or` cannot fire — the clamp
/// bounds the value to a byte — and `DC_STICK_CENTER` is the harmless answer
/// if it somehow did.
fn shift(raw: u8, offset: i8) -> u8 {
    let v = (i16::from(raw) - i16::from(offset)).clamp(0, i16::from(u8::MAX));
    u8::try_from(v).unwrap_or(DC_STICK_CENTER)
}

/// Cadence for publishing the *running* candidate.
///
/// A long rest then shows before it ends, and a capture cut mid-rest keeps
/// it (a 26.8 s rest was otherwise invisible until it ended). Pure bookkeeping on the candidate's own duration — no clock of
/// its own, two compares per sample, no division.
#[derive(Clone, Copy, Debug, Default)]
pub struct Heartbeat {
    /// The running candidate's duration at its last beat; 0 when none yet.
    last: u64,
}

impl Heartbeat {
    /// One beat every 5 s of a candidate's life.
    pub const PERIOD: u64 = 5 * TICKS_PER_SECOND;

    /// Note the running candidate, if any, as [`StickZero::candidate`]
    /// reports it. Returns it when a beat is due: at every [`Self::PERIOD`] of
    /// its duration. A candidate younger than the last beat is a new one —
    /// the previous ended, was dropped at a loss, or was replaced in the same
    /// sample — and restarts the cadence from its own start.
    pub const fn note(&mut self, running: Option<Ended>) -> Option<Ended> {
        let Some(running) = running else {
            self.last = 0;
            return None;
        };
        if running.duration < self.last {
            self.last = 0;
        }
        if running.duration >= self.last.saturating_add(Self::PERIOD) {
            self.last = running.duration;
            Some(running)
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One poll: 492 ticks (15.015 ms, `read_sched::READ_LCD_GAP_TICKS`).
    const POLL: u64 = 492;
    const SECOND: u64 = TICKS_PER_SECOND;
    const T_LONG: u64 = Config::PRODUCTION.t_long;
    const T_SAT: u64 = Config::PRODUCTION.t_saturated;
    const WINDOW: u64 = Config::PRODUCTION.window;

    fn at(x: u8, y: u8) -> ControllerState {
        ControllerState {
            stick_x: x,
            stick_y: y,
            ..ControllerState::default()
        }
    }

    /// `ControllerState` has no `PartialEq` on purpose (axes are compared
    /// against thresholds elsewhere); here exactness is the point.
    fn fields(s: &ControllerState) -> (u16, u8, u8, u8, u8) {
        (
            s.buttons.to_raw(),
            s.trigger_l,
            s.trigger_r,
            s.stick_x,
            s.stick_y,
        )
    }

    fn armed_at_zero() -> StickZero {
        let mut sz = StickZero::new(Config::PRODUCTION);
        sz.rail_up(0);
        sz
    }

    /// Feed `state` every poll from `from` to `to` inclusive; return the
    /// last candidate any of those samples ended.
    fn hold(sz: &mut StickZero, state: ControllerState, from: u64, to: u64) -> Option<Ended> {
        let mut ended = None;
        let mut t = from;
        while t <= to {
            if let Some(e) = sz.sample(&state, t) {
                ended = Some(e);
            }
            t += POLL;
        }
        ended
    }

    /// A sweep from `a` to `b` on X, two counts a poll, Y centred.
    fn sweep_x(sz: &mut StickZero, a: u8, b: u8, from: u64) -> u64 {
        let mut t = from;
        let mut x = a;
        loop {
            sz.sample(&at(x, 128), t);
            t += POLL;
            if x == b {
                return t;
            }
            x = if a < b {
                x.saturating_add(2).min(b)
            } else {
                x.saturating_sub(2).max(b)
            };
        }
    }

    #[test]
    fn healthy_pad_is_untouched() {
        let mut sz = armed_at_zero();
        hold(&mut sz, at(128, 128), 0, 3 * T_LONG);
        assert_eq!(sz.offset(), Offset::NONE);
        assert_eq!(fields(&sz.correct(at(200, 60))), fields(&at(200, 60)));
        assert!(sz.armed(3 * T_LONG), "a neutral rest must not disarm");
    }

    /// The measured mis-zero, one count off the clip so the exact rule does not
    /// apply: the thumb was right of centre and ~11 counts up when the pad
    /// zeroed. Full right on the pad now reads 128 raw.
    #[test]
    fn mis_zero_is_corrected_after_one_qualifying_rest() {
        let mut sz = armed_at_zero();
        let rest = at(1, 117);
        hold(&mut sz, rest, 0, T_LONG - POLL);
        assert_eq!(sz.offset(), Offset::NONE, "not before t_long");
        hold(&mut sz, rest, T_LONG, T_LONG + POLL);
        assert_eq!(sz.offset(), Offset { x: -127, y: -11 });

        assert_eq!(
            fields(&sz.correct(rest)),
            fields(&at(128, 128)),
            "rest reads centre"
        );
        assert_eq!(
            sz.correct(at(128, 117)).stick_x,
            255,
            "full right reads full"
        );
        assert_eq!(
            sz.correct(at(0, 117)).stick_x,
            127,
            "the clipped side stays clipped"
        );
        assert_eq!(
            sz.correct(at(1, 0)).stick_y,
            11,
            "the far up is 11 short, nothing recovers it"
        );
        let pressed = ControllerState {
            trigger_l: 200,
            ..rest
        };
        assert_eq!(sz.correct(pressed).trigger_l, 200, "triggers pass through");
    }

    #[test]
    fn a_hold_at_the_stop_is_held_back_even_before_the_span_is_established() {
        let mut sz = armed_at_zero();
        hold(&mut sz, at(255, 121), 0, T_SAT - POLL);
        assert_eq!(
            sz.candidate(T_SAT - POLL).unwrap().verdict,
            Verdict::Saturated
        );
        assert_eq!(sz.offset(), Offset::NONE);
        // Released before t_saturated: nothing, and the next rest starts clean.
        sz.sample(&at(128, 128), T_SAT);
        assert_eq!(sz.offset(), Offset::NONE);
    }

    /// The first trial on a real pad: it zeroed at full deflection,
    /// rest at exactly 0, a menu rest of a minute. Adopted at `t_saturated`,
    /// and the correction brings rest to centre and the far side to full.
    #[test]
    fn a_full_deflection_mis_zero_is_adopted_at_t_saturated() {
        let mut sz = armed_at_zero();
        let rest = at(126, 0);
        hold(&mut sz, rest, 0, T_SAT - POLL);
        assert_eq!(sz.offset(), Offset::NONE, "not before t_saturated");
        hold(&mut sz, rest, T_SAT, T_SAT + POLL);
        assert_eq!(sz.offset(), Offset { x: -2, y: -128 });
        assert_eq!(
            sz.candidate(T_SAT + POLL).unwrap().verdict,
            Verdict::Adopted
        );
        assert_eq!(fields(&sz.correct(rest)), fields(&at(128, 128)));
        assert_eq!(
            sz.correct(at(126, 127)).stick_y,
            255,
            "full deflection reads full"
        );
    }

    #[test]
    fn a_hold_near_the_stop_is_rejected_once_the_span_is_established() {
        let mut sz = armed_at_zero();
        let t = sweep_x(&mut sz, 128, 0, 0);
        let t = sweep_x(&mut sz, 0, 255, t);
        // Pinned just short of the stop, at an angle.
        hold(&mut sz, at(252, 100), t, t + T_LONG + SECOND);
        let c = sz.candidate(t + T_LONG + SECOND).unwrap();
        assert_eq!(c.verdict, Verdict::Saturated);
        assert_eq!(sz.offset(), Offset::NONE);
        // And adopted once it outlasts a plausible stop hold.
        hold(
            &mut sz,
            at(252, 100),
            t + T_LONG + 2 * SECOND,
            t + T_SAT + POLL,
        );
        assert_eq!(sz.offset(), Offset { x: 124, y: -28 });
    }

    /// A measured stop hold on a healthy pad: a left stop
    /// held at an angle read 3–9 on X, anchor 8, observed minimum 3 — one
    /// count outside the old margin of 4 — and was adopted at `t_long`. The
    /// stop's own spread plus the thumb's angle is the margin's floor.
    #[test]
    fn a_stop_held_at_an_angle_a_few_counts_off_the_minimum_is_saturated() {
        let mut sz = armed_at_zero();
        let t = sweep_x(&mut sz, 128, 3, 0);
        let t = sweep_x(&mut sz, 3, 255, t);
        hold(&mut sz, at(8, 174), t, t + T_LONG + SECOND);
        assert_eq!(
            sz.candidate(t + T_LONG + SECOND).unwrap().verdict,
            Verdict::Saturated
        );
        assert_eq!(sz.offset(), Offset::NONE);
    }

    /// At rail-up the resting value is both extremes; an unswept axis must
    /// accept its own rest or a pad that is never swept is never corrected.
    #[test]
    fn rail_up_then_release_with_no_sweep_is_accepted() {
        let mut sz = armed_at_zero();
        hold(&mut sz, at(60, 128), 0, T_LONG + SECOND);
        assert_eq!(sz.offset(), Offset { x: -68, y: 0 });
    }

    /// The same rest after a sweep is still accepted: 60 is well inside both
    /// extremes.
    #[test]
    fn a_rest_clear_of_the_extremes_is_accepted_after_a_sweep() {
        let mut sz = armed_at_zero();
        let t = sweep_x(&mut sz, 60, 0, 0);
        let t = sweep_x(&mut sz, 0, 187, t);
        hold(&mut sz, at(60, 128), t, t + T_LONG + SECOND);
        assert_eq!(sz.offset(), Offset { x: -68, y: 0 });
    }

    /// The margin's cost, pinned so a change to it is a decision: a mis-zero
    /// that rests within the margin of the clip waits for `t_saturated` once
    /// the far side has been swept.
    #[test]
    fn a_large_mis_zero_resting_within_the_margin_waits_after_a_sweep() {
        let mut sz = armed_at_zero();
        // d = 125: rest at 3, far right clips at 130.
        let t = sweep_x(&mut sz, 3, 0, 0);
        let t = sweep_x(&mut sz, 0, 130, t);
        hold(&mut sz, at(3, 128), t, t + T_LONG + SECOND);
        assert_eq!(
            sz.candidate(t + T_LONG + SECOND).unwrap().verdict,
            Verdict::Saturated
        );
        assert_eq!(sz.offset(), Offset::NONE);
        hold(
            &mut sz,
            at(3, 128),
            t + T_LONG + 2 * SECOND,
            t + T_SAT + POLL,
        );
        assert_eq!(
            sz.offset(),
            Offset { x: -125, y: 0 },
            "accepted at t_saturated"
        );
    }

    #[test]
    fn a_longer_neutral_rest_clears_an_earlier_correction() {
        let mut sz = armed_at_zero();
        hold(&mut sz, at(60, 128), 0, T_LONG + SECOND);
        assert_eq!(sz.offset(), Offset { x: -68, y: 0 });
        let t = sweep_x(&mut sz, 60, 128, T_LONG + 2 * SECOND);
        // Not longer: nothing changes.
        hold(&mut sz, at(128, 128), t, t + T_LONG);
        assert_eq!(sz.offset(), Offset { x: -68, y: 0 });
        assert_eq!(
            sz.candidate(t + T_LONG).unwrap().verdict,
            Verdict::NotLonger
        );
        // Longer: cleared. The bar is the first rest's whole length — it ran
        // on into the sweep's first sample, so 12 s and a poll.
        hold(
            &mut sz,
            at(128, 128),
            t + T_LONG + POLL,
            t + T_LONG + 3 * SECOND,
        );
        assert_eq!(sz.offset(), Offset::NONE);
        assert_eq!(
            sz.candidate(t + T_LONG + 3 * SECOND).unwrap().verdict,
            Verdict::Adopted
        );
    }

    #[test]
    fn a_longer_candidate_replaces_a_shorter_adoption() {
        let mut sz = armed_at_zero();
        hold(&mut sz, at(60, 128), 0, T_LONG + SECOND);
        let t = sweep_x(&mut sz, 60, 100, T_LONG + 2 * SECOND);
        hold(&mut sz, at(100, 140), t, t + T_LONG + 3 * SECOND);
        assert_eq!(sz.offset(), Offset { x: -28, y: 12 });
    }

    /// The bar is the adopted rest's whole length, not its first `t_long`.
    #[test]
    fn the_bar_is_the_whole_adopted_rest() {
        let mut sz = armed_at_zero();
        hold(&mut sz, at(60, 128), 0, 3 * T_LONG);
        let t = sweep_x(&mut sz, 60, 128, 3 * T_LONG + POLL);
        hold(&mut sz, at(128, 128), t, t + 2 * T_LONG);
        assert_eq!(
            sz.offset(),
            Offset { x: -68, y: 0 },
            "20 s does not beat 30 s"
        );
        hold(
            &mut sz,
            at(128, 128),
            t + 2 * T_LONG + POLL,
            t + 3 * T_LONG + SECOND,
        );
        assert_eq!(sz.offset(), Offset::NONE);
    }

    /// A button press ends the candidate and the clock restarts: a hold
    /// interrupted by a press does not accumulate to `t_long`.
    #[test]
    fn held_position_does_not_accumulate_across_a_button() {
        let mut sz = armed_at_zero();
        let held = at(236, 106);
        let six = 6 * SECOND + 4 * SECOND / 10;
        hold(&mut sz, held, 0, six);
        let mut pressed = held;
        pressed.buttons.a = true;
        let e = sz.sample(&pressed, six + POLL).unwrap();
        assert_eq!(e.verdict, Verdict::Short);
        assert!(e.duration < T_LONG);
        hold(&mut sz, held, six + 2 * POLL, six + 2 * POLL + six);
        assert_eq!(sz.offset(), Offset::NONE);
        assert_eq!(
            sz.candidate(six + 2 * POLL + six).unwrap().verdict,
            Verdict::Short
        );
    }

    /// A measured deliberate hold: 6.4 s within ±1 at (236, 106). Not adopted
    /// at `t_long` = 10 s; it would have been at 3 s.
    #[test]
    fn a_six_second_hold_is_not_adopted() {
        let mut sz = armed_at_zero();
        let six = 6 * SECOND + 4 * SECOND / 10;
        hold(&mut sz, at(236, 106), 0, six);
        sz.sample(&at(240, 106), six + POLL);
        assert_eq!(sz.offset(), Offset::NONE);
        let short = Config {
            t_long: 3 * SECOND,
            ..Config::PRODUCTION
        };
        let mut sz = StickZero::new(short);
        sz.rail_up(0);
        hold(&mut sz, at(236, 106), 0, six);
        assert_eq!(
            sz.offset(),
            Offset { x: 108, y: -22 },
            "3 s adopts a thumb hold"
        );
    }

    /// Two counts a poll is the slowest a measured sweep moved; no candidate
    /// outlives a poll.
    #[test]
    fn a_sweep_never_forms_a_candidate() {
        let mut sz = armed_at_zero();
        let mut longest = 0;
        let mut t = 0;
        for x in (0..=255u8).chain((0..=255u8).rev()).step_by(2) {
            if let Some(e) = sz.sample(&at(x, 128), t) {
                longest = longest.max(e.duration);
            }
            t += POLL;
        }
        // Two counts a poll stays inside ±3 of an anchor for one more
        // sample, and the turnaround (254, 255, 253, 251) for a few; the
        // measured sweep held for 0.6 s at most. Neither is within a decade of
        // `t_long` (666 polls).
        assert!(longest <= 6 * POLL, "a candidate lasted {longest} ticks");
        assert_eq!(sz.offset(), Offset::NONE);
    }

    #[test]
    fn a_trigger_squeeze_ends_a_candidate() {
        let mut sz = armed_at_zero();
        hold(&mut sz, at(60, 128), 0, T_LONG - SECOND);
        let squeezed = ControllerState {
            trigger_r: Config::PRODUCTION.trigger_max,
            ..at(60, 128)
        };
        let e = sz.sample(&squeezed, T_LONG - SECOND + POLL).unwrap();
        assert_eq!(e.verdict, Verdict::Short);
        assert!(
            sz.candidate(T_LONG).is_none(),
            "no candidate while squeezed"
        );
        let resting = ControllerState {
            trigger_r: Config::PRODUCTION.trigger_max - 1,
            ..at(60, 128)
        };
        sz.sample(&resting, T_LONG);
        assert!(sz.candidate(T_LONG).is_some(), "below the floor is rest");
    }

    #[test]
    fn rest_jitter_within_tolerance_keeps_the_candidate() {
        let mut sz = armed_at_zero();
        let mut t = 0;
        for i in 0..(T_LONG / POLL + 100) {
            let dy = [0u8, 1, 0, 1, 1, 0][usize::try_from(i % 6).unwrap()];
            assert!(sz.sample(&at(1, 116 + dy), t).is_none(), "jitter ended it");
            t += POLL;
        }
        assert_eq!(sz.offset(), Offset { x: -127, y: -12 });
    }

    /// The firmware publishes `ControllerState::default()` at controller loss
    /// without passing it through `correct`. This is what that bypass is
    /// worth: corrected, the neutral would not be neutral.
    #[test]
    fn the_synthetic_neutral_must_bypass_correction() {
        let mut sz = armed_at_zero();
        hold(&mut sz, at(60, 128), 0, T_LONG + SECOND);
        let neutral = ControllerState::default();
        assert_eq!(sz.correct(neutral).stick_x, 196);
        sz.controller_lost();
        assert_eq!(
            sz.last_before_loss().map(|s| fields(&s)),
            Some(fields(&at(60, 128)))
        );
        assert!(
            sz.candidate(T_LONG + 2 * SECOND).is_none(),
            "loss ends the candidate"
        );
        assert_eq!(
            sz.offset(),
            Offset { x: -68, y: 0 },
            "loss keeps the correction"
        );
    }

    #[test]
    fn rail_up_resets_everything() {
        let mut sz = armed_at_zero();
        let t = sweep_x(&mut sz, 60, 0, 0);
        let t = sweep_x(&mut sz, 0, 255, t);
        hold(&mut sz, at(60, 128), t, t + T_LONG + SECOND);
        assert_ne!(sz.offset(), Offset::NONE);
        let t = t + T_LONG + 2 * SECOND;
        sz.rail_up(t);
        assert_eq!(sz.offset(), Offset::NONE);
        assert!(sz.candidate(t).is_none());
        assert!(sz.last_before_loss().is_none());
        assert!(sz.armed(t + WINDOW - 1));
        // The span is gone with it: a rest at 250 is accepted again.
        hold(&mut sz, at(250, 128), t, t + T_LONG + SECOND);
        assert_eq!(sz.offset(), Offset { x: 122, y: 0 });
    }

    #[test]
    fn inside_deadzone_candidate_establishes_nothing_and_keeps_the_estimator_armed() {
        let mut sz = armed_at_zero();
        hold(&mut sz, at(130, 126), 0, T_LONG + SECOND);
        assert_eq!(
            sz.candidate(T_LONG + SECOND).unwrap().verdict,
            Verdict::Neutral
        );
        assert_eq!(sz.offset(), Offset::NONE);
        assert!(sz.armed(T_LONG + SECOND));
        // And a later, shorter mis-zero rest is not held to its length. The
        // sweep's tail would otherwise anchor the rest a couple of counts
        // short of 60 (inside the tolerance); one sample well away ends it.
        let t = sweep_x(&mut sz, 130, 60, T_LONG + 2 * SECOND);
        sz.sample(&at(90, 128), t);
        hold(&mut sz, at(60, 128), t + POLL, t + T_LONG + 2 * POLL);
        assert_eq!(sz.offset(), Offset { x: -68, y: 0 });
    }

    #[test]
    fn one_axis_outside_the_deadzone_establishes_the_pair() {
        let mut sz = armed_at_zero();
        hold(&mut sz, at(130, 60), 0, T_LONG + SECOND);
        assert_eq!(sz.offset(), Offset { x: 2, y: -68 });
    }

    #[test]
    fn window_end_disarms() {
        let mut sz = armed_at_zero();
        assert!(sz.armed(WINDOW - 1));
        assert!(!sz.armed(WINDOW));
        // A candidate that reaches t_long after the window has closed.
        let from = WINDOW - T_LONG / 2;
        hold(&mut sz, at(60, 128), from, from + T_LONG + SECOND);
        assert_eq!(
            sz.candidate(from + T_LONG + SECOND).unwrap().verdict,
            Verdict::Unarmed
        );
        assert_eq!(sz.offset(), Offset::NONE);
        // Re-arming while it runs adopts it on the next sample.
        sz.arm(from + T_LONG + SECOND);
        sz.sample(&at(60, 128), from + T_LONG + SECOND + POLL);
        assert_eq!(sz.offset(), Offset { x: -68, y: 0 });
    }

    #[test]
    fn unarmed_before_the_first_rail_up() {
        let mut sz = StickZero::new(Config::PRODUCTION);
        hold(&mut sz, at(60, 128), 0, T_LONG + SECOND);
        assert_eq!(sz.offset(), Offset::NONE);
    }

    #[test]
    fn redetect_arms_and_restarts_the_span_but_keeps_the_correction() {
        let mut sz = armed_at_zero();
        let t = sweep_x(&mut sz, 60, 0, 0);
        let t = sweep_x(&mut sz, 0, 255, t);
        hold(&mut sz, at(60, 128), t, t + T_LONG + SECOND);
        let correction = sz.offset();
        assert_ne!(correction, Offset::NONE);
        let t = WINDOW + SECOND;
        assert!(!sz.armed(t));
        sz.controller_lost();
        sz.redetected(t);
        assert!(sz.armed(t));
        assert_eq!(sz.offset(), correction);
        // Extremes seen before the loss no longer vouch: 250 is accepted,
        // and it is longer than the 11 s that set the correction.
        hold(&mut sz, at(250, 128), t, t + T_LONG + 2 * SECOND);
        assert_eq!(sz.offset(), Offset { x: 122, y: 0 });
    }

    #[test]
    fn an_ended_candidate_reports_its_length_offset_and_verdict() {
        let mut sz = armed_at_zero();
        hold(&mut sz, at(60, 140), 0, T_LONG + SECOND);
        let e = sz.sample(&at(100, 140), T_LONG + SECOND + POLL).unwrap();
        assert_eq!(e.duration, T_LONG + SECOND + POLL);
        assert_eq!(e.offset, Offset { x: -68, y: 12 });
        assert_eq!(e.verdict, Verdict::Adopted);
        assert!(
            sz.candidate(T_LONG + SECOND + POLL).is_some(),
            "the next starts at once"
        );
    }

    #[test]
    fn offset_implied_covers_the_whole_range() {
        assert_eq!(Offset::implied(&at(0, 255)), Offset { x: -128, y: 127 });
        assert_eq!(Offset::implied(&at(128, 128)), Offset::NONE);
        assert!(Offset { x: 4, y: -4 }.inside_deadzone());
        assert!(!Offset { x: 5, y: 0 }.inside_deadzone());
    }

    #[test]
    fn shift_clamps_both_ends() {
        assert_eq!(shift(0, 10), 0);
        assert_eq!(shift(250, -10), 255);
        assert_eq!(shift(128, -128), 255);
        assert_eq!(shift(128, 127), 1);
    }
    fn running(duration: u64) -> Ended {
        Ended {
            duration,
            offset: Offset { x: 0, y: -60 },
            verdict: Verdict::Short,
        }
    }

    #[test]
    fn heartbeat_beats_at_every_period_of_a_running_candidate() {
        let mut hb = Heartbeat::default();
        assert!(hb.note(Some(running(0))).is_none());
        assert!(hb.note(Some(running(SECOND))).is_none());
        assert_eq!(
            hb.note(Some(running(5 * SECOND))).map(|r| r.duration),
            Some(5 * SECOND)
        );
        assert!(hb.note(Some(running(7 * SECOND))).is_none());
        assert_eq!(
            hb.note(Some(running(10 * SECOND + POLL)))
                .map(|r| r.duration),
            Some(10 * SECOND + POLL)
        );
        assert!(hb.note(Some(running(14 * SECOND))).is_none());
    }

    #[test]
    fn heartbeat_restarts_on_a_younger_candidate() {
        let mut hb = Heartbeat::default();
        assert!(hb.note(Some(running(6 * SECOND))).is_some());
        // The next sample belongs to a new candidate: it ended the old one
        // and started in the same sample, so its duration is 0.
        assert!(hb.note(Some(running(0))).is_none());
        assert!(hb.note(Some(running(4 * SECOND))).is_none());
        assert!(hb.note(Some(running(5 * SECOND))).is_some());
    }

    #[test]
    fn heartbeat_resets_when_no_candidate_runs() {
        let mut hb = Heartbeat::default();
        assert!(hb.note(Some(running(9 * SECOND))).is_some());
        assert!(hb.note(None).is_none());
        // Not waiting for 14 s: the cadence belongs to the new candidate.
        assert!(hb.note(Some(running(5 * SECOND))).is_some());
    }
}
