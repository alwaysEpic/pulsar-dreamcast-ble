// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright 2025-2026 alwaysEpic

//! Host rumble onto the motor on Pulsar's CN3: the duty a host level asks for,
//! the kick that starts the motor from rest, and the bench tuning channel.
//!
//! The rule only. `ble::task` decodes the Output report with [`decode_report`],
//! `main.rs` hands the [`Request`] to the board, and `board::pulsarv1::Rumble`
//! plays the [`Program`] a [`Pattern`] comes to on PWM1. Nothing here touches
//! hardware, so the arithmetic that decides what the motor feels is tested on
//! the host.
//!
//! Duties are on a 0-255 scale ("raw 70" is 27 %), the scale
//! `rumble_send.py` sends, so the constants read in the units they were
//! measured in.

use crate::vibration::HOST_LEVEL_MAX;

/// The top of the duty scale: always on.
pub const DUTY_FULL: u8 = 255;

/// Duty for host level 1: 20 % (51 of 255).
///
/// Measured with one 3 V coin in the shell, PWM at 1 kHz: raw 40 (16 %)
/// spun but whined, raw 70 (27 %) was the best. A starting value, to be set
/// from what is felt at 20 kHz.
pub const FLOOR_DUTY: u8 = 51;

/// Duty for host level 100: 40 % (102 of 255).
///
/// Same measurement: raw 100 (39 %) felt right, raw 150 (59 %) rattled. Also the cap that
/// keeps a 3 V motor on the 5 V rail near 2 V average however hard a host asks.
pub const TOP_DUTY: u8 = 102;

/// Duty for the start kick: full on.
pub const KICK_DUTY: u8 = DUTY_FULL;

/// How long the kick lasts on a start from rest.
///
/// Long enough to break a small ERM's static friction at any level, short
/// enough that it is felt as the start of the effect, not a burst before it.
pub const KICK_MS: u16 = 30;

/// How long the level must have been zero for the next start to kick.
///
/// Without it a host toggling its level — 30 ms on, 15 ms off — earned a full
/// kick every cycle, about 67 % average duty, past the [`TOP_DUTY`] cap. At
/// 100 ms the worst on/off pattern averages `KICK_MS / (KICK_MS + 100)`, 23 %,
/// so no host pattern holds the motor above the top.
pub const KICK_REST_MS: u64 = 100;

/// The PWM frequency the production rule runs at, in kHz.
///
/// Above hearing: at 1 kHz the coin whined at low duty.
/// Whether 20 kHz costs strength — Q1 switching slowly on ~2 mA of base drive —
/// is not yet measured.
pub const PWM_KHZ: u8 = 20;

/// The highest PWM frequency the tuning channel accepts, in kHz.
pub const PWM_KHZ_MAX: u8 = 25;

/// The PWM peripheral's clock with no prescaler, in kHz (nRF52840: 16 MHz).
pub const PWM_CLOCK_KHZ: u16 = 16_000;

/// Enable-mask bit that turns an Output report into a tuning request.
///
/// Bit 7 sits in the descriptor's constant padding nibble, so no host that
/// follows the descriptor sets it.
pub const TUNE_FLAG: u8 = 0x80;

/// The tuning channel's kick is sent in units of this many milliseconds.
pub const KICK_UNIT_MS: u16 = 5;

/// The longest pulse half-period: 1 Hz. Bounds the PWM sequence buffers in
/// tuning builds, one sample per millisecond.
pub const PULSE_HALF_MS_MAX: u16 = 500;

/// The longest off-phase in samples: the half-period and the one sample the
/// PWM cuts short at the end of each cycle (see [`Program`]).
pub const PULSE_OFF_SAMPLES_MAX: u16 = PULSE_HALF_MS_MAX + 1;

/// The steady duty for a host level: 0 is off, 1-100 spread from
/// [`FLOOR_DUTY`] to [`TOP_DUTY`], rounded to nearest. Levels above the
/// descriptor's 100 are taken as 100.
#[must_use]
#[expect(
    clippy::cast_possible_truncation,
    reason = "the quotient is at most TOP_DUTY - FLOOR_DUTY, which fits a u8"
)]
pub const fn running_duty(level: u8) -> u8 {
    if level == 0 {
        return 0;
    }
    let level = if level > HOST_LEVEL_MAX {
        HOST_LEVEL_MAX
    } else {
        level
    };
    // 1..=100 → 0..=99 steps of the span. Widened: 51 * 99 does not fit a u8.
    let span = (TOP_DUTY - FLOOR_DUTY) as u16;
    let steps = (HOST_LEVEL_MAX - 1) as u16;
    let above_floor = (span * (level - 1) as u16 + steps / 2) / steps;
    FLOOR_DUTY + above_floor as u8
}

/// What the motor is to do from now until told otherwise.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pattern {
    /// Stopped: the PWM off and the line low.
    Off,
    /// `kick` for `kick_ms` (none when 0), then `duty` held.
    Steady {
        khz: u8,
        kick: u8,
        kick_ms: u16,
        duty: u8,
    },
    /// On for `half_ms`, off for `half_ms`, for ever. Each on-phase opens with
    /// `kick_ms` of `kick`, since the motor has run down during the off-phase.
    Pulse {
        khz: u8,
        kick: u8,
        kick_ms: u16,
        duty: u8,
        half_ms: u16,
    },
}

/// A [`Pattern`] as the PWM plays it.
///
/// Every sample is held `sample_periods` PWM periods. Sequence 0 is
/// `on_samples` samples, the first `kick_samples` at `kick` and the rest at
/// `duty`. With `off_samples` `None` it plays once and its last sample is held
/// ("the PWM generation will then continue with the last loaded value", nRF52840
/// PS, PWM). Otherwise sequence 1 is `off_samples` samples at zero and the two
/// loop for ever.
///
/// **Each phase of a loop is a run of short samples, never one long one.** The
/// PWM drops the last sample's `REFRESH` when a loop ends: "SEQ[n].REFRESH and
/// SEQ[n].ENDDELAY are ignored at the end of a complex sequence, indicated by a
/// LOOPSDONE event" (PS, PWM). Holding the whole off-phase in one
/// stretched sample gives the pulse no off-phase at all.
/// Now the off-phase carries one sample more than its length, and that is the
/// one the PWM cuts to about a period.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Program {
    pub khz: u8,
    pub kick: u8,
    pub kick_samples: u16,
    pub duty: u8,
    pub on_samples: u16,
    pub sample_periods: u32,
    pub off_samples: Option<u16>,
}

impl Pattern {
    /// The PWM program for this pattern; `None` for [`Pattern::Off`].
    #[must_use]
    pub const fn program(self) -> Option<Program> {
        match self {
            Self::Off => None,
            Self::Steady {
                khz,
                kick,
                kick_ms,
                duty,
            } => {
                let khz = clamp_khz(khz);
                Some(if kick_ms == 0 {
                    Program {
                        khz,
                        kick,
                        kick_samples: 0,
                        duty,
                        on_samples: 1,
                        sample_periods: 1,
                        off_samples: None,
                    }
                } else {
                    // Two samples of the kick's length; the second is held.
                    Program {
                        khz,
                        kick,
                        kick_samples: 1,
                        duty,
                        on_samples: 2,
                        sample_periods: kick_ms as u32 * khz as u32,
                        off_samples: None,
                    }
                })
            }
            Self::Pulse {
                khz,
                kick,
                kick_ms,
                duty,
                half_ms,
            } => {
                let khz = clamp_khz(khz);
                let half_ms = if half_ms == 0 {
                    1
                } else if half_ms > PULSE_HALF_MS_MAX {
                    PULSE_HALF_MS_MAX
                } else {
                    half_ms
                };
                // One sample per millisecond in both phases, so the kick can end
                // anywhere in the on-phase and the sample the loop cuts short
                // is the off-phase's spare one.
                Some(Program {
                    khz,
                    kick,
                    kick_samples: if kick_ms > half_ms { half_ms } else { kick_ms },
                    duty,
                    on_samples: half_ms,
                    sample_periods: khz as u32,
                    off_samples: Some(half_ms + 1),
                })
            }
        }
    }
}

/// A PWM frequency the hardware is asked for: 0 means the production
/// [`PWM_KHZ`], anything above [`PWM_KHZ_MAX`] is taken as the maximum.
#[must_use]
pub const fn clamp_khz(khz: u8) -> u8 {
    if khz == 0 {
        PWM_KHZ
    } else if khz > PWM_KHZ_MAX {
        PWM_KHZ_MAX
    } else {
        khz
    }
}

/// The PWM counter top for `khz` with no prescaler: one period is this many
/// 16 MHz ticks. 800 at 20 kHz, 16 000 at 1 kHz — inside the counter's 15 bits.
#[must_use]
pub const fn countertop(khz: u8) -> u16 {
    PWM_CLOCK_KHZ / clamp_khz(khz) as u16
}

/// The compare value that gives `duty` (of 255) on a counter topping at `top`.
#[must_use]
#[expect(
    clippy::cast_possible_truncation,
    reason = "duty <= 255 makes the quotient at most top, a u16"
)]
pub const fn compare(duty: u8, top: u16) -> u16 {
    (duty as u32 * top as u32 / DUTY_FULL as u32) as u16
}

/// The production rule's state: the host level, the kick in hand, and how long
/// the motor has been at rest.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Drive {
    level: u8,
    /// The kick runs until here; at or before now when there is none.
    kick_until_ms: u64,
    /// When the level last went to zero; `None` before the first start, which
    /// counts as a long rest.
    resting_since_ms: Option<u64>,
}

impl Drive {
    /// At rest.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            level: 0,
            kick_until_ms: 0,
            resting_since_ms: None,
        }
    }

    /// The host asked for `level` (0-100) at `now_ms`.
    ///
    /// A start after at least [`KICK_REST_MS`] at zero opens a kick. A change
    /// while running does not, and neither does a start after a shorter gap —
    /// though a kick that gap interrupted runs out its time.
    pub const fn set_level(&mut self, level: u8, now_ms: u64) {
        if level == 0 {
            if self.level != 0 {
                self.resting_since_ms = Some(now_ms);
            }
        } else if self.level == 0 {
            let rested = match self.resting_since_ms {
                None => true,
                Some(at) => now_ms.saturating_sub(at) >= KICK_REST_MS,
            };
            if rested {
                self.kick_until_ms = now_ms.saturating_add(KICK_MS as u64);
            }
        }
        self.level = level;
    }

    /// The duty at `now_ms`.
    #[must_use]
    pub const fn duty(&self, now_ms: u64) -> u8 {
        let running = running_duty(self.level);
        if running == 0 {
            0
        } else if now_ms < self.kick_until_ms && KICK_DUTY > running {
            KICK_DUTY
        } else {
            running
        }
    }

    /// What to play from `now_ms`: the rest of any kick, then the running duty.
    #[must_use]
    #[expect(
        clippy::cast_possible_truncation,
        reason = "the remainder is at most KICK_MS, a u16"
    )]
    pub const fn pattern(&self, now_ms: u64) -> Pattern {
        let running = running_duty(self.level);
        if running == 0 {
            return Pattern::Off;
        }
        let kick_ms = if now_ms < self.kick_until_ms && KICK_DUTY > running {
            (self.kick_until_ms - now_ms) as u16
        } else {
            0
        };
        Pattern::Steady {
            khz: PWM_KHZ,
            kick: KICK_DUTY,
            kick_ms,
            duty: running,
        }
    }
}

/// A tuning request: the bench overriding the production rule.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Tune {
    /// Raw duty, 0-255. **255 puts nearly 5 V across a 3 V motor.**
    pub duty: u8,
    /// Pulse rate in Hz at 50 % on-time; 0 is steady.
    pub pulse_hz: u8,
    /// Start kick at [`KICK_DUTY`]; 0 is none.
    pub kick_ms: u16,
    /// PWM frequency in kHz, 1-[`PWM_KHZ_MAX`].
    pub khz: u8,
}

impl Tune {
    /// What the motor plays. The kick runs at the start whatever the motor was
    /// doing — a tuning request is explicit — and at every on-phase of a pulse.
    #[must_use]
    pub const fn pattern(&self) -> Pattern {
        if self.duty == 0 {
            return Pattern::Off;
        }
        let khz = clamp_khz(self.khz);
        if self.pulse_hz == 0 {
            return Pattern::Steady {
                khz,
                kick: KICK_DUTY,
                kick_ms: self.kick_ms,
                duty: self.duty,
            };
        }
        // Half of 1000 / hz ms, rounded to nearest: 62.5 ms at 8 Hz is 63.
        let hz = self.pulse_hz as u16;
        let half_ms = (PULSE_HALF_MS_MAX + hz / 2) / hz;
        Pattern::Pulse {
            khz,
            kick: KICK_DUTY,
            kick_ms: self.kick_ms,
            duty: self.duty,
            half_ms: if half_ms == 0 { 1 } else { half_ms },
        }
    }
}

/// What a rumble Output report asks of the motor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Request {
    /// A host level 0-100, through the production rule.
    Level(u8),
    /// The bench tuning channel.
    Tune(Tune),
}

impl Request {
    /// The level a vibration pack is driven at for this request. A tuning
    /// request is for CN3 alone; a pack is told to stop, so a tuning session
    /// never leaves one running.
    #[must_use]
    pub const fn pack_level(self) -> u8 {
        match self {
            Self::Level(level) => level,
            Self::Tune(_) => 0,
        }
    }
}

/// Decode the Xbox rumble Output report (ID 3, 8 bytes): enable mask, four
/// magnitudes 0-100, duration, start delay, loop count.
///
/// A host level is the strongest magnitude while any actuator is enabled.
/// With `tuning` (the `rumble-tune` bench feature) and [`TUNE_FLAG`] set in
/// the mask, the report is instead a [`Tune`]: byte 1 the raw duty, the
/// duration byte the PWM kHz, the delay byte the pulse rate in Hz, the loop
/// byte the kick in [`KICK_UNIT_MS`] units. Without `tuning` the flag is just
/// another enable bit, so a production build reads every report as a level.
#[must_use]
pub const fn decode_report(report: &[u8; 8], tuning: bool) -> Request {
    let mask = report[0];
    if tuning && mask & TUNE_FLAG != 0 {
        return Request::Tune(Tune {
            duty: report[1],
            pulse_hz: report[6],
            kick_ms: report[7] as u16 * KICK_UNIT_MS,
            khz: clamp_khz(report[5]),
        });
    }
    if mask == 0 {
        return Request::Level(0);
    }
    let mut level = 0;
    let mut i = 1;
    while i < 5 {
        if report[i] > level {
            level = report[i];
        }
        i += 1;
    }
    Request::Level(level)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn level_zero_is_off() {
        assert_eq!(running_duty(0), 0);
        let mut drive = Drive::new();
        drive.set_level(0, 1_000);
        assert_eq!(drive.duty(1_000), 0);
        assert_eq!(drive.pattern(1_000), Pattern::Off);
    }

    #[test]
    fn level_one_reaches_the_floor_once_the_kick_is_over() {
        assert_eq!(running_duty(1), FLOOR_DUTY);
        let mut drive = Drive::new();
        drive.set_level(1, 0);
        assert_eq!(drive.duty(0), KICK_DUTY);
        assert_eq!(drive.duty(u64::from(KICK_MS)), FLOOR_DUTY);
    }

    #[test]
    fn level_100_reaches_the_top_and_nothing_goes_past_it() {
        assert_eq!(running_duty(100), TOP_DUTY);
        assert_eq!(running_duty(101), TOP_DUTY);
        assert_eq!(running_duty(255), TOP_DUTY);
    }

    #[test]
    fn the_mapping_is_monotonic_and_inside_the_floor_and_top() {
        let mut last = 0;
        for level in 0..=u8::MAX {
            let d = running_duty(level);
            assert!(d >= last, "level {level}: {d} < {last}");
            if level > 0 {
                assert!((FLOOR_DUTY..=TOP_DUTY).contains(&d));
            }
            last = d;
        }
    }

    #[test]
    fn the_midpoint_lands_midway() {
        // 51 + 51 * 49 / 99 = 76.2
        assert_eq!(running_duty(50), 76);
    }

    #[test]
    fn the_drive_kicks_from_rest_then_runs() {
        let mut drive = Drive::new();
        assert_eq!(drive.pattern(0), Pattern::Off);
        drive.set_level(50, 1_000);
        assert_eq!(
            drive.pattern(1_000),
            Pattern::Steady {
                khz: PWM_KHZ,
                kick: KICK_DUTY,
                kick_ms: KICK_MS,
                duty: 76
            }
        );
        assert_eq!(drive.duty(1_000 + u64::from(KICK_MS) - 1), KICK_DUTY);
        assert_eq!(drive.duty(1_000 + u64::from(KICK_MS)), 76);
    }

    #[test]
    fn a_level_change_while_running_gives_no_second_kick() {
        let mut drive = Drive::new();
        drive.set_level(50, 1_000);
        drive.set_level(100, 2_000);
        assert_eq!(drive.duty(2_000), TOP_DUTY);
        assert_eq!(
            drive.pattern(2_000),
            Pattern::Steady {
                khz: PWM_KHZ,
                kick: KICK_DUTY,
                kick_ms: 0,
                duty: TOP_DUTY
            }
        );
    }

    #[test]
    fn a_change_inside_the_kick_keeps_the_kick_s_original_end() {
        let mut drive = Drive::new();
        drive.set_level(10, 1_000);
        drive.set_level(90, 1_010);
        match drive.pattern(1_010) {
            Pattern::Steady { kick_ms, .. } => assert_eq!(kick_ms, KICK_MS - 10),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_full_rest_kicks_again() {
        let mut drive = Drive::new();
        drive.set_level(50, 1_000);
        drive.set_level(0, 2_000);
        assert_eq!(drive.pattern(2_000), Pattern::Off);
        drive.set_level(50, 2_000 + KICK_REST_MS);
        assert_eq!(drive.duty(2_000 + KICK_REST_MS), KICK_DUTY);
    }

    #[test]
    fn a_shorter_gap_does_not_kick_again() {
        let mut drive = Drive::new();
        drive.set_level(50, 1_000);
        drive.set_level(0, 2_000);
        drive.set_level(50, 2_000 + KICK_REST_MS - 1);
        assert_eq!(drive.duty(2_000 + KICK_REST_MS - 1), 76);
    }

    #[test]
    fn a_gap_inside_the_kick_lets_it_run_out_its_time_and_no_more() {
        let mut drive = Drive::new();
        drive.set_level(50, 1_000);
        drive.set_level(0, 1_010);
        assert_eq!(drive.duty(1_010), 0);
        drive.set_level(50, 1_020);
        assert_eq!(drive.duty(1_020), KICK_DUTY);
        assert_eq!(drive.duty(1_000 + u64::from(KICK_MS)), 76);
    }

    /// Mean duty, once past the start, of a host sending `level` for `on_ms`
    /// then 0 for `off_ms`, over and over: one sample a millisecond.
    fn steady_state_mean_duty(level: u8, on_ms: u64, off_ms: u64) -> u64 {
        const WARM_UP_MS: u64 = 1_000;
        const WINDOW_MS: u64 = 10_000;
        let mut drive = Drive::new();
        let period = on_ms + off_ms;
        let mut sum = 0;
        for now in 0..WARM_UP_MS + WINDOW_MS {
            let phase = now % period;
            if phase == 0 {
                drive.set_level(level, now);
            } else if phase == on_ms {
                drive.set_level(0, now);
            }
            if now >= WARM_UP_MS {
                sum += u64::from(drive.duty(now));
            }
        }
        sum / WINDOW_MS
    }

    #[test]
    fn no_on_off_pattern_holds_the_motor_above_the_top() {
        // Without the rest gate, 30 ms on / 15 ms off kicks every cycle, ~67 %.
        for on_ms in [1, 5, 10, 15, 20, 29, 30, 31, 45, 60, 100, 250] {
            for off_ms in [1, 5, 10, 15, 30, 50, 99, 100, 101, 150, 400] {
                let mean = steady_state_mean_duty(100, on_ms, off_ms);
                assert!(
                    mean <= u64::from(TOP_DUTY),
                    "{on_ms} ms on / {off_ms} ms off: mean duty {mean}"
                );
            }
        }
    }

    #[test]
    fn countertop_and_compare_cover_the_frequency_range() {
        assert_eq!(countertop(20), 800);
        assert_eq!(countertop(1), 16_000);
        assert_eq!(countertop(25), 640);
        assert_eq!(countertop(0), 800);
        assert_eq!(countertop(200), 640);
        assert_eq!(compare(0, 800), 0);
        assert_eq!(compare(DUTY_FULL, 800), 800);
        assert_eq!(compare(70, 800), 219);
    }

    #[test]
    fn a_steady_kick_is_two_samples_of_the_kick_s_length() {
        let program = Pattern::Steady {
            khz: 20,
            kick: KICK_DUTY,
            kick_ms: 30,
            duty: 76,
        }
        .program()
        .unwrap();
        assert_eq!(program.on_samples, 2);
        assert_eq!(program.kick_samples, 1);
        assert_eq!(program.sample_periods, 600); // 30 ms at 20 kHz
        assert_eq!(program.off_samples, None);
    }

    #[test]
    fn steady_without_a_kick_is_one_held_sample() {
        let program = Pattern::Steady {
            khz: 1,
            kick: KICK_DUTY,
            kick_ms: 0,
            duty: 70,
        }
        .program()
        .unwrap();
        assert_eq!((program.on_samples, program.kick_samples), (1, 0));
        assert_eq!(program.off_samples, None);
        assert_eq!(Pattern::Off.program(), None);
    }

    #[test]
    fn a_pulse_is_millisecond_samples_in_both_phases() {
        let tune = Tune {
            duty: 100,
            pulse_hz: 8,
            kick_ms: 15,
            khz: 20,
        };
        let program = tune.pattern().program().unwrap();
        assert_eq!(program.on_samples, 63); // 62.5 ms rounded
        assert_eq!(program.sample_periods, 20); // 1 ms at 20 kHz
        assert_eq!(program.kick_samples, 15);
        // 63 ms and the spare sample the loop's end cuts to a period.
        assert_eq!(program.off_samples, Some(64));
    }

    #[test]
    fn no_phase_of_a_pulse_rests_on_one_long_sample() {
        // The PWM ignores the last sample's REFRESH when a loop ends (PS, PWM),
        // so a phase held in one stretched sample would play for one period.
        for hz in [1, 4, 6, 8, 12, 255] {
            for khz in [1, 20, 25] {
                let program = Tune {
                    duty: 100,
                    pulse_hz: hz,
                    kick_ms: 0,
                    khz,
                }
                .pattern()
                .program()
                .unwrap();
                assert_eq!(program.sample_periods, u32::from(khz), "1 ms a sample");
                assert!(program.on_samples >= 2);
                assert_eq!(program.off_samples, Some(program.on_samples + 1));
            }
        }
    }

    #[test]
    fn pulse_rates_round_to_the_nearest_millisecond() {
        let half = |hz| match (Tune {
            duty: 100,
            pulse_hz: hz,
            kick_ms: 0,
            khz: 20,
        })
        .pattern()
        {
            Pattern::Pulse { half_ms, .. } => half_ms,
            other => panic!("{other:?}"),
        };
        assert_eq!(half(1), PULSE_HALF_MS_MAX);
        assert_eq!(half(4), 125);
        assert_eq!(half(6), 83);
        assert_eq!(half(8), 63);
        assert_eq!(half(255), 2);
    }

    #[test]
    fn a_kick_longer_than_the_on_phase_fills_it_and_no_more() {
        let program = Pattern::Pulse {
            khz: 20,
            kick: KICK_DUTY,
            kick_ms: 1_275,
            duty: 100,
            half_ms: 63,
        }
        .program()
        .unwrap();
        assert_eq!(program.kick_samples, 63);
    }

    #[test]
    fn a_pulse_never_outgrows_the_sequence_buffer() {
        for half_ms in [0, 1, PULSE_HALF_MS_MAX, PULSE_HALF_MS_MAX + 1, u16::MAX] {
            let program = Pattern::Pulse {
                khz: 20,
                kick: KICK_DUTY,
                kick_ms: 0,
                duty: 100,
                half_ms,
            }
            .program()
            .unwrap();
            assert!((1..=PULSE_HALF_MS_MAX).contains(&program.on_samples));
            assert!(program.off_samples.unwrap() <= PULSE_OFF_SAMPLES_MAX);
        }
    }

    #[test]
    fn tune_with_zero_duty_is_off() {
        let tune = Tune {
            duty: 0,
            pulse_hz: 8,
            kick_ms: 30,
            khz: 20,
        };
        assert_eq!(tune.pattern(), Pattern::Off);
    }

    #[test]
    fn a_host_report_is_the_strongest_enabled_magnitude() {
        let report = [0x0F, 10, 60, 30, 0, 0xFF, 0, 0];
        assert_eq!(decode_report(&report, false), Request::Level(60));
        assert_eq!(decode_report(&report, true), Request::Level(60));
        let disabled = [0x00, 10, 60, 30, 0, 0, 0, 0];
        assert_eq!(decode_report(&disabled, true), Request::Level(0));
    }

    #[test]
    fn the_tune_flag_is_read_only_in_a_tuning_build() {
        let report = [0x80 | 0x0F, 70, 0, 0, 0, 1, 8, 6];
        assert_eq!(decode_report(&report, false), Request::Level(70));
        assert_eq!(
            decode_report(&report, true),
            Request::Tune(Tune {
                duty: 70,
                pulse_hz: 8,
                kick_ms: 30,
                khz: 1
            })
        );
    }

    #[test]
    fn a_tune_frequency_out_of_range_is_brought_into_it() {
        let zero = [0x80, 70, 0, 0, 0, 0, 0, 0];
        let high = [0x80, 70, 0, 0, 0, 99, 0, 0];
        assert!(matches!(
            decode_report(&zero, true),
            Request::Tune(Tune { khz: PWM_KHZ, .. })
        ));
        assert!(matches!(
            decode_report(&high, true),
            Request::Tune(Tune {
                khz: PWM_KHZ_MAX,
                ..
            })
        ));
    }

    #[test]
    fn a_tuning_request_stops_a_pack() {
        let tune = decode_report(&[0x80, 200, 0, 0, 0, 20, 0, 0], true);
        assert_eq!(tune.pack_level(), 0);
        assert_eq!(Request::Level(42).pack_level(), 42);
    }
}
