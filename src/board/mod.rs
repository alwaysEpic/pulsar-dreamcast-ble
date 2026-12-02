// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright 2025-2026 alwaysEpic

//! Board-specific pin mappings and peripherals.
//!
//! # The board contract
//!
//! `main.rs` is board-agnostic: it contains **no `#[cfg(feature = "board-*")]`
//! blocks**. Every board module (`dk`, `xiao`, `pulsarv1`, …) exports the *same*
//! surface, and capabilities a board lacks are implemented as no-ops / `None` /
//! `SUPPORTS_SLEEP = false`. Selecting a board is done purely by the `board-*`
//! feature, which aliases one module to `board::*`.
//!
//! A conforming board module MUST export:
//!
//! ## Maple bus
//! - `pub const PIN_A_BIT: u32` / `pub const PIN_B_BIT: u32`
//!   — SDCKA/SDCKB bit positions in the P0 GPIO register (both pins MUST be P0).
//!
//! ## Capabilities
//! - `pub const SUPPORTS_SLEEP: bool` — whether `enter_sleep()` actually powers
//!   down (true) or is a WFI-halt fallback (false, dev boards).
//! - `pub const HAS_USB_PASSTHROUGH: bool` — whether external 5 V reaches the
//!   controller rail directly (a Schottky USB passthrough), so `main.rs` can
//!   leave `rail_off()` while plugged in. False where the rail is always
//!   locally generated; `main.rs` then never consults `is_externally_powered()`
//!   for rail decisions. Independent of `rail_on`/`rail_off` being real: they
//!   are BLE-gated on every board that has a switchable rail (ADR-005) and
//!   no-ops only where there is nothing to switch (dk).
//!
//! ## Lifecycle
//! - `pub fn configure_embassy(config: &mut embassy_nrf::config::Config)` —
//!   board-specific Embassy init tweaks (e.g. `dcdc.reg1`), applied before
//!   `embassy_nrf::init`. No-op where not applicable.
//! - `pub unsafe fn early_init()` — pre-Embassy silicon housekeeping (pin
//!   disconnect, QSPI deep-power-down). No-op where not applicable.
//! - `pub fn init(p: embassy_nrf::Peripherals) -> BoardPins` — consume the HAL
//!   peripherals, grab whatever pins/peripherals the board needs, return the
//!   handles `main.rs` uses. `main.rs` never names an individual pin.
//! - `pub unsafe fn enter_sleep() -> !` — deep sleep / power-off (or WFI halt).
//!
//! ## Handles returned in [`BoardPins`]
//! - `sdcka`, `sdckb`: `Flex<'static>` Maple lines.
//! - `sync_button`: `Input<'static>`, `sync_led`: `Output<'static>`.
//! - `status`: `StatusIndicator` — logical LED/lighting state.
//! - `power`: `Power` — 5 V rail, external-power detect, and battery gauge.
//! - `rumble`: `Rumble` — `request(Request)` acts on a decoded rumble report and
//!   `set(level: u8)` drives a host level 0-100, `set(0)` being an immediate stop
//!   (both no-ops where there is no motor).
//! - `spim_capture`: `Option<maple::spim_capture::Parts>` — the SPIM pair, trigger
//!   channel and two clock pins for the hardware reply capture. **The carrier
//!   (`pulsarv1`) and the XIAO supply it; the DK does not** (: those two
//!   boards read every Maple reply on the SPIM/EasyDMA capture, the DK keeps the
//!   CPU sampling loop). `None` therefore means "this board has no pins to spare
//!   for the clocks and samples with the CPU". Present only with the
//!   `spim-capture` feature, which `board-xiao` and `board-pulsarv1` imply; the
//!   field is never populated for no consumer, because taking the parts with
//!   nothing reading them cost the main task 14 bytes and the poll loop its
//!   timing (v278).
//!
//! ## `StatusIndicator` (logical, not physical — RGB / discrete / WS2812)
//! - `async fn startup(&mut self)` · `fn searching(&mut self)`
//! - `fn connected(&mut self)` · `fn off(&mut self)`
//! - `fn saving(&mut self)` — acked saves draining onto the VMU;
//!   entered from `connected`, and `connected` is what ends it.
//! - `fn tx_activity_on(&mut self)` · `fn tx_activity_off(&mut self)`
//!
//! ## `Power` (rail + gauge; no-op / `None` where a board has neither)
//! - `fn rail_on(&mut self)` · `fn rail_off(&mut self)` — synchronous, and
//!   called at phase transitions only (BLE connect/disconnect, the Phase 1 VMU
//!   splashes), so a board may spend tens of µs of blocking I/O here (pulsarv1's
//!   I²C RMW). Boot state is rail **off** on every board (ADR-005).
//! - `fn prepare_for_sleep(&mut self)` — power the 5 V rail down before
//!   `enter_sleep()` so it can't drain the battery in System Off. `main.rs`
//!   calls it from its `sleep_now` helper ahead of every `enter_sleep()`.
//!   No-op where a board has no rail, or (XIAO) handles rail-off inside
//!   `enter_sleep` itself.
//! - `fn is_externally_powered(&self) -> bool` · `fn is_charging(&self) -> bool`
//! - `async fn refresh_config(&mut self) -> ConfigRefresh` — re-assert whatever
//!   rail-up configuration the board's power IC holds, and say what happened.
//!   **Rail-up phases only** (Phase 2/3): it asserts the rail-on state, so a
//!   call while disconnected would undo `rail_off`. `Unchanged` and no-op
//!   where there is nothing to drift (xiao, dk).
//! - `async fn battery(&mut self) -> Reading` — `NoGauge` where there is none;
//!   otherwise an `Observation` whose fields are each `None` when that read
//!   failed. A board never defaults a field it could not establish.
//!
//! Everything is compile-time monomorphized through the one selected module, so
//! the uniform API is **zero-cost** — no trait objects, no dynamic dispatch.

#[cfg(feature = "board-dk")]
mod dk;
#[cfg(feature = "board-pulsarv1")]
mod ip5306;
#[cfg(feature = "board-pulsarv1")]
mod pulsarv1;
#[cfg(feature = "board-pulsarv1")]
mod ws2812;
#[cfg(feature = "board-xiao")]
mod xiao;

// Shared silicon + onboard-RGB status for boards built on the XIAO nRF52840
// module (xiao, pulsarv1). Private — used by those modules via `super::`.
#[cfg(any(feature = "board-xiao", feature = "board-pulsarv1"))]
mod xiao_common;

#[cfg(feature = "board-dk")]
pub use dk::*;
#[cfg(feature = "board-pulsarv1")]
pub use pulsarv1::*;
#[cfg(feature = "board-xiao")]
pub use xiao::*;

// What a board's [`Power`] subsystem reports. Defined in `battery-policy` so
// the policy that consumes them is host-testable; re-exported here because
// they are part of the board contract.
pub use battery_policy::{Observation, Reading};

/// What one `refresh_config` call found and did.
///
/// A `bool` used to carry this, and `false` meant both "already correct" and
/// "could not tell" — while `true` was returned even when the repair write
/// failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConfigRefresh {
    /// The rail-up configuration was intact, or the board has none to drift.
    Unchanged,
    /// It had drifted and the repair write landed.
    Repaired,
    /// It could not be read, so nothing is known about it.
    ReadFailed,
    /// It had drifted and the repair write failed. Still broken.
    RepairFailed,
}
