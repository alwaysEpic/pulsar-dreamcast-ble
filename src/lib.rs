// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright 2025-2026 alwaysEpic

//! Bluetooth LE adapter for Dreamcast controllers.
//!
//! Speaks the Dreamcast Maple Bus protocol over GPIO and presents controller
//! input as an Xbox One S BLE HID gamepad. Built on Embassy async with the
//! Nordic `SoftDevice` S140 BLE stack.

#![no_std]

use embassy_sync::blocking_mutex::raw::{CriticalSectionRawMutex, ThreadModeRawMutex};
use embassy_sync::signal::Signal;

/// RTT print macro — compiles to nothing when the `rtt` feature is disabled.
///
/// Formats into a stack buffer FIRST, then hands the finished string to RTT:
/// `rprintln!` runs the entire `format_args` rendering inside rtt-target's
/// critical section, and a ~120-char POLLTIME line with ten integer
/// conversions is a 50-200µs interrupt blackout. At 2 log lines/sec that
/// produced stochastic SoftDevice assertion panics (~1/min) in every
/// instrumented build of 2026-06-10/11 — see `poll_timing`'s module docs for
/// the full post-mortem. With pre-formatting, the critical section shrinks
/// to a memcpy of the rendered bytes. Lines over 256 chars are truncated.
#[cfg(feature = "rtt")]
#[macro_export]
macro_rules! log {
    ($($arg:tt)*) => {{
        use core::fmt::Write as _;
        let mut _s: heapless::String<256> = heapless::String::new();
        let _ = core::write!(_s, $($arg)*);
        rtt_target::rprintln!("{}", _s.as_str());
    }};
}

/// RTT print macro — compiles to nothing when the `rtt` feature is disabled.
#[cfg(not(feature = "rtt"))]
#[macro_export]
macro_rules! log {
    ($($arg:tt)*) => {{}};
}

/// RTT init — compiles to nothing when the `rtt` feature is disabled.
#[cfg(feature = "rtt")]
#[macro_export]
macro_rules! log_init {
    () => {
        rtt_target::rtt_init_print!()
    };
}

/// RTT init — compiles to nothing when the `rtt` feature is disabled.
#[cfg(not(feature = "rtt"))]
#[macro_export]
macro_rules! log_init {
    () => {{}};
}

pub mod ble;
pub mod board;
pub mod button;
pub mod maple;
pub mod panic_handler;
#[cfg(feature = "poll-period-debug")]
pub mod poll_period;
#[cfg(feature = "poll-timing")]
pub mod poll_timing;
pub mod vmu;

/// Count of poll-loop body-budget overruns: iterations whose body (poll top
/// to pacer, excluding all pacer waiting) ran past `BODY_BUDGET_MS`.
///
/// With
/// the radio-quiet gate active a body only exceeds the budget when its Maple
/// transaction collided anyway (retries) or something new got slow — so this
/// is the always-compiled production self-check for a bad roll or a gate
/// regression (see the 2026-08-05 board bring-up measurements: on
/// the pre-gate builds, collision-dwelling rolls announced themselves here
/// at ~37/s). Read out over the HID side channel by the `poll-period-debug`
/// feature (tag `0xB5`).
pub static POLL_OVERRUNS: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);

/// BLE HID notification interval (~125Hz, matches Xbox One S).
pub const NOTIFY_INTERVAL_MS: u64 = 8;

/// Delay before sending the first HID notify, giving the host time to
/// finish service discovery and write the CCCD that subscribes to
/// notifications.
///
/// A courtesy, not a guard. Reports sent to an encrypted host before it
/// subscribes fail, but `maple_protocol::notify_budget` does not count that
/// toward `MAX_NOTIFY_FAILURES` — it used to, and this guess was then the only
/// thing standing between a slow-subscribing host and a hang-up. `BlueZ` on a
/// fresh pairing subscribes at ~2.6 s against the ~2.1 s this delay produces,
/// and was dropped for it.
///
/// Original value 5000 ms (commit 1d66d2c) bundled pairing time too. 1500 ms
/// covers discovery + CCCD write on macOS, which completes in well under 1 s;
/// a host that takes longer just sees its first report a few ticks after it
/// subscribes.
pub const SERVICE_DISCOVERY_DELAY_MS: u64 = 1500;

/// Max consecutive counted notify failures before disconnecting — which
/// failures count is `maple_protocol::notify_budget`'s rule.
///
/// On an encrypted link queue-full and not-yet-subscribed are excluded: at
/// `NOTIFY_INTERVAL_MS` this budget is 88 ms, and a marginal link stalls for
/// longer than that routinely while the host's supervision timeout would wait
/// 4000 ms. On an unencrypted link every due report counts, so this is also how
/// long a peer that never encrypts may hold the connection once reports start.
pub const MAX_NOTIFY_FAILURES: u8 = 10;

/// How often the BLE task drains the VMU storage egress, in ms.
///
/// The same 8 ms as the HID cadence, and for the same reason: one connection
/// event per interval is the most the SoftDevice can send anything in, so a
/// faster tick only finds a full queue. A whole block is four notifications,
/// which at this tick is ~32 ms of link time against a ~13 ms decode — the
/// decoder, not the link, is what paces a pull.
///
/// Sharing the air with HID is not a concern by construction: reads are served
/// only while the pad is idle, so the reports this competes with are the
/// unchanging ones.
pub const VMU_DRAIN_INTERVAL_MS: u64 = 8;

/// Timeout before entering sleep when disconnected (ms). A link that was lost
/// rather than ended gets longer — see `maple_protocol::reconnect_window`.
pub const SLEEP_TIMEOUT_MS: u64 = maple_protocol::reconnect_window::SEARCH_MS;

/// Latest raw Dreamcast controller sample shared between thread-mode tasks.
///
/// The Maple producer publishes every successful poll, including small analog
/// movements that [`maple::ControllerState::state_changed`] intentionally
/// filters out for inactivity/HID wake purposes. The active BLE personality is
/// the single consumer: normal HID during ordinary boots, or `LiveInput` during
/// an exclusive configuration boot.
///
/// Both sides run on Embassy's one thread-mode executor and neither accesses
/// this slot from an interrupt. `ThreadModeRawMutex` therefore gives a
/// whole-value latest-sample handoff without masking SoftDevice interrupts on
/// every ~66 Hz Maple poll. It also asserts if that executor-only invariant is
/// accidentally broken later.
pub static RAW_CONTROLLER_STATE: Signal<ThreadModeRawMutex, maple::ControllerState> = Signal::new();

/// Signal to trigger sync/pairing mode (opens a bond-replacement window).
pub static SYNC_MODE: Signal<CriticalSectionRawMutex, ()> = Signal::new();

/// Signal to switch active BLE profile and reset. Carries the new `ProfileId`.
pub static PROFILE_CHANGE: Signal<CriticalSectionRawMutex, ble::ProfileId> = Signal::new();

/// Set by the button task on a 10-second hold to request a graceful System Off.
///
/// The main task picks this up, writes a "BYE" splash to the VMU, briefly
/// holds, then enters System Off. Avoids sleeping mid-write so the goodbye
/// frame actually lands on the LCD.
pub static GOODBYE_PENDING: core::sync::atomic::AtomicBool =
    core::sync::atomic::AtomicBool::new(false);

/// Set by the button task when the sleep hold reaches
/// [`maple_protocol::sync_hold::FORCE_OFF_MS`]: the goodbye is no longer
/// deferrable.
///
/// The 7 s goodbye waits while the VMU storage service is draining acked
/// saves onto the card — sleeping mid-drain loses them, and a reboot moves the
/// generation so the dongle cannot replay them. pulsarv1 has no power switch,
/// so a person must still be able to end a drain that will not finish; the
/// hold to 15 s is that escape, documented as emergency behaviour rather than
/// a timeout.
pub static SHUTDOWN_FORCED: core::sync::atomic::AtomicBool =
    core::sync::atomic::AtomicBool::new(false);

/// Set by the BLE task on the rising edge of the Guide chord (L+R+Start held).
///
/// The main poll loop picks this up and briefly flashes a "home" glyph on the
/// VMU LCD, then resumes normal content. Purely cosmetic and strictly
/// best-effort: a single non-blocking atomic store on the BLE side, and the
/// main loop is free to drop it (goodbye in flight, frame CRC-collision) — it
/// must never perturb Maple bus timing or the controller poll.
pub static GUIDE_GLYPH_PENDING: core::sync::atomic::AtomicBool =
    core::sync::atomic::AtomicBool::new(false);

/// Mirror of the Dreamcast controller's Start button.
///
/// Updated by the main task's poll loop on every `Get Condition`
/// (`RAW_CONTROLLER_STATE` can't serve here: it is a consumed latest-value
/// slot).
///
/// Cleared on
/// every failed poll and on leaving the poll loop, so it can never report a
/// stale press. The button task reads it during a sync-button hold to detect
/// the OTA DFU gesture — which therefore only works while a controller is
/// powered and being polled (Phase 3), the only time Start is observable at
/// all.
pub static MAPLE_START_HELD: core::sync::atomic::AtomicBool =
    core::sync::atomic::AtomicBool::new(false);

/// Set by the button task when the OTA DFU gesture (sync + Start past 5s)
/// fires.
///
/// The main poll loop consumes it: the reboot must come from the main
/// task, not the button task, because main owns the Maple bus — it can land a
/// "BOOT" splash on the VMU first and reset between polls instead of mid-write.
///
/// Main also owns the battery gauge, so the gate lives there too: below
/// `DFU_MIN_BATTERY_PCT` and not charging, the request is refused with a held
/// "CHRG" splash instead of a reboot.
/// The splash then survives into DFU mode as the "updating" indicator: the LCD
/// holds its last frame while dock power holds, and on pulsarv1 the 5V rail is
/// the IP5306's autonomous boost, which an MCU reset doesn't touch.
pub static DFU_PENDING: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

/// One-boot request for the isolated browser-configuration personality.
///
/// GPREGRET2 bit 2 is deliberately outside both shipped bootloaders' entry
/// protocol: Adafruit does not inspect GPREGRET2, while the Nordic secure
/// bootloader reserves a masked `0xA9` pattern and leaves this low bit for
/// application signalling. This remains a spike hypothesis until it is proved
/// on both physical bootloader paths.
const CONFIG_BOOT_MARKER: u32 = 0x04;

/// Consume the one-boot configuration marker before enabling the SoftDevice.
///
/// Call this immediately after `embassy_nrf::init`: that function may reset
/// once while provisioning APPROTECT, and the marker must survive that reset.
/// The SoftDevice is still disabled at this point, so direct POWER access is
/// permitted. Only our bit is cleared; bootloader-owned bits are preserved.
#[must_use]
pub fn take_config_boot_marker() -> bool {
    // nRF52840 POWER base 0x4000_0000 + GPREGRET2 offset 0x520.
    // Embassy keeps its PAC private unless the unstable-pac feature is enabled;
    // this single pinned register is clearer than widening that dependency API.
    const GPREGRET2: *mut u32 = 0x4000_0520 as *mut u32;

    // SAFETY: GPREGRET2 is a 32-bit aligned nRF52840 MMIO register. This runs
    // after Embassy init but before SoftDevice enable, so the application owns
    // POWER access. No other task exists yet and the pointer is not retained.
    let retained = unsafe { core::ptr::read_volatile(GPREGRET2) };
    let requested = (retained & CONFIG_BOOT_MARKER) != 0;
    if requested {
        // SAFETY: same exclusive pre-SoftDevice MMIO access as the read above.
        // Read-modify-write clears only the application-owned marker bit.
        unsafe { core::ptr::write_volatile(GPREGRET2, retained & !CONFIG_BOOT_MARKER) };
        cortex_m::asm::dsb();
    }
    requested
}

/// Set the one-boot configuration marker and reset if the write is verified.
///
/// Returns `false` without resetting if the SoftDevice rejects the write or a
/// readback does not contain the marker. The caller can then suppress the
/// normal pairing action for this hold instead of silently opening a window.
#[must_use]
pub fn reboot_into_config() -> bool {
    use nrf_softdevice_s140 as sd_raw;

    // SAFETY: these are SoftDevice SVCs operating on GPREGRET2 (register id 1).
    // The first takes only integer values; the second writes one `u32` owned on
    // this stack and does not retain its pointer. The SoftDevice has been
    // enabled before the button task can call this function.
    let set_rc = unsafe { sd_raw::sd_power_gpregret_set(1, CONFIG_BOOT_MARKER) };
    let mut retained: u32 = 0;
    // SAFETY: same enabled-SoftDevice precondition as above; `retained` is a
    // valid, uniquely borrowed output word for the duration of the SVC.
    let get_rc = unsafe { sd_raw::sd_power_gpregret_get(1, &raw mut retained) };
    if set_rc != 0 || get_rc != 0 || (retained & CONFIG_BOOT_MARKER) == 0 {
        return false;
    }

    cortex_m::peripheral::SCB::sys_reset();
}

/// Bootloader OTA-entry magic, board-scoped to match the bootloader each
/// board actually carries (ADR-014):
/// - pulsarv1 (retail): Nordic Secure DFU `BOOTLOADER_DFU_START` (`0xB1`) —
///   the bootloader checks bit 0 of `GPREGRET`, `0xB1` is the documented
///   buttonless-entry value.
/// - XIAO dev boards: Adafruit `DFU_MAGIC_OTA_RESET` (`0xA8`).
#[cfg(feature = "board-pulsarv1")]
const DFU_MAGIC_OTA_RESET: u32 = 0xB1;
#[cfg(not(feature = "board-pulsarv1"))]
const DFU_MAGIC_OTA_RESET: u32 = 0xA8;

/// Whether USB VBUS is present — a charger or host is plugged in.
///
/// Read through the SoftDevice SVC rather than the raw `0x4000_0438` register
/// that `board::xiao::is_usb_connected` uses: POWER is a restricted peripheral
/// while the SoftDevice is enabled, and `sd_power_usbregstatus_get` is the
/// sanctioned accessor. (The xiao path predates this and is worth converting.)
///
/// This is the honest "power is going in" signal on pulsarv1, and deliberately
/// preferred over the IP5306's gauge bits for display purposes: `charging`
/// (`0x70` bit 3) goes false the instant the pack tops off, so a full battery on
/// a charger reads exactly like one on no charger, and `full`'s behaviour once
/// unplugged has never been verified on hardware. VBUS is a hardware line — on
/// this carrier the charge input *is* the XIAO's own USB-C (`VBUS → D2 → IP5306
/// VIN`), so its presence means the cell is being fed.
#[must_use]
pub fn usb_vbus_present() -> bool {
    use nrf_softdevice_s140 as sd_raw;

    let mut status: u32 = 0;
    // SAFETY: a SoftDevice SVC taking a pointer to a `u32` we own on the stack.
    // It writes at most that single word and does not retain the pointer. Its
    // only precondition is an enabled SoftDevice, which holds from
    // `init_softdevice` onward for the life of the program.
    let ret = unsafe { sd_raw::sd_power_usbregstatus_get(&raw mut status) };

    // Bit 0 = VBUSDETECT. On a failed call `status` is untouched, so report
    // "absent" rather than guessing — a bad read must not latch the charge
    // indicator on with no way to clear it.
    ret == 0 && (status & 1) != 0
}

/// Reboot into the board's BLE OTA DFU mode.
///
/// Writes the OTA magic into `GPREGRET` and resets. `GPREGRET` is owned by the
/// SoftDevice while it is enabled, so the write must go through
/// `sd_power_gpregret_*` — a direct register write would be rejected. The
/// precondition is only that the SoftDevice is *enabled*, which holds from
/// `init_softdevice` onward for the life of the program; an active *connection*
/// is not required, and callers no longer imply one — the tap-tap-hold DFU chord
/// is reachable from Phase 1 with nothing connected at all.
///
/// pulsarv1 comes up advertising "PulsarDFU" (secure DFU, `0xFE59`); XIAO dev
/// boards come up as Adafruit's "AdaDFU" (legacy DFU). The DK is flashed bare
/// over J-Link (no bootloader), so there this is just an app reboot —
/// harmless, and it keeps the gesture testable end-to-end up to the reset.
pub fn reboot_into_ota_dfu() -> ! {
    use nrf_softdevice_s140 as sd_raw;

    #[expect(
        clippy::multiple_unsafe_ops_per_block,
        reason = "clear-then-set is one indivisible register update; splitting it \
                  would imply the intermediate state is meaningful, and it is not"
    )]
    // SAFETY: both are SoftDevice SVC calls taking a register index and a mask
    // by value — neither dereferences a pointer nor aliases memory. Their only
    // precondition is that the SoftDevice is enabled, which every caller
    // satisfies: `init_softdevice` runs during setup and the SoftDevice is never
    // disabled afterwards, so enablement holds regardless of connection state
    // (see the doc comment above). The clear must precede the set because
    // `gpregret_set` ORs its argument into the register.
    unsafe {
        // A stale configuration request must never be composed with a DFU
        // request. Clear only the application-owned bit in GPREGRET2.
        let _ = sd_raw::sd_power_gpregret_clr(1, CONFIG_BOOT_MARKER);
        let _ = sd_raw::sd_power_gpregret_clr(0, 0xFF);
        let _ = sd_raw::sd_power_gpregret_set(0, DFU_MAGIC_OTA_RESET);
    }

    cortex_m::peripheral::SCB::sys_reset();
}

/// Installed application version, read from the Nordic Secure DFU bootloader
/// settings page. `None` when no plausible settings page is present (UF2
/// boards, bare-J-Link DK, blank flash).
///
/// The settings page is the bootloader's own record of what it installed —
/// the same field its downgrade protection checks — so this is ground truth
/// for "which *package* is on this unit", independent of the app binary
/// itself. That distinction matters: the test ladder re-signs old binaries
/// under new version numbers (see `dist/pulsar_ota_v2*binary.zip`), and the
/// boot-splash tag built from this is what tells those flashes apart.
#[must_use]
pub fn installed_app_version() -> Option<u32> {
    /// Bootloader settings page on the nRF52840 (see `memory.x`:
    /// "0xFF000 bootloader settings").
    const SETTINGS_ADDR: u32 = 0x000F_F000;
    /// `nrf_dfu_settings_t` begins `crc, settings_version, app_version, ...`.
    const SETTINGS_VERSION_OFFSET: u32 = 4;
    const APP_VERSION_OFFSET: u32 = 8;

    #[expect(
        clippy::multiple_unsafe_ops_per_block,
        reason = "two reads of the same settings page, sound for the same reason"
    )]
    // SAFETY: fixed, word-aligned addresses inside the bootloader settings
    // flash page, always mapped and readable on this part. Reading flash has
    // no side effects and races nothing: the page is only ever rewritten by
    // the bootloader, which never runs concurrently with the application.
    let (settings_version, app_version) = unsafe {
        (
            core::ptr::read_volatile((SETTINGS_ADDR + SETTINGS_VERSION_OFFSET) as *const u32),
            core::ptr::read_volatile((SETTINGS_ADDR + APP_VERSION_OFFSET) as *const u32),
        )
    };

    // Plausibility gates rather than a CRC walk: layouts 1 and 2 are the only
    // ones this bootloader family writes, and an erased page reads 0xFFFF_FFFF.
    // UF2 boards and the bare DK fail these and report None.
    if (1..=2).contains(&settings_version) && app_version != 0 && app_version != 0xFFFF_FFFF {
        Some(app_version)
    } else {
        None
    }
}

/// Set by the BLE task when one of its disconnected-state timeouts should end
/// in System Off (reconnect timeout, sync timeout with no bond).
///
/// The BLE task can't reach the board's `Power` handle, so calling
/// `board::enter_sleep()` from there skipped `Power::prepare_for_sleep()` — and
/// on pulsarv1 that leaves the IP5306 5 V boost **on** through the whole sleep,
/// so the attached controller drains the LiPo while the adapter is "off". That
/// is the common "walk away from it" path. The main task owns `Power`, so it
/// picks this flag up from its disconnected wait loop and routes through the
/// single `sleep_now()` choke point instead. See [`request_sleep`].
pub static SLEEP_REQUEST: core::sync::atomic::AtomicBool =
    core::sync::atomic::AtomicBool::new(false);

/// Ask the main task to power the board down, and never come back.
///
/// Sets [`SLEEP_REQUEST`] and then parks forever: main enters System Off within
/// one tick of its disconnected wait loop (`BLE_WAIT_CHECK_MS`), and the caller
/// must not resume its state machine in that window — returning here would let
/// the BLE task start advertising again on a board that is shutting down.
///
/// Callers must already have checked `board::SUPPORTS_SLEEP`; on boards that
/// can't sleep, nothing would ever consume the flag and this would hang.
pub async fn request_sleep() -> ! {
    SLEEP_REQUEST.store(true, core::sync::atomic::Ordering::Relaxed);
    match core::future::pending::<core::convert::Infallible>().await {}
}

/// Signaled by the button task on any short sync-button press.
///
/// The BLE task
/// uses this as the explicit "wake from silent reconnect-wait" trigger,
/// matching how Xbox / PlayStation controllers use their dedicated wake
/// buttons. Without this signal, the BLE task stays silent after the initial
/// reconnect window so a sleeping host isn't woken by ongoing advertising.
pub static WAKE_REQUEST: Signal<CriticalSectionRawMutex, ()> = Signal::new();

/// Battery level percentage (0-100) for BLE reporting.
///
/// Signals 0xFF when charging (tells BLE task to report "charging" state).
/// Board-agnostic: boards without a gauge simply never signal it (the BLE
/// battery reader that waits on it is gated separately in `ble::task`).
pub static BATTERY_LEVEL: Signal<CriticalSectionRawMutex, u8> = Signal::new();

/// Debug-only: the latest raw IP5306 gauge sample, packed for smuggling out in
/// the HID report's unused right-stick bytes (`gauge-debug` feature).
///
/// Layout, low byte first: `[raw 0x78, decoded %, flags, MAGIC]`. Flags: bit 0
/// = charging, bit 1 = charge-complete, bits 3:2 = a sample sequence counter,
/// and three *invalid* bits so that a read which failed is never mistaken for
/// a `false` — bit 4 = charging unread, bit 5 = charge-complete unread, bit 6 =
/// gauge unread. A gauge byte that read but did not decode publishes its raw
/// value with `%` = `0xFF`. The sequence counter steps once per *measurement*,
/// so a capture can tell a repeated identical measurement from the same one
/// carried in many HID reports. The magic byte lets a host capture prove it is
/// looking at a `gauge-debug` build rather than a genuine centered right stick.
///
/// **`scripts/hid_capture.py::analyze_gauge` decodes this layout and must
/// change with it** — a decoder that does not know the invalid bits prints an
/// all-reads-failed sample as "255 % discharging".
///
/// This exists because pulsarv1 **cannot be observed over RTT** — the XIAO
/// module has no onboard debugger and there is no SWD probe for it — and the
/// gauge only misbehaves untethered on battery, so a wired channel would change
/// the very condition under test. The HID report is the one link that survives.
#[cfg(feature = "gauge-debug")]
pub static GAUGE_SAMPLE: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);

/// Sentinel in the high byte of [`GAUGE_SAMPLE`], so a capture can distinguish
/// a real gauge sample from an untouched (centered) right stick.
#[cfg(feature = "gauge-debug")]
pub const GAUGE_MAGIC: u8 = 0xA5;

/// Publish a gauge sample for the `gauge-debug` HID channel. No-op cost in
/// normal builds — the whole thing compiles out.
#[cfg(feature = "gauge-debug")]
pub fn publish_gauge_sample(
    gauge: Option<(u8, Option<u8>)>,
    charging: Option<bool>,
    full: Option<bool>,
) {
    static SEQUENCE: core::sync::atomic::AtomicU8 = core::sync::atomic::AtomicU8::new(0);
    let sequence = SEQUENCE.fetch_add(1, core::sync::atomic::Ordering::Relaxed) & 0b11;
    let (raw, percent) = gauge.map_or((0, 0xFF), |(raw, pct)| (raw, pct.unwrap_or(0xFF)));
    let flags = u8::from(charging == Some(true))
        | (u8::from(full == Some(true)) << 1)
        | (sequence << 2)
        | (u8::from(charging.is_none()) << 4)
        | (u8::from(full.is_none()) << 5)
        | (u8::from(gauge.is_none()) << 6);
    let packed = u32::from(raw)
        | (u32::from(percent) << 8)
        | (u32::from(flags) << 16)
        | (u32::from(GAUGE_MAGIC) << 24);
    GAUGE_SAMPLE.store(packed, core::sync::atomic::Ordering::Relaxed);
}

/// Running count of failed `get_condition` polls (wrapping u16).
///
/// For the `maple-fail-debug` HID channel. Same rationale as [`GAUGE_SAMPLE`]:
/// pulsarv1 has no RTT path, so the HID report is the only telemetry link.
///
/// Also read by `poll-period-debug`'s tag 10. The two channels are mutually
/// exclusive (they share report bytes 4-7), so the counter has to exist for
/// either of them, not only the one it was named after — gated on
/// `maple-fail-debug` alone, tag 10 would have published a counter nothing
/// increments (found building v297, never fixed on `main`).
#[cfg(any(feature = "maple-fail-debug", feature = "poll-period-debug"))]
pub static MAPLE_FAIL_TOTAL: core::sync::atomic::AtomicU16 = core::sync::atomic::AtomicU16::new(0);

/// Longest consecutive `get_condition` failure streak seen since boot
/// (saturated to u8). One failed poll = 5 ms of unsampled input; 3+ in a row
/// is a whole BLE connection interval gone dark.
#[cfg(any(feature = "maple-fail-debug", feature = "poll-period-debug"))]
pub static MAPLE_FAIL_MAX_CONSEC: core::sync::atomic::AtomicU8 =
    core::sync::atomic::AtomicU8::new(0);

/// Sentinel byte marking a `maple-fail-debug` payload in report byte 7.
#[cfg(feature = "maple-fail-debug")]
pub const MAPLE_FAIL_MAGIC: u8 = 0x5A;

#[cfg(all(feature = "gauge-debug", feature = "maple-fail-debug"))]
compile_error!(
    "gauge-debug and maple-fail-debug both overwrite HID report bytes 4-7; enable only one"
);

#[cfg(all(feature = "connparam-debug", feature = "maple-fail-debug"))]
compile_error!(
    "connparam-debug and maple-fail-debug both overwrite HID report bytes 4-7; enable only one"
);

#[cfg(all(feature = "gauge-debug", feature = "connparam-debug"))]
compile_error!(
    "gauge-debug and connparam-debug both overwrite HID report bytes 4-7; enable only one"
);

#[cfg(all(feature = "poll-period-debug", feature = "gauge-debug"))]
compile_error!(
    "poll-period-debug and gauge-debug both overwrite HID report bytes 4-7; enable only one"
);

#[cfg(all(feature = "poll-period-debug", feature = "connparam-debug"))]
compile_error!(
    "poll-period-debug and connparam-debug both overwrite HID report bytes 4-7; enable only one"
);

#[cfg(all(feature = "poll-period-debug", feature = "maple-fail-debug"))]
compile_error!(
    "poll-period-debug and maple-fail-debug both overwrite HID report bytes 4-7; enable only one"
);

#[cfg(all(feature = "stick-zero-debug", feature = "gauge-debug"))]
compile_error!(
    "stick-zero-debug and gauge-debug both overwrite HID report bytes 4-7; enable only one"
);

#[cfg(all(feature = "stick-zero-debug", feature = "connparam-debug"))]
compile_error!(
    "stick-zero-debug and connparam-debug both overwrite HID report bytes 4-7; enable only one"
);

#[cfg(all(feature = "stick-zero-debug", feature = "maple-fail-debug"))]
compile_error!(
    "stick-zero-debug and maple-fail-debug both overwrite HID report bytes 4-7; enable only one"
);

#[cfg(all(feature = "stick-zero-debug", feature = "poll-period-debug"))]
compile_error!(
    "stick-zero-debug and poll-period-debug both overwrite HID report bytes 4-7; enable only one"
);

/// The last candidate the stick re-zero estimator ended, packed
/// for the `stick-zero-debug` HID channel — layout at [`publish_stick_zero`].
///
/// Always compiled, unlike the other channels' statics, and on purpose: this
/// store is what keeps the estimator live in a build that has no channel to
/// read it. The production ELF and a `poll-period-debug` ELF then carry the
/// same poll-loop code as the `stick-zero-debug` build, so a poll-period
/// check on one measures what the other runs. One relaxed `u32` store per ended candidate, nothing per
/// sample; without the feature nothing reads it.
pub static STICK_ZERO_REPORT: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);

/// High nibble of byte 7 marking a `stick-zero-debug` payload that reports an
/// *ended* candidate. The low nibble is flags, so a capture matches on
/// `b7 & 0xF0`.
pub const STICK_ZERO_MAGIC: u8 = 0xD0;

/// High nibble of byte 7 for a heartbeat: the *running* candidate.
///
/// Published every [`maple_protocol::stick_zero::Heartbeat::PERIOD`] of its
/// life with the same layout as an ended one. Without it a long rest is
/// invisible until it ends, and a capture cut mid-rest loses it.
/// The ended payload that precedes a beat stays on
/// the wire for at least one period, since the next candidate has to live
/// that long first.
pub const STICK_ZERO_RUNNING_MAGIC: u8 = 0xE0;

/// Ticks in a quarter second, the channel's duration unit: 63.75 s saturates,
/// enough to rank menu rests against `t_long`.
const STICK_ZERO_QUARTER_SECOND: u64 = maple_protocol::stick_zero::TICKS_PER_SECOND / 4;

/// Publish an ended candidate for the `stick-zero-debug` HID channel.
///
/// Layout, low byte first: `[duration, x, y, flags]`. Duration in quarter
/// seconds, saturating; `x`/`y` the implied offset as `i8` in the firmware's
/// field order — `stick_x` then `stick_y`, and `stick_y` is the *horizontal*
/// axis on the wire (`to_gamepad_report` maps it to HID X), so a decoder
/// labels byte 6 as X; flags are
/// [`STICK_ZERO_MAGIC`] with bit 0 = production would have been armed when
/// it ended (the debug build arms itself on a timer, so the estimator's own
/// state does not say), bit 1 = the estimator adopted it, bit 2 = rejected as
/// saturated, bit 3 toggling per publish so two identical candidates in a row
/// read as two. "Production would have adopted" is bits 0 and 1 together — an
/// approximation, since the debug build's estimator has its own length bar.
///
/// A candidate shorter than a quarter second is not published: it would read
/// as 0 and carry nothing a sweep does not already show.
pub fn publish_stick_zero(ended: &maple_protocol::stick_zero::Ended, production_armed: bool) {
    publish_stick_zero_with(STICK_ZERO_MAGIC, ended, production_armed);
}

/// Publish a heartbeat for the running candidate.
///
/// [`publish_stick_zero`]'s layout under [`STICK_ZERO_RUNNING_MAGIC`], with
/// the duration so far and the verdict as it stands (adopted once it passed
/// `t_long` armed, say). The caller paces it with `stick_zero::Heartbeat`.
pub fn publish_stick_zero_running(
    running: &maple_protocol::stick_zero::Ended,
    production_armed: bool,
) {
    publish_stick_zero_with(STICK_ZERO_RUNNING_MAGIC, running, production_armed);
}

fn publish_stick_zero_with(
    mark: u8,
    ended: &maple_protocol::stick_zero::Ended,
    production_armed: bool,
) {
    use core::sync::atomic::{AtomicU8, Ordering};
    use maple_protocol::stick_zero::Verdict;
    static TOGGLE: AtomicU8 = AtomicU8::new(0);
    let quarters = u8::try_from(ended.duration / STICK_ZERO_QUARTER_SECOND).unwrap_or(u8::MAX);
    if quarters == 0 {
        return;
    }
    let toggle = TOGGLE.fetch_xor(1, Ordering::Relaxed) & 1;
    let flags = mark
        | u8::from(production_armed)
        | (u8::from(ended.verdict == Verdict::Adopted) << 1)
        | (u8::from(ended.verdict == Verdict::Saturated) << 2)
        | (toggle << 3);
    let packed = u32::from(quarters)
        | (u32::from(ended.offset.x.to_ne_bytes()[0]) << 8)
        | (u32::from(ended.offset.y.to_ne_bytes()[0]) << 16)
        | (u32::from(flags) << 24);
    STICK_ZERO_REPORT.store(packed, Ordering::Relaxed);
}

/// The `stick-zero-debug` build's arming bookkeeping.
///
/// Production arms the estimator only at rail-up and at a re-detect, for one
/// window. A debug run on a healthy pad would then examine ten minutes and
/// nothing after them, so this re-arms the estimator on a
/// timer and keeps, beside it, what production's arming state *would* be, for
/// the channel to report.
#[cfg(feature = "stick-zero-debug")]
pub struct StickZeroShadow {
    production_armed_until: u64,
    rearm_at: u64,
}

#[cfg(feature = "stick-zero-debug")]
impl StickZeroShadow {
    /// Re-arm cadence: every 5 min.
    const REARM_TICKS: u64 = 5 * 60 * maple_protocol::stick_zero::TICKS_PER_SECOND;

    /// Start at a rail-up: production is armed from here for the window.
    #[must_use]
    pub const fn start(now: u64, window: u64) -> Self {
        Self {
            production_armed_until: now.saturating_add(window),
            rearm_at: now.saturating_add(Self::REARM_TICKS),
        }
    }

    /// A re-detect arms production too.
    pub const fn redetected(&mut self, now: u64, window: u64) {
        self.production_armed_until = now.saturating_add(window);
    }

    /// Re-arm the estimator when the timer is due. Called every fresh sample.
    pub const fn tick(&mut self, now: u64, estimator: &mut maple_protocol::stick_zero::StickZero) {
        if now >= self.rearm_at {
            estimator.arm(now);
            self.rearm_at = now.saturating_add(Self::REARM_TICKS);
        }
    }

    #[must_use]
    pub const fn production_armed(&self, now: u64) -> bool {
        now < self.production_armed_until
    }
}

/// Debug-only: raw return code of the last `sd_ble_gap_conn_param_update` call
/// (`connparam-debug` feature). `u32::MAX` until an attempt is made.
///
/// Exists because three rounds of connection-parameter tuning (2026-07-27) all
/// produced the same 15 ms interval, and **we cannot tell why**: "host declined"
/// and "the request was never issued" look identical from the host side. The
/// SoftDevice returns `NRF_ERROR_BUSY` (17) if another procedure is in flight,
/// and the request fires 500 ms after `request_security()` while bonding
/// plausibly still is. `log!` is invisible on pulsarv1 (no SWD probe), so the
/// return code has never once been read.
#[cfg(feature = "connparam-debug")]
pub static CONNPARAM_RC: core::sync::atomic::AtomicU32 =
    core::sync::atomic::AtomicU32::new(u32::MAX);

/// Sentinel in the high byte of the `connparam-debug` report bytes, so a capture
/// can prove it is looking at this build and not a centered right stick.
#[cfg(feature = "connparam-debug")]
pub const CONNPARAM_MAGIC: u8 = 0xC5;

/// Record the outcome of a connection-parameter update request.
#[cfg(feature = "connparam-debug")]
pub fn publish_connparam_rc(rc: u32) {
    CONNPARAM_RC.store(rc, core::sync::atomic::Ordering::Relaxed);
}

#[cfg(all(
    feature = "link-debug",
    any(
        feature = "gauge-debug",
        feature = "connparam-debug",
        feature = "maple-fail-debug",
        feature = "poll-period-debug",
        feature = "stick-zero-debug"
    )
))]
compile_error!(
    "link-debug and the other debug channels all overwrite HID report bytes 4-7; enable only one"
);

/// `link-debug`: HCI reason the last connection ended with, 0 when none is
/// recorded. Loaded from the retained register at boot, so it describes the
/// last connection even when the unit slept in between.
#[cfg(feature = "link-debug")]
pub static LINK_LAST_REASON: core::sync::atomic::AtomicU8 = core::sync::atomic::AtomicU8::new(0);

/// `link-debug`: signal strength the unit hears the host at, as a magnitude in
/// −dBm; `link_readout::RSSI_NONE` until the first measurement of a connection.
#[cfg(feature = "link-debug")]
pub static LINK_RSSI: core::sync::atomic::AtomicU8 =
    core::sync::atomic::AtomicU8::new(maple_protocol::link_readout::RSSI_NONE);

/// `link-debug`: pick up the disconnect reason retained across sleep.
///
/// Call it where [`take_config_boot_marker`] is called and for the same
/// reason: the SoftDevice is not enabled yet, so POWER can be read directly.
/// Nothing is cleared; the reason stands until the next connection ends.
#[cfg(feature = "link-debug")]
pub fn load_retained_link_reason() {
    // nRF52840 POWER base 0x4000_0000 + GPREGRET2 offset 0x520.
    const GPREGRET2: *const u32 = 0x4000_0520 as *const u32;

    // SAFETY: GPREGRET2 is a 32-bit aligned nRF52840 MMIO register at a fixed
    // address. This runs before the SoftDevice is enabled, so the application
    // may read POWER directly; it is a read, and the pointer is not retained.
    let retained = unsafe { core::ptr::read_volatile(GPREGRET2) };
    LINK_LAST_REASON.store(
        maple_protocol::link_readout::retained_reason(retained),
        core::sync::atomic::Ordering::Relaxed,
    );
}

/// `link-debug`: record why a connection ended, for the readout and across
/// sleep. Needs the SoftDevice enabled (it owns POWER once it is).
#[cfg(feature = "link-debug")]
pub fn record_link_reason(reason: u8) {
    use maple_protocol::link_readout;
    use nrf_softdevice_s140 as sd_raw;

    LINK_LAST_REASON.store(reason, core::sync::atomic::Ordering::Relaxed);
    // Only the five reason bits are touched: bit 2 is the configuration-boot
    // marker and the bootloader reads the rest. A failed write costs the
    // reason its survival across sleep and nothing else, so it is not retried.
    // SAFETY: SoftDevice SVC on GPREGRET2 (register id 1) taking integers
    // only; the SoftDevice is enabled, because a connection has just ended.
    let _ = unsafe { sd_raw::sd_power_gpregret_clr(1, link_readout::RETAINED_MASK) };
    // SAFETY: as above — an integer-only SVC with the SoftDevice enabled.
    let _ = unsafe { sd_raw::sd_power_gpregret_set(1, link_readout::retained_bits(reason)) };
}

/// The latest rumble request from the BLE host's HID rumble Output report.
///
/// Decoded by `maple_protocol::motor_drive::decode_report`: a host level 0-100,
/// or in a `rumble-tune` build a bench tuning request. One signal for both, so
/// a stop sent after a tuning request is never overtaken by it. The board's
/// `Rumble` drives CN3 from it (dk/xiao ignore it) and the poll loop drives a
/// vibration pack from its `pack_level`.
pub static RUMBLE_LEVEL: Signal<CriticalSectionRawMutex, maple_protocol::motor_drive::Request> =
    Signal::new();
