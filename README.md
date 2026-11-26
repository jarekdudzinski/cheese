# Cheese

*No account, no cloud, just cheese.*

Cheese edits the profiles stored inside a Logitech mouse: DPI steps, buttons, report rate and lighting. The settings are written into the mouse's own memory, so they keep working with Cheese closed, after a reboot, and on any other computer. No vendor software, no login, nothing running in the background.

(Logitech mice really do have a feature called "Mouse Button Spy". Cheese uses it for good: to show you which button is which.)

## What it does

- **DPI steps:** up to five per profile. Set each one, or switch it off, so the DPI button cycles through only the steps you want. Choose the step a profile starts with, and a "sniper" step used while a button is held.
- **Buttons:** any mouse button, a keyboard key with Ctrl / Shift / Alt / Super, a media key, or a mouse function (DPI cycle, DPI shift, profile switching, …), or disabled.
- **Identify buttons:** press buttons on the mouse and Cheese highlights their rows.
- **Profiles:** create them from the factory settings or copy them, name them, choose which ones the profile button cycles through, delete them, and pick the active one.
- **Report rate:** wireless and wired, up to what the mouse supports (8000 Hz on the G305 X).
- **Lighting** on mice with RGB: off, static colour, breathing, or a two-colour wave.

Several mice at once are fine; pick one from the drop-down.

## Supported mice

| Mouse | Profile format | Tested |
|---|---|---|
| G305 X Superlight (Lightspeed) | 7 | reading and saving |
| G305 Lightspeed | 3 | reading; saving tested only against a simulated mouse |

Other mice with onboard profiles (HID++ 2.0 feature 0x8100) in formats 1–3 or 6–7 will probably work, since they share these layouts. Mice in other formats are detected, but Cheese refuses to edit them. Adding one is mostly a new entry in the layout table in `crates/core/src/profile.rs`.

Only Linux can talk to the mouse so far. Windows and macOS builds compile but cannot reach a mouse yet.

## Install (Linux)

Download `Cheese-<version>-x86_64.AppImage` from the releases, make it executable and run it:

```sh
chmod +x Cheese-*-x86_64.AppImage
./Cheese-*-x86_64.AppImage
```

Cheese talks to the receiver through `/dev/hidraw*`. Most desktops with systemd let the logged-in user open Logitech receivers already. If Cheese says it has no permission, install the udev rule and plug the receiver in again:

```sh
sudo cp packaging/linux/70-cheese.rules /etc/udev/rules.d/
sudo udevadm control --reload
```

## Build

Needs Rust; `rust-toolchain.toml` pins the version, so rustup installs it automatically.

```sh
cargo run --release                       # build and start
cargo test --workspace                    # tests run against a simulated mouse
sh packaging/linux/appimage.sh            # build Cheese-<version>-x86_64.AppImage and install it into ~/Apps
NO_INSTALL=1 sh packaging/linux/appimage.sh   # build only; the AppImage lands in ~/.cache/cheese/
```

Two read-only tools help with new mice:

```sh
cargo run -p cheese-engine --example read -- --hex   # print what the connected mice hold, with sector dumps
cargo run -p cheese-engine --example scan            # trace the HID++ traffic while looking for mice
```

## Is it safe?

Cheese only writes the user profile slots and the profile list. The factory profile is read-only in the mouse and is never touched. Every profile carries a checksum; if one were ever damaged, the mouse ignores it and falls back to its factory profile. Bytes that Cheese does not understand are written back exactly as they were read.

## How it works

The code is a Rust workspace with an [egui](https://github.com/emilk/egui) window:

- `crates/core`: HID++ messages, the profile memory layouts, button bindings, DPI lists. No I/O.
- `crates/engine`: app state and commands, the background thread that talks to the mouse, and device discovery.
- `crates/ui-egui`: the window.
- `apps/cheese`: the program.

The profile layouts were worked out by comparing the mice's own factory profiles against [libratbag](https://github.com/libratbag/libratbag)'s notes on HID++ onboard profiles.

## Licence

GPL-3.0-or-later; see [LICENSE](LICENSE).

Logitech, Lightspeed and G HUB are trademarks of Logitech. Cheese is an independent project, not made or endorsed by Logitech.
