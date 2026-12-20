# Island Shell

Island Shell is a native Rust layer-shell client for Linux and Hyprland. A floating clock expands for active media or opens a control center on the same translucent surface.

![Island Shell control center rendered on a synthetic scene](assets/overview-dark.png)

## Build and run

Use Rust 1.100.1, Cargo, pkgconf, libwayland, libxkbcommon, D-Bus, Pango, Cairo, GIO and GdkPixbuf. On Arch these libraries are available as `wayland`, `libxkbcommon`, `dbus`, `pango`, `cairo`, `glib2` and `gdk-pixbuf2`. Use a Vulkan driver that supports transparent Wayland presentation. For AMD this is usually Mesa RADV from `vulkan-radeon`. Install a font family with the scripts you need, such as Noto.

```sh
cargo build --locked --release
target/release/island-shell --check-config
target/release/island-shell --diagnostics
```

Launch from a Hyprland terminal and stop with Ctrl+C. The application uses built-in defaults when the XDG configuration is absent. An explicit `--config PATH` overrides `$XDG_CONFIG_HOME/island-shell/config.toml` or `~/.config/island-shell/config.toml`. Copy the example if you want to customize the output, motion, contrast, or calendar paths. [Example TOML](config/island-shell.toml) · [Configuration reference](docs/configuration.md)

Click the clock or open header to toggle the panel. In the control center, the round Network and Bluetooth buttons toggle their radios, while the labels beside them open details. The media tile includes playback and seeking when supported, and the Sound tile groups mute and volume. Tab and Shift-Tab move between visible controls when the island has keyboard focus. Enter or Space activates a button. Arrow keys move sliders or scroll, Page Up and Page Down scroll farther, and Escape collapses the panel. Use the system network and Bluetooth managers for new credentials and first-time pairing.

## Application launcher

Run `island-shell --launcher` from your Wayland session. Type to filter installed apps, or open the full grid with the grid button, Down, or Enter. Run `island-shell --launcher --browse` to open the grid directly.

Use the arrow keys to select an app, Enter to launch it, Tab or Shift-Tab to switch categories, and Escape to close. Page Up and Page Down move by a screenful. A mouse click can select a category or launch an app. GIO respects desktop-entry visibility and launches the original entry. The launcher opens in the center of the configured island output and reserves no space.

## Preview without a compositor

```sh
target/release/island-shell --demo --state overview --scene dark --png island-demo.png
target/release/island-shell --demo --state network --scale 1.25 --scene light --viewport 320x410 --png island-detail.png
target/release/island-shell --launcher --browse --demo --scene alpha --png launcher.png
scripts/demo
scripts/validate --private-bus
```

The demo uses scripted providers and a generated backdrop. The live shader draws tint, edge highlights and a shadow. Hyprland can optionally blur behind that surface. The refraction preview samples only the synthetic texture. [Rendering and demo controls](docs/rendering.md)

## Local Arch package and user service

```sh
scripts/package-source
cd artifacts/package
makepkg
```

The generated PKGBUILD pins the local archive checksum. To use the package, install the resulting archive through your normal Arch package workflow. Start or stop the installed example unit manually with `systemctl --user start island-shell` and `systemctl --user stop island-shell`. The user manager needs the session's Wayland environment. Stop the unit before removing the package with your normal package manager. The sample unit has no automatic enable target. [Installation, blur rules and manual acceptance](docs/compatibility.md)

[Architecture](docs/architecture.md) · [Upstream provenance](docs/provenance.md) · [Performance](docs/performance.md) · [Acceptance results](docs/progress.md)
