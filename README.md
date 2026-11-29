# Cheese

*No account, no cloud, just cheese.*

Cheese edits the profiles stored inside a Logitech mouse. Settings are written into the mouse's own memory, so they keep working with Cheese closed and on any computer. No vendor software, no login, nothing running in the background.

## Features

- **DPI:** up to five steps per profile; switch steps off, pick the starting step and a "sniper" step.
- **Buttons:** mouse buttons, keys with modifiers, media keys, DPI and profile functions, or disabled. **Identify buttons** highlights the row of the button you press.
- **Profiles:** create, copy, name, delete, choose the active one and which ones the profile button cycles through.
- **Report rate:** up to what the mouse supports.
- **Lighting:** off, static, breathing, and the other effects the mouse lists.

## Supported mice

**Tested** mice were tried with a real mouse. **Experimental** ones are expected to work from public protocol information but have not been tried yet ([reports welcome](#send-a-report)).

| Mouse model | Format | Status |
|---|---|---|
| G305 X Superlight (Lightspeed) | 7 | tested |
| G305 Lightspeed | 3 | tested |
| G102 LIGHTSYNC | 4 | tested |
| G703 | 3 | tested |
| PRO X Superlight 2 | 7 | tested |
| PRO X Superlight 2 SE, 2c, 2c SE, 2 DEX, 2 DEX SE | 6 or 7 | experimental |
| PRO 2 Lightspeed | 6 or 7 | experimental |
| PRO X2 Superstrike, PRO X3 Superstrike | probably 6 or 7 | experimental |
| G305 X | probably 7 | experimental |
| G309 Lightspeed, G705 | not known | experimental |
| G502 X, G502 X Lightspeed, G502 X Plus | 5 | experimental |
| G502, G502 Lightspeed, G403, G903 | probably 3 | experimental |
| G203 | 4 | experimental |

Any mouse with onboard profiles (HID++ 2.0 feature 0x8100, formats 1–7) can be edited; other mice are detected but left alone. Lighting is offered only where its place in the profile is known; otherwise it is kept as it is.

### Send a report

Most of the list above has never been tried. If you have one of these mice, or one Cheese cannot edit:

1. Press **Report…** next to Rescan. This only reads the mouse.
2. Press **Open GitHub issue** and paste the report (it is already copied).
3. Tick what Cheese shows correctly and note anything wrong.

The report holds no serial number, nothing about your computer, and no profile names. A report from a mouse that already works is useful too.

## Install

**Linux:** download `Cheese-<version>-x86_64.AppImage` from the releases, then:

```sh
chmod +x Cheese-*-x86_64.AppImage
./Cheese-*-x86_64.AppImage
```

If Cheese reports no permission to open the receiver, install the udev rule and replug it:

```sh
sudo cp packaging/linux/70-cheese.rules /etc/udev/rules.d/
sudo udevadm control --reload
```

**macOS** (Apple Silicon, macOS 11 or newer; not yet tried with a mouse, so [reports](#send-a-report) are welcome): download `Cheese-<version>-macos-arm64.zip` from the releases, unzip it and move Cheese to Applications. The app is not notarized, so macOS blocks it the first time: try to open it, then press **Open Anyway** under System Settings > Privacy & Security. If Cheese reports that it cannot open the receiver, allow it under Input Monitoring in the same place and start it again.

The statuses under Supported mice come from Linux.

## Build

Needs Rust; `rust-toolchain.toml` pins the version.

```sh
cargo run --release                          # build and start
cargo test --workspace                       # tests against simulated mice
sh packaging/linux/appimage.sh               # build the AppImage into ./release and install it into ~/Apps
NO_INSTALL=1 sh packaging/linux/appimage.sh  # build only, no install
sh packaging/macos/build-app.sh              # macOS: zip into ./release, app into ~/Apps (needs librsvg)
cargo run -p cheese-engine --example read -- --hex  # read-only: dump what the mice hold
cargo run -p cheese-engine --example scan           # read-only: trace HID++ discovery
```

## Is it safe?

Cheese writes only the user profiles and the profile list. The factory profile is read-only and never touched. Each profile carries a checksum, and a damaged one makes the mouse fall back to its factory profile. Bytes Cheese does not understand are written back unchanged.

## Licence

GPL-3.0-or-later; see [LICENSE](LICENSE).

Logitech, Lightspeed and G HUB are trademarks of Logitech. Cheese is an independent project, not made or endorsed by Logitech.
