# Architecture

The Cargo package contains one executable. Run it with the native Wayland host or offscreen with deterministic fixtures. Shared Rust state, layout, Pango rendering and WGSL drive both modes.

| Module | Responsibility |
|---|---|
| `config` | Validates XDG TOML before constructing either host |
| `model` | Holds provider state, player selection, panel navigation, clock, and typed requests |
| `geometry` | Analytic spring integration, logical shape/region, and buffer scaling |
| `view` | Shared panel layout, shaped text, original icon paths, clipped hit and keyboard focus geometry |
| `wayland` | Layer role, output/seat lifecycle, configuration, input, event scheduling and graphics presentation |
| `render` | wgpu device, content textures, WGSL material, synthetic blur mips, readback and optional timing queries |
| `services` | Event-driven Linux adapters, bounded storage and asynchronous I/O relative to the UI |
| `launcher` | GIO application catalogue, search ranking, icon cache and keyboard/pointer grid state |
| `demo` | Scripted provider snapshots, offscreen CLI, PNG capture and timing workloads |

## State and frame ownership

Player selection prefers Playing, then the configured bus-name preference, latest activity and lexicographic bus-name order. A Paused player remains eligible for the compact mode for 20 seconds by default. The open panel can still control an available paused or stopped player. Panel and keyboard state are independent of playback. Click targets and the input region use the most recently presented shape. The open layout remains fixed while the animated contour reveals it. Clipped children receive pointer input inside the contour. The header accepts reversals during a morph.

The Wayland thread owns the surface, render submission, motion and model. Poll combines the Wayland fd, worker/signal wake socket and realtime timerfd. The latter is armed at minute boundaries and canceled on realtime changes. A logind resume event wakes and refreshes the UI. Frame callbacks gate drawing, including pointer light decay. The clock wakes at its configured precision. Visible playback progress refreshes once per second while playing. Unrelated provider snapshots received while the panel is closed leave the frame clean.

Versioned Wayland client bindings implement the protocols directly. This keeps role, input region and buffer commits explicit and avoids constructing an xdg-toplevel. A native poll loop keeps scheduling and socket ownership local. libxkbcommon interprets keymaps from the compositor. Pango/HarfBuzz/Cairo handle shaping, fallback and rasterization without a widget toolkit. Two reusable GPU content planes retain shaped content while geometry and lighting animate. A plane is rerasterized and uploaded when its visual content changes. This trades the efficiency of incremental glyph-atlas updates on text changes for a small implementation and a direct clipping contract.

The wgpu surface lifetime is bounded by the owning `Window`, with renderer, swapchain and device released before the Wayland proxies. The Wayland connection outlives the window. Raw Wayland handles are borrowed by the Vulkan surface. Each Cairo/Pango bridge call borrows a live synchronous Cairo context and retains Pango's returned layout. The remaining FFI invokes poll, timerfd and nonblocking subprocess pipe options with owned descriptors.

## Launcher lifetime

Launcher mode runs as a short-lived second process with its own exclusive keyboard layer and no reserved screen space. It uses the same Wayland host and GPU content plane, without starting the island's provider workers. The catalogue is a snapshot of visible GIO applications. Search ranks display name matches ahead of metadata matches and passes the selected desktop entry to GIO for launch. Icon paths and decoded GdkPixbuf images are cached for the lifetime of the launcher. Missing theme icons use built-in category glyphs.

## Provider lifetime

Each provider owns one worker thread. D-Bus workers use libdbus through typed Rust calls and wait on the bus fd. A coalesced snapshot slot per provider and a bounded ordered completion queue wake the Wayland thread. A provider has at most one outstanding mutation from the UI, and rapid volume input retains the latest target. The request keeps the service's unique D-Bus owner, and the worker verifies the owner around commands. The reducer checks the request ID and current owner again before applying results. On owner replacement, providers reprobe and refresh. Read calls finish or time out on their own workers. The mutation wait processes owner-change signals and drops the old request on owner change or shutdown. Any eventual reply from that owner is discarded. Bus connection retries back off to 60 seconds. Individual read calls time out after 650 ms and mutating calls after three seconds. UI shutdown closes command channels and wakes the workers before joining them.

NetworkManager reads connection state, known profiles and nearby access points from the first detected Wi-Fi device. Scans require explicitly clicking Scan nearby and are throttled to one request per 15 seconds. The application can activate existing profiles and disconnect the active Wi-Fi connection. BlueZ uses ObjectManager on a single adapter and handles power or connection changes for paired devices. It issues no discovery or pairing commands. UPower reads the display battery/UPS and charging state. The system audio worker listens to `pactl subscribe` for sink and server changes. A PipeWire system can expose this service through pipewire-pulse. The bounded `wpctl` fallback reads state at startup and after actions when that event path is unavailable. Each mutation refers to the output in the displayed snapshot and uses a single backend. It does not expose a sink picker.

File watching and iCalendar parsing run on the calendar worker. The month is part of each result so a late result cannot replace the selected month. Local artwork reads, HTTPS downloads, and mpv thumbnail extraction run one at a time on a separate worker. The MPRIS adapter checks the current owner and artwork or video URL before publishing a completed cover.
