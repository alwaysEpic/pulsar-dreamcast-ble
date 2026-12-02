# Changelog

All notable changes to this project are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and this
project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [0.7.0] - 2026-12-02

### Added

- Rumble on Pulsar v1: the host's rumble drives a 3 V coin vibration motor connected to the
  carrier's rumble connector (CN3). See [Rumble](docs/users_guide.md#rumble).
- Stick center correction: if the controller powers on while the stick is held, the adapter
  corrects the center after the stick and buttons are released for about 15 seconds.
- Lost-link search: after an unexpected disconnect, the adapter searches for the host for
  3 minutes and reconnects automatically instead of sleeping after 60 seconds.
- Bench features `rumble-tune`, `link-debug` and `stick-zero-debug`, and the tools
  `rumble_send.py`, `stick_zero_analyze.py`, `hidraw_capture.py` and `lesnoop.py`.
- Enclosure: a short (0.30 mm) sync plunger variant.

### Changed

- The adapter requests the 1M PHY and its preferred connection parameters, with retries.
- After the host disconnects deliberately, the adapter no longer advertises until the sync
  button is pressed, so it does not wake a sleeping host.
- The build depends on a fork of `nrf-softdevice` that adds the PHY bindings.
- Enclosure: the sync plunger's outer shaft is 0.5 mm longer.

### Fixed

- A second sync hold during an open pairing window no longer drops the next connection.
- The firmware update gesture now works while the adapter waits for a disconnected
  controller to return.

## [0.6.0] - 2026-09-29

### Added

- VMU saves and the host integration service: a program on the host can draw on the VMU
  LCD and read and write the docked VMU's blocks. See
  [host integration](docs/host_integration.md).
- Support for the 8BitDo USB Wireless Adapter 2.

### Changed

- **Every host must pair again once after this update.**
- Pairing mode keeps the existing bond until a new host pairs.
- Transmit power is +8 dBm, and the controller stays powered for 10 seconds after a
  connection drops.

Earlier releases are listed on the
[releases page](https://github.com/alwaysEpic/pulsar-dreamcast-ble/releases).

[0.7.0]: https://github.com/alwaysEpic/pulsar-dreamcast-ble/compare/v0.6.0...v0.7.0
[0.6.0]: https://github.com/alwaysEpic/pulsar-dreamcast-ble/compare/v0.5.0...v0.6.0
