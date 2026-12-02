# Dreamcast Wireless Controller Adapter - User Guide

## What You Need

- Controller wired with Pulsar device
- A Bluetooth Low Energy capable device (phone, tablet, PC, or Dreamcast with BLE receiver like iBlueControlMod)

## Which board do you have?

The same firmware runs on three boards. They behave identically as a gamepad — everything in
Button Mapping, Profiles, and the VMU Display applies to all of them — but they differ in
what they can *show* you and how you update them. Where a section below is board-specific,
it says so.

| | **Pulsar v1** | **XIAO** (DIY) | **DK** (bench) |
|---|---|---|---|
| What it is | The designed carrier board, with a XIAO nRF52840 module mounted on it | A XIAO nRF52840 wired up by hand on perfboard or a breadboard | Nordic nRF52840-DK dev kit |
| Status light | 5-LED bar: LED 0 status, LEDs 1–4 battery | The XIAO's onboard RGB (one LED) | Discrete kit LEDs |
| Battery gauge | IP5306 fuel gauge, four levels | Voltage estimate from the battery ADC | None — no battery |
| Rumble | Via the rumble connector (CN3) | None | None |
| Charging | Onboard, USB-C | Onboard, via the XIAO's USB-C | Not applicable |
| Firmware update | Wireless (OTA) | USB drag-and-drop (UF2) | Debug probe |
| Sleep | Deep sleep (System Off) | Deep sleep (System Off) | Halts instead of sleeping |

Pulsar v1 and the DIY build share the same XIAO module, so they run the same silicon — the
carrier adds power management, the LED bar, and the motor output around it.

## First-Time Pairing

1. **Power on** the adapter. The status light blinks briefly, then shows *searching* while it
   looks for the controller — red on Pulsar v1 and XIAO, LED4 on the DK.
2. Once the controller is detected, the status light turns green (LED3 on the DK).

> **Pulsar v1 waits for your host before it powers the controller.** The adapter only
> switches on the controller's 5 V supply once a Bluetooth host is connected, so that a
> plugged-in adapter sitting idle charges its battery instead of running the controller.
> Until you pair, the controller is unpowered and a docked VMU is blank — that is normal.
> The moment your host connects, the VMU chirps as it powers up and the status light goes
> green. So on this board, expect to pair *first* and see the controller come alive
> *after*, which is the reverse of steps 1 and 2 above.
3. The adapter automatically enters **pairing mode** on first boot (since no device is bonded yet). It is discoverable for 60 seconds.
4. On your host device, open Bluetooth settings and look for **"Xbox Wireless Controller"**.
5. Select it to pair. The status light turns solid to indicate a connection.

The adapter remembers your device and reconnects automatically.

## Reconnecting

After the first pairing, the adapter reconnects automatically:

1. Power on the adapter.
2. Turn on Bluetooth on your host device.
3. The adapter finds and connects to your previously paired device within a few seconds.

You do not need to pair again each time.

A short drop — walking to the edge of range, a host that briefly turns its Bluetooth off — does not
power-cycle the controller. The adapter keeps the controller and VMU powered for
10 seconds after the link drops, so a quick reconnect picks up where it left off.

If the connection is lost unexpectedly (for example, the controller moves out of range),
the adapter searches for the host for **3 minutes** and reconnects automatically. After the
first 10 seconds the adapter powers down the controller, so the controller restarts when
the connection returns.

### If the stick pulls to one side

A Dreamcast controller calibrates its stick's center when it powers on. If you are touching
the stick at that moment (for example, when the adapter reconnects during a game), the
stick pulls to one side.

To fix it, release the stick and all buttons for about **15 seconds**. The adapter corrects
the center automatically.

Limitations:

- The correction applies only in the first 10 minutes after the controller powers on.
- Stick travel on one side stays slightly reduced until the controller next powers on with
  the stick untouched.

## Button Mapping

| Dreamcast | Xbox Equivalent |
|-----------|----------------|
| A | A |
| B | B |
| X | X |
| Y | Y |
| Start | Menu |
| D-pad Up | D-pad Up |
| D-pad Down | D-pad Down |
| D-pad Left | D-pad Left |
| D-pad Right | D-pad Right |
| Left Trigger | Left Trigger |
| Right Trigger | Right Trigger |
| Analog Stick | Left Stick |

The Dreamcast controller has one analog stick, which maps to the left stick. The right stick is not available.

### Guide / Xbox Button (chord)

The Dreamcast controller has no Guide button, so it's a chord: **pull Left Trigger + Right Trigger and hold Start together (about a third of a second).** This sends the **Guide (Xbox) button** — for example, it opens the **Steam overlay** / Big Picture, or the Xbox Game Bar.

- It's deliberately a *hold* so it won't fire by accident during play, and it's kept off the face buttons so it never collides with the Dreamcast/GDEMU `A+B+X+Y+Start` reset combo. While held, the triggers and Start are suppressed so the host sees only Guide.
- The chord works on **both profiles.** On **Xbox** it's the real native Guide button (the Steam overlay opens automatically). On **Dreamcast** it comes through as a plain **Button 11** — bind that to "Guide" in Steam Input (or your host's controller settings) if you want the overlay shortcut there.

## Sync Button

| Action | Result |
|---|---|
| Short press | Wake / request reconnect |
| Hold about 3s | Pairing mode (60s) — keeps the current bond until a new host pairs. Refused while a [VMU save](#host-programs-the-screen-and-your-saves) is being written |
| Hold 3.5s **+ controller Start** | Firmware update mode (OTA) — *Pulsar v1 only*. Refused while a [VMU save](#host-programs-the-screen-and-your-saves) is being written |
| Tap, tap, then hold 3.5s | Same update mode, **no controller needed** — *Pulsar v1 only* |
| **Tap once, then hold 3.5s** | **Browser configuration mode** — [remap buttons](#remapping-buttons-from-your-browser). Refused while a [VMU save](#host-programs-the-screen-and-your-saves) is being written |
| Hold about 10s | Sleep — shows `BYE`, releases into deep sleep (the DK halts instead). Waits for any [VMU save still being written](#host-programs-the-screen-and-your-saves) |
| Hold 15s | Sleep **now**, even mid-save — the blocks not yet written are lost |
| Triple-press | Switch profile (Xbox ⇄ Dreamcast) and reboot. Refused while a [VMU save](#host-programs-the-screen-and-your-saves) is being written |

The three tap-then-hold gestures are told apart by the **number of taps before the hold**:
one tap is configuration, two is controller-free update, three short presses (no hold at
all) is the profile toggle. Begin the hold within about two seconds of the first tap, or it
counts as an ordinary hold.

The sync LED blinks faster once you pass 2s, so you can see the next step coming before you reach it. Release at that point to pair; keep holding to sleep.

**Firmware update** has two routes. The usual one needs both hands: hold the sync button past 3.5s *while* the Dreamcast controller's **Start** button is held. Three fast flashes confirm it. It is refused **below 50% battery** unless you are charging — the display shows `CHRG` if so. It is also refused while a VMU save is being written: no flashes, and the display shows `SAVE` (unless a program owns the screen) — try again once the disk icon is gone. Holding past 3.5s with Start down does **not** clear your pairing.

The second route needs no controller at all: **tap the sync button twice, then hold it past 3.5s**. Begin the hold within about two seconds of the first tap, or it counts as an ordinary hold. Two taps rather than three keeps it distinct from the profile toggle, which is three *short* presses. This exists so an adapter with nothing plugged in — or with a controller that has stopped responding — can still be updated.

This gesture is for **Pulsar v1**, which updates wirelessly. On a XIAO or DK build the gesture does nothing useful — those boards are reflashed over USB or a probe instead. See [Updating the firmware](#updating-the-firmware).

Entering pairing mode does **not** forget the host you already have. Change your mind — let
the 60 seconds lapse, or walk away — and the adapter goes back to the host it was paired
with and reconnects as though nothing happened. The bond is replaced only once a new host
actually finishes pairing.

Once a new host does pair, the **old** host still has the adapter in its Bluetooth list, and
that entry is now stale. Forget the adapter there — same as any single-bond controller (Xbox,
etc.). While the 60-second window is open the old host cannot reconnect on the pairing it
already has; if it keeps interrupting, turn its Bluetooth off until the new host is paired.

**If the computer forgets the adapter first**, the adapter does not know: it still holds its
side of the pairing and keeps quietly trying to reconnect to a device that has stopped
answering, then sleeps to save battery. It will **not** re-appear in the Bluetooth list on its
own. Hold sync for about 3 seconds to offer it up again — and start the computer's scan *before* the
gesture, because the adapter is only discoverable for 60 seconds after it.

### Profiles

Two identities, switchable with a triple-press. **Use Xbox by default** — it works essentially everywhere tested: macOS (browser + Steam), Windows (+ Steam), Linux (xpadneo), Steam Deck, Batocera, Nintendo Switch 2 (docked, through an 8BitDo USB Wireless Adapter 2), BlueRetro, and BLE receivers.

The **Dreamcast** profile is **not** a Dreamcast-controller emulation — it's a plain, **generic BLE HID gamepad**; the only "Dreamcast" thing about it is the Bluetooth name. Pick it if you'd rather not present as an Xbox controller (e.g. to avoid Xbox button prompts in games) or for a host that prefers a neutral HID gamepad.

| Profile | Best for | Bluetooth name |
|---|---|---|
| **Xbox** (default) | macOS (browser + Steam), Windows (+ Steam), Linux (xpadneo), Steam Deck, Batocera, Switch 2 (docked, via 8BitDo USB Wireless Adapter 2), BlueRetro, iBlueControlMod / BLE receivers — anything that recognizes an Xbox controller | Xbox Wireless Controller |
| **Dreamcast** | A plain, generic BLE HID gamepad (neutral identity — only the Bluetooth name is Dreamcast-branded) — Android, simple HID consumers, or hosts where you'd rather not present as Xbox | Dreamcast Wireless Controller |

After switching, forget the adapter on your host and pair again so it picks up the new HID layout. The profile is saved to flash.

## Remapping Buttons From Your Browser

**Firmware 243 or later.** You can change what every Dreamcast control sends. The saved map
lives on the adapter, applies to **both profiles**, and follows the adapter to every host
you pair with — there is nothing to install on the host and nothing to re-do when you switch
computers.

### Entering configuration mode

**Tap sync once, then press it again and hold through 3.5 seconds**, until the adapter
resets. It disconnects from your host and advertises as **`Pulsar Configure`** for 60
seconds.

This is a separate, unbonded identity: while it is in configuration mode the adapter is not
a gamepad, has no bond, and will not appear as a controller. Anything that ends the session
— finishing, disconnecting, letting the 60 seconds lapse, or losing power — resets it
straight back to normal operation with your existing pairing intact.

### Making changes

Open the configure page in **Chrome or Edge on a computer, or Chrome on Android** (it uses
Web Bluetooth, which Safari and Firefox do not implement), connect to `Pulsar Configure`,
and you get a live view of the controller: press a button and you see it register. Changes
**preview live** on the adapter before you commit them, so you can try a layout and feel it
working. Nothing is written to flash until you choose to save.

> **Only the durable map survives.** A preview is exactly that — if the session ends while
> you are previewing, the adapter reverts to the last map you saved. Save before you walk
> away.

### On the other boards

Remapping is board-independent — it is the same firmware, and a XIAO or DK build enters
configuration mode with the same gesture and is configured the same way.

## VMU Display

The adapter draws on the VMU LCD while connected — a profile splash on every connect, then a rotating pulsar with battery indicator. Mode transitions get their own splash.

<table>
  <tr>
    <td align="center"><img src="images/std.jpeg" width="220" alt="Xbox profile splash"><br>Xbox profile (boot)</td>
    <td align="center"><img src="images/ext.jpeg" width="220" alt="Dreamcast profile splash"><br>Dreamcast profile (boot)</td>
    <td align="center"><img src="images/pulsar.jpeg" width="220" alt="Rotating pulsar"><br>In-session</td>
  </tr>
  <tr>
    <td align="center"><img src="images/sync.jpeg" width="220" alt="SYNC splash"><br>Pairing mode</td>
    <td align="center"><img src="images/bye.jpeg" width="220" alt="BYE splash"><br>Sleeping</td>
    <td></td>
  </tr>
</table>

The profile splash holds for ~30 seconds after connect, then transitions to the rotating pulsar with battery indicator.

**VMU Pro:** a community tester on v0.6.0 has confirmed the VMU Pro shows Pulsar's display. Reading
and writing saves on it through Pulsar has not been tested yet.

> **Battery note:** the VMU advances the pulsar animation about 4 times per second (every
> ~260 ms), plus extra writes on splash transitions. This costs roughly 5–10% of battery life vs. running with no LCD activity.

### Host programs: the screen and your saves

The adapter also offers a Bluetooth service that lets a program on the host reach the docked
VMU: draw its own screen on the LCD, and read and write the memory card's save blocks. With
no such program running, nothing changes — the adapter draws its own screens as above. The
service is published for anyone to build against in
[host_integration.md](host_integration.md), with reference scripts that push a frame and read
a card.

What you will notice when a program uses it:

- **Its screen wins.** A host's frame replaces the pulsar while that host is connected, and
  the adapter's own animation returns when the link drops.
- **Reads wait for you to put the controller down.** The card is only read while the controller has
  been untouched for about a second, so a transfer never costs you an input mid-game.
- **Saves show a disk icon.** While a save is being written to the card, a small disk icon
  sits in the top-left corner of the LCD and the status LED turns amber
  ([LED Indicators](#led-indicators)). **Don't pull the VMU while it's showing.**
- **Saves finish before sleep.** A save already accepted keeps being written for up to 30
  seconds if the link drops, and the sleep hold waits for it — `BYE` appears once
  the card is up to date. Hold for 15 seconds to sleep regardless; the blocks not yet
  written are lost. The pairing hold, the update and configuration gestures and the
  profile triple-press are all refused until the save is done.
- **Only your paired host gets in.** While the adapter is paired, another device that tries
  to pair with it is disconnected. To pair something new, hold sync for about 3 seconds first.

## Battery & Charging

The adapter monitors the LiPo battery and reports the level over Bluetooth (visible in your host device's Bluetooth settings or supported games), and draws it on the VMU.

A single-cell LiPo runs from about 4.2 V charged down to about 3.3 V empty. The firmware's
own curve treats **≥ 4.10 V as 100% and ≤ 3.30 V as 0%**, the measured cutoff — so the
reported level reaches empty a little above the cell's absolute floor, deliberately.

How the level is measured depends on the board:

| Board | How it reads | What you see |
|---|---|---|
| **Pulsar v1** | IP5306 fuel gauge over I²C | Four levels (25 / 50 / 75 / 100%). LEDs 1–4 of the bar light in magenta, one per level — a deliberately different color from the status LED so the two meanings can't be confused. |
| **XIAO** | Battery ADC against a LiPo discharge curve | A continuous percentage. The single onboard RGB has no room for a gauge, so it shows status only — read the level on the VMU or your host. |
| **DK** | No battery, no gauge | Nothing. The board reports no battery at all rather than a fake reading. |

Because the Pulsar v1 gauge moves in 25% steps, its indicator jumps between four states
rather than sliding down gradually. That's the gauge, not a fault.

On Pulsar v1:

- **An empty gauge is dim red on LED 1**, not a dark bar — so "the battery is flat" can't be
  mistaken for "no gauge". A cell too low to power the controller shows this beside the red
  searching light: charge it, the controller is fine.
- **The gauge is lit while searching for the controller** too, from two seconds into the
  search, so a flat cell is visible even when nothing answers on the bus.
- **A finished charge reads 100 %** while the cable is still in. The chip's own gauge reads a
  rested full cell as 75 %; the adapter shows full once the charger reports it has finished.

<p align="center"><img src="images/pulsar/edited/controller-underside-usbc.jpg" width="420" alt="USB-C port reachable through the slot opening on the controller underside, with a VMU in the second slot"></p>

*The USB-C port faces out through the slot opening on the controller's underside — the
adapter charges in place, and a VMU in the second slot is unaffected.*

### The charging bolt

While a charger is attached, the VMU's battery icon shows a **lightning bolt inside the
outline instead of the level bars**. It is not an extra level — it replaces the reading, and
the level returns the moment charging stops.

This is deliberate. A charging pack's terminal voltage is pulled up by the charger, so the
level read while charging is optimistic — a battery reading "full" that empties as soon as
you unplug. Showing the bolt says *the reading is not meaningful right now* rather than
quietly showing a wrong one.

When the battery is genuinely critical the icon empties completely, which is the cue to
plug in.

Charge the battery over USB-C — on Pulsar v1 that's the carrier's own port, on a DIY build it's the XIAO's. Use a USB power brick or phone charger. Some laptops (especially MacBooks) have smart USB ports that may reduce or cut power when the adapter is in deep sleep, since the USB peripheral is off and the laptop doesn't detect a device. If you notice the battery not charging from a laptop, either use a standard USB charger or keep the adapter awake while plugged in.

## Rumble

**Pulsar v1 supports rumble through the rumble connector on the carrier** (CN3, 2-pin
JST PH 2.0 mm). The XIAO and DK builds have no rumble connector.

To add rumble:

1. Connect a 3 V coin vibration motor to the rumble connector.
2. Secure the motor and its leads inside the shell. A loose lead weakens rumble.

Rumble requires the **Xbox profile**; the Dreamcast profile has no rumble report. When the
host sends rumble, the adapter drives the motor. Rumble stops when the host stops
it or when the connection drops. The motor draws battery power while it runs.

Tested motors: 3 V coin (button) vibration motors, 10 mm in diameter, 2.7 mm and 3.4 mm
thick.

If no motor is connected, the adapter ignores rumble commands.

## Sleep & Wake

The adapter enters deep sleep to save battery in these situations:

1. **Manual sleep** -- hold the sync button for about 10 seconds.
2. **No Bluetooth connection** for 60 seconds after power-on or after the host disconnects
   (advertising timeout) — or for 3 minutes after a link that was lost.
3. **Controller not found** for 60 seconds after Bluetooth connects (detection timeout).
4. **Controller disconnected** for 60 seconds while BLE is connected (re-detect timeout).
5. **No controller input** for 10 minutes while connected (inactivity timeout).

When asleep, the nRF52840 itself draws microamps, but **the board around it draws more** —
the LED rail and the power path stay powered, and the figure has not been characterized on
Pulsar v1 yet. Treat deep sleep as low power, not as zero: expect a unit left for weeks to
need charging. The battery charges normally from USB while asleep.

**To wake up:** Press the sync button. The adapter performs a full restart and reconnects to your paired device.

The **DK** has no battery and no power management, so it halts on the sleep gesture instead of entering deep sleep — the goodbye splash still runs, which is what makes the flow testable on the bench.

## Updating the firmware

> **Updating from v0.5.0 or earlier: you need to pair again, once.**
>
> v0.6.0 changed how the adapter presents itself over Bluetooth (so it works with the 8BitDo
> USB Wireless Adapter 2), and old pairings are not carried across. The same was true of
> updates from v0.3.0 or earlier. After updating, the adapter does not reconnect to your
> host on its own, and the host may still list it as paired. Forget the adapter in your
> host's Bluetooth settings, hold sync for about 3 seconds, and pair fresh. It may appear as a new
> device; remove the old entry. This is a one-time step — later updates keep your pairing.

How you update depends on the board:

**Pulsar v1 — wireless.** Hold sync past 3.5s with the controller's **Start** held; three fast
flashes confirm it and the adapter reboots into update mode advertising as `PulsarDFU`. It is
refused **below 50% battery** unless you're charging, showing `CHRG` on the VMU — charge first
and retry — and while a VMU save is being written, showing `SAVE` — wait for the disk icon to
clear and retry. The update is signed, so the adapter only accepts official firmware.

> **There is no reset-button route into update mode on Pulsar v1, and no USB drive.**
> Double-tapping reset does nothing, holding a button while powering on does nothing, and no
> `XIAO-BOOT` volume will appear. Both button entry and pin-reset entry are deliberately
> switched off in this board's bootloader — the sync + Start gesture is the only way in.
>
> Two consequences:
>
> - **You do not need the controller attached.** The sync + Start gesture checks that Start is
>   held, but the tap-tap-hold chord — two taps, then hold past 3.5s — reaches update mode on
>   its own. Older firmware had only the first route, so an adapter with nothing plugged in
>   could not be updated by hand at all.
> - **A failed or interrupted update is not a brick.** If the firmware is missing or
>   incomplete, the adapter enters update mode on its own at power-on and waits to be
>   re-flashed. Plug it in, reload the update page, and try again.

#### Your browser has to support Web Bluetooth

The update page talks to the adapter over Bluetooth from the browser, and not every browser
allows that. If the page never shows a device chooser, this is almost always why.

| Browser | Works? |
|---|---|
| **Chrome / Edge / Opera** on Windows or macOS | Yes, out of the box |
| **Brave** | Yes, **but you must turn it on first** — see below |
| **Chrome on Linux** | Needs `chrome://flags/#enable-experimental-web-platform-features` enabled, plus BlueZ 5.41 or newer |
| **Firefox** | No — not supported on any platform |
| **Safari**, including iPhone and iPad | No — not supported, and not planned |

**Brave** ships with Web Bluetooth switched off deliberately, as a privacy choice. To enable
it: open `brave://flags`, search for **Web Bluetooth API**, set it to **Enabled**, and relaunch
the browser. Without that step the page loads normally and never finds your adapter,
with no error to explain why — which is exactly what makes it worth checking first.

**On an iPhone or iPad there is no way to make Safari work**, because Apple does not implement
the API. Update from a computer, or use a third-party Web Bluetooth browser such as Bluefy.

**XIAO — USB drag-and-drop.** Double-tap the reset button; the board mounts as a USB drive
called `XIAO-BOOT`. Copy the `.uf2` file onto it and it reboots into the new firmware.

> **The web updater will not find a XIAO build — use the USB route.** This is not a fault in
> your browser or your board. A DIY XIAO runs the stock Adafruit bootloader, which speaks an
> older update protocol whose Bluetooth service Chrome blocks permanently, by name, as a
> matter of policy. No browser will ever reach it. Pulsar v1 carries a different bootloader
> specifically so the web route works there.

**DK — debug probe.** Flash over the onboard debugger with your usual tool.

Release builds are required on every board. Debug builds miss the Maple Bus timing window and
the controller will not be read reliably.

## LED Indicators

Every board shows the same *states*; what lights up differs.

**Pulsar v1 — five-LED bar.** LED 0 carries status; LEDs 1–4 are the battery gauge and stay
lit through status changes, so losing the controller doesn't blank your battery reading. The
colors are deliberately dim to avoid glare through the shell window.

| LED 0 | Meaning |
|---|---|
| Dim red | Searching for controller |
| Dim green | Controller found / connected |
| Dim amber | Writing a save to the VMU — leave it docked |
| All dark | Sleeping, or idle and waiting for a host to connect |

LED 1 lit dim red is the gauge reading empty — charge the battery.

<p align="center"><img src="images/pulsar/edited/controller-back-led-bar.jpg" width="360" alt="Adapter in the VMU slot, status LED lighting the shell green"></p>

*The status LED lighting the shell from the VMU slot (green = connected). The magenta
gauge LEDs sit behind the same window.*

**XIAO — onboard RGB (one LED).** No battery gauge; the level is on the VMU and your host.

**DK — discrete kit LEDs.** LED4 searching, LED3 connected, LED2 flickers on Maple TX
activity. LED1 is the sync LED.

| State | XIAO (RGB) | DK | Meaning |
|---|---|---|---|
| Starting up | Green blink ×3 | — | Boot |
| Searching | Solid red | LED4 on | Looking for the controller |
| Connected | Solid green | LED3 on | Controller found |
| Saving | Amber (red + green) | — (the DK does not write to a VMU) | Writing a save to the VMU |
| Pairing mode | Fast blue blink | Sync LED blinking | Discoverable for 60s |
| Sync held | Blink | Sync LED blink | Button held, action pending |
| Past sync point | Faster blink | Faster blink | Approaching sleep |
| Profile switched | 5 quick flashes | 5 quick flashes | Confirmed, about to reboot |
| Off | Off | Off | Sleeping or idle |

The sync LED behavior (blink while held, faster past the 2s point, five flashes on profile
switch) is the same on all three boards — on Pulsar v1 and XIAO it's the blue channel of the
status light, on the DK it's LED1.

## Troubleshooting

**Controller and VMU are dead until I connect a host (Pulsar v1)**
- Expected. The adapter only powers the controller once a Bluetooth host is connected, so an
  idle adapter charges instead of running the controller. Connect your host: the VMU chirps as
  it powers up and the status light goes green. If it stays dark *after* connecting, work
  through the entry below.

**Controller not detected (status stays on *searching* — red, or LED4 on the DK)**
- On Pulsar v1, look at LED 1 first: dim red there means the battery is too low to power the controller. Charge it.
- Check that the controller cable is securely connected to the adapter.
- Make sure the controller is receiving 5V power.
- Try unplugging and re-plugging the controller.

**Double-tapping reset does nothing / no USB drive appears (Pulsar v1)**
- Expected. This board has no reset-button route into update mode and no `XIAO-BOOT` volume — button and pin-reset entry are both disabled in its bootloader. Use the sync + Start gesture instead. See [Updating the firmware](#updating-the-firmware).

**The update page never shows a device chooser (Pulsar v1)**
- Check the browser first. **Brave** has Web Bluetooth off by default — enable **Web Bluetooth API** in `brave://flags` and relaunch. **Firefox and Safari** don't support it at all, including on iPhone and iPad. **Chrome on Linux** needs `chrome://flags/#enable-experimental-web-platform-features`. Chrome, Edge, and Opera on Windows or macOS work as-is. See [Updating the firmware](#updating-the-firmware).
- If the browser is fine, make sure the adapter is actually in update mode — it advertises as `PulsarDFU`, not under its usual name.

**The web updater never finds my adapter (XIAO build)**
- Expected, and not fixable from your side. A DIY XIAO runs the Adafruit bootloader, whose update service Chrome blocks by policy. Update it over USB with the `.uf2` file instead.

**I can't get into update mode — no controller attached (Pulsar v1)**
- Use the controller-free chord instead: tap sync twice, then hold it past 3.5s, starting the hold within about two seconds of the first tap. If the firmware itself is broken or missing, the adapter enters update mode on its own at power-on without any gesture.

**It won't reconnect after a firmware update**
- Expected after updating from v0.5.0 or earlier — the pairing does not survive that update, even if your host still lists the adapter as paired. Forget the adapter on your host, hold sync for about 3 seconds, and pair fresh. See [Updating the firmware](#updating-the-firmware).

**Battery indicator jumps in big steps (Pulsar v1)**
- Normal. The IP5306 gauge reports four levels, so the bar moves 100 → 75 → 50 → 25 rather than sliding down continuously.

**Rumble does nothing**
- Rumble requires a Pulsar v1 with a motor connected to the rumble connector, the Xbox
  profile, and a host that sends rumble. If rumble is weak, check the motor's leads. See [Rumble](#rumble).

**The stick pulls to one side after a reconnect**
- The controller powered on while the stick was held. Release the stick and all buttons for
  about 15 seconds. See [If the stick pulls to one side](#if-the-stick-pulls-to-one-side).

**Can't find "Xbox Wireless Controller" in Bluetooth**
- The adapter may not be in pairing mode. Hold the sync button for about 3 seconds to enter pairing mode.
- Make sure you're within Bluetooth range (about 10 meters / 30 feet).
- On some devices, you may need to "forget" the old pairing first, then hold sync for about 3 seconds to re-pair.

**Previously paired device can't reconnect after syncing to a new device**
- Go to Bluetooth settings on the old device and select "Forget This Device" for the adapter.
- Then hold the sync button for about 3 seconds on the adapter to enter pairing mode and pair fresh.

**Connected but no input**
- Some hosts need a moment after connecting to discover services. Wait a few seconds after the connection is established.
- Try pressing buttons on the Dreamcast controller to verify it's responding.

**Adapter keeps going to sleep**
- Press the sync button to wake it up.
- The adapter sleeps after 60 seconds without a Bluetooth connection (3 minutes after a lost link), 60 seconds if Bluetooth connects but no controller is detected, or after 10 minutes of no controller input. Keep interacting with the controller to prevent the inactivity timeout.

**Inputs feel wrong or mapped incorrectly**
- Try the other profile: triple-press sync to switch between Xbox and Dreamcast. After switching, forget the adapter on your host and pair fresh — most hosts cache the HID layout per-bond.
- Some hosts remap buttons in their own settings (Steam Input, accessibility shortcuts). Check there too.

**Flycast's mapping screen shows the stick "Up"/"Left" rows blank**
- Use the **Xbox** profile for SDL-based emulators (Flycast, RetroArch); the Dreamcast stick maps to the left analog stick.
- After "Reset to default," Flycast may label only the **Down**/**Right** rows ("Left Stick Y+/X+") and leave **Up**/**Left** blank. That's cosmetic — it binds the *full* axis to both directions, so the stick works fully in-game. No need to reset again or hand-map the blank rows.
