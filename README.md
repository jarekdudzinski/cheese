# Cheese

*No account, no cloud, just cheese.*

Cheese edits the profiles stored inside a Logitech mouse: DPI steps, buttons, report rate and lighting. The settings are written into the mouse's own memory, so they keep working with Cheese closed, after a reboot, and on any other computer. No vendor software, no login, nothing running in the background.

## What it does

- **DPI steps:** up to five per profile. Set each one, or switch it off, so the DPI button cycles through only the steps you want. Choose the step a profile starts with, and a "sniper" step used while a button is held.
- **Buttons:** any mouse button, a keyboard key with Ctrl / Shift / Alt / Super, a media key, or a mouse function (DPI cycle, DPI shift, profile switching, …), or disabled.
- **Identify buttons:** press buttons on the mouse and Cheese highlights their rows.
- **Profiles:** create them from the factory settings or copy them, name them, choose which ones the profile button cycles through, delete them, and pick the active one.
- **Report rate:** wireless and wired, up to what the mouse supports (8000 Hz on the G305 X).
- **Lighting** on mice with a light: off, static colour, breathing, or (on newer mice) a two-colour wave.


## Supported mice

Tried with a real mouse:

| Mouse | Profile format |
|---|---|
| G305 X Superlight (Lightspeed) | 7 |
| G305 Lightspeed | 3 |

Expected to work from public protocol information, but not yet tried with a mouse ([reports welcome](#please-send-a-report-for-your-mouse)):

| Mouse | Profile format |
|---|---|
| PRO X Superlight 2, 2 SE, 2c, 2c SE, 2 DEX, 2 DEX SE | 6 or 7 |
| PRO 2 Lightspeed | 6 or 7 |
| PRO X2 Superstrike, PRO X3 Superstrike | probably 6 or 7 |
| G305 X | probably 7 |
| G309 Lightspeed | not known |
| G502 X, G502 X Lightspeed, G502 X Plus | 5 |
| G502, G502 Lightspeed, G403, G703, G903 | probably 3 |
| G705 | not known |
| G203, G102 LIGHTSYNC | 4 |

Cheese edits any mouse with onboard profiles (HID++ 2.0 feature 0x8100) in formats 1–7 with 255-byte profiles; other mice are detected, but Cheese refuses to edit them. Lighting is offered where its place in the profile is known: RGB mice with a single light or in formats 6–7, and the logo light of older mice such as the G703; each mouse offers the effects it lists. Other mice keep their lighting as it is.

### Please send a report for your mouse

I own only a few of these mice, so most of the list above has never been tried. If you have one of them, or a Logitech mouse Cheese cannot edit yet, a report from you would help a lot, and would be much appreciated.

1. Press **Report…** next to Rescan. Reading the mouse for a report changes nothing on it.
2. Press **Open GitHub issue**. The report is copied for you; paste it into the form.
3. Tick what Cheese shows correctly, and add anything that looked wrong.

The report describes the mouse and the profiles stored in it. It holds no serial number and nothing about your computer, and it leaves out your profile names. You can read the whole report before sending it. Even a report from a mouse that already works is useful: it moves the mouse to the tested list.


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

## macOS (experimental)

macOS support is new and has not been tried with a mouse yet. There is no download: build it from source (below), which also needs Xcode's command line tools. If macOS blocks access to the mouse, allow Cheese, or the terminal you start it from, under System Settings > Privacy & Security > Input Monitoring.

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
cargo run -p cheese-engine --example read -- --report   # print the report the Report button makes
cargo run -p cheese-engine --example scan            # trace the HID++ traffic while looking for mice
```

## Is it safe?

Cheese only writes the user profile slots and the profile list. The factory profile is read-only in the mouse and is never touched. Every profile carries a checksum; if one were ever damaged, the mouse ignores it and falls back to its factory profile. Bytes that Cheese does not understand are written back exactly as they were read.


## Licence

GPL-3.0-or-later; see [LICENSE](LICENSE).

Logitech, Lightspeed and G HUB are trademarks of Logitech. Cheese is an independent project, not made or endorsed by Logitech.
