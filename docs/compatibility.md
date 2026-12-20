# Compatibility and manual acceptance

## Protocols and dependencies

The Linux host requires `wl_compositor` v4+ and a compositor supporting `zwlr_layer_shell_v1`. It binds version 5 when offered. Version 4 or higher is required for On Demand keyboard interactivity. Pointer controls work on earlier layer-shell versions. The host also uses output names, xdg-output logical size when available, fractional-scale v1 with viewporter, and cursor-shape v1 when advertised. With integer scaling, logical positions stay in surface coordinates. The compositor performs output rotation on the client's normally oriented buffer. [Layer-shell protocol](https://wayland.app/protocols/wlr-layer-shell-unstable-v1) · [Fractional-scale protocol](https://wayland.app/protocols/fractional-scale-v1)

Desktop presentation requires Vulkan and an unorm BGRA/RGBA surface with premultiplied alpha. If the driver reports only opaque composition, the app exits with a diagnostic. In wgpu 31.0.1, the EGL/GLES presentation backend advertises opaque alpha. The offscreen path can use Vulkan or surfaceless EGL/GLES on a hardware or software adapter. Tested tooling was Rust 1.100.1, Wayland libraries 1.26.0, libxkbcommon 1.13.3, Pango 1.59.0 and Mesa 26.3.2. Hyprland 0.57.2 was installed in the environment. Headless Sway 1.12 with virtual outputs passed the Wayland lifecycle test on Vulkan. Independent offscreen GPU validation also passed on the reference Radeon RX 9060 XT and on llvmpipe. The operator opted for headless and fake-provider verification. [wgpu documentation](https://docs.rs/wgpu/)

MPRIS uses the session bus. NetworkManager, BlueZ, UPower and logind use the system bus. Services are optional. A PulseAudio-compatible endpoint is required for evented audio, which PipeWire can provide through pipewire-pulse. When only WirePlumber's `wpctl` is available, audio can become stale until the next shell-initiated control or startup. The configured network agent and daemon policies decide whether a saved profile can connect. BlueZ first-time pairing and adding a Wi-Fi profile are handled by your existing system manager. [MPRIS](https://specifications.freedesktop.org/mpris/latest/Player_Interface.html) · [NetworkManager](https://networkmanager.dev/docs/api/latest/gdbus-org.freedesktop.NetworkManager.html) · [BlueZ Device1](https://bluez.readthedocs.io/en/latest/device-api/) · [UPower](https://upower.freedesktop.org/docs/UPower/)

## Optional Hyprland blur

Open your Hyprland config only if you want compositor blur. In the Lua rules syntax, configure the namespace as follows. Start with `ignore_alpha = 0.13` for the default 0.34 tint. It is above the shadow's maximum alpha and below the body alpha. A transparent surface can show a rectangle if a compositor applies blur across its bounding box. Keep blur disabled if the manual check reveals spill. The example uses the documented Lua API and awaits an authorized live test. [Hyprland layer rules](https://wiki.hypr.land/configuring/core/rules/layer-rules/)

```lua
hl.layer_rule({
    match = { namespace = "island-shell" },
    blur = true,
    ignore_alpha = 0.13,
    no_anim = true,
})
```

The layer reserves no space by default. I/O is limited to the visible island. Outside clicks remain with the compositor’s regular clients. A different bar with similar features can coexist, and the shell does not change autostart or replace the bar.

## Headless compositor test

Run `scripts/wayland-headless` after a release build when Sway 1.12, Python and a Vulkan render node are available. It uses two virtual outputs, a temporary runtime directory, a private IPC socket and fixture providers. It exercises configure, premultiplied alpha, fractional resize, output transfer and clean shutdown in a separate compositor without a desktop window. The optional second argument is the idle sampling time in seconds. [wlroots headless backend](https://github.com/swaywm/wlroots/blob/master/docs/env_vars.md)

Run `scripts/launcher-headless` for the launcher input and launch test. The script starts a private Sway compositor, builds a Wayland virtual-input test client with a C compiler, and restricts application discovery to two fixture desktop entries. It checks keyboard search, grid navigation, pointer launch, Escape and the running island's exclusive zone. A Vulkan render adapter is required.

## Manual acceptance

Run the following checks on an authorized Wayland test session. Start with
`island-shell --fixture-wayland --diagnostics` for input and geometry and
then use normal mode only when testing actual providers. Fixture mode clearly labels the clock and header and never sends service commands.

1. Inspect `hyprctl layers`. Expect one `island-shell` layer on the chosen output, centered at the top. Open and close repeatedly, including reversing after motion starts. Confirm normal windows keep their positions.
2. With a normal app behind the island, click the transparent side and bottom padding and the rounded corners. The app behind should receive clicks there. Click the island header and verify it toggles exactly once. Confirm visible compact media buttons consume their own clicks in a normal media session.
3. With the panel open and focused, Tab, Shift-Tab, activate a control, scroll with the wheel or arrow/page keys, and press Escape. Try pointer-leave closure with and without keyboard focus. The collapsed island should hold no keyboard focus.
4. Repeat on 1, 1.25, 1.5 and 2 scale outputs and an output rotated 90 degrees. Unplug the selected output and check the deterministic fallback. Observe reconnect, suspend/resume and compositor shutdown. Relaunch the app in the new compositor session after a compositor restart.
5. Check on a light and dark background with blur disabled and then with the optional rule enabled. Confirm the shadow remains visible without input interception or a blurred rectangle. Compare with the offscreen alpha capture.
6. In an authorized session, verify only intended controls against the available real services. Pairing and credential entry remain in your system manager. Disconnect a test provider and confirm the clock and unrelated controls stay usable.
7. For actual pacing and timing, record the compositor version, monitor scale and refresh, kernel, driver, runtime, commands and frame instrumentation. The offscreen metrics do not measure display pacing.

## Package and unit

Generate the archive with `scripts/package-source`, then build with `makepkg` in the output directory. Review the local-only license status if you intend to redistribute. The package installs the binary, an example config under `/usr/share/doc/island-shell`, and the user unit. For a service started from a session whose user manager has no Wayland environment, run `systemctl --user import-environment WAYLAND_DISPLAY XDG_CURRENT_DESKTOP` in that session first. Then `systemctl --user start island-shell` and `systemctl --user stop island-shell` control the unit. It is not enabled by installation. Remove the package through the package manager after stopping it. XDG configuration is managed separately.
