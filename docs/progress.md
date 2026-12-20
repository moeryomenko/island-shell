# Milestones and acceptance

The approved graph is tracked in Beads under `island-mvp`. Its five child tasks are numbered `.1` through `.5` in milestone order. The checkout began with the implementation contract and no commits.

| Milestone | Delivered | Gate evidence |
|---|---|---|
| M0 | Locked Rust package, validated XDG config, upstream provenance, Wayland/Vulkan presentation path, WGSL and fixtures | PASS for locked check/build and headless premultiplied rendering. Native premultiplied Vulkan negotiation PASS on isolated Sway 1.12 with virtual outputs. |
| M1 | One bounded layer surface, clock, output selection, fractional scaling, contour region, click/reversal and focus policies, event-based scheduling | PASS for clock deadlines, spring/region and input layout tests. PASS for configure, fractional resize, virtual output transfer and clean shutdown on isolated Sway 1.12. |
| M2 | Original glass shader, analytic springs, GPU scene mip sampling and synthetic comparisons | PASS for Naga validation, OpenGL/llvmpipe material tests and own-rendered previews. |
| M3 | MPRIS, NetworkManager, BlueZ, audio, local agenda and UPower. One shared control center and detail layouts | PASS for fake state and command tests, including private D-Bus replacement and in-flight cancellation, timeout, policy denial and fake NetworkManager/BlueZ round trips. Real-daemon check NOT RUN (operator choice). |
| M4 | CLI, responsive layout, docs, package/unit example, visual matrix and timing tooling | PASS for locked validation and responsive offscreen fixtures. Headless Radeon Vulkan measurements and three minutes of native idle are recorded in the performance report. Live Hyprland pacing remains unverified. |

| Check | Result | Evidence |
|---|---|---|
| A01 | PASS | Fake local minute boundaries, DST jump, month rollover, sleep time jump and configured seconds |
| A02 | PASS | Multiple players, preference, pause expiry, disappearance without closing an open panel |
| A03 | PASS (headless) | Typed open/detail/back/close, compact media hit handling and unique keyboard tab stops. Real keyboard focus verification is in A12/A13. |
| A04 | PASS | 60/120/144/240 Hz and irregular partitions, velocity continuity, three damping regimes, settle/resume and reduced motion |
| A05 | PASS (headless) | Input bands at intermediate shapes, clipping hidden controls and scale-to-buffer calculations |
| A06 | PASS | Transparent pixels, RGB bounded by alpha, body alpha coverage and offscreen sRGB/alpha output on llvmpipe |
| A07 | PASS | Undisplaced control, localized dispersion, blur mip changes, synthetic visual comparisons |
| A08 | PASS (headless) | 1/1.25/1.5/2 scales, 320×410 CLI viewport, unclipped hit coordinates, multilingual Pango shaping and no overlap in tested controls |
| A09 | PASS | Isolated fake MPRIS player owner loss/replacement, D-Bus timeout/denial, in-flight cancellation and rejection of late or duplicate typed requests |
| A10 | PASS (fakes) | Real D-Bus signatures exercised against fake MPRIS, NetworkManager and BlueZ, plus typed/coalesced audio intents |
| A11 | PASS | Invalid config fails with original bytes preserved, providers can be absent, artwork remote/traversal paths rejected, transparent compositor shader has no backdrop resource |
| A12 | PASS (virtual outputs) | Isolated Sway 1.12 negotiated premultiplied Vulkan alpha, configured at 1.25, resized and rotated at 1.5, transferred after virtual output removal to 2, and shut down cleanly. Physical hotplug, hardware suspend/resume and live Hyprland lifecycle remain unverified. |
| A13 | NOT RUN | Operator chose headless and fake-provider tests. Real top anchor, click-through and blur threshold need the manual checklist. |
| A14 | PASS | Leap day, month navigation, week starts, recurrence exclusions, all-day span and IANA timezone parsing |
| A15 | PASS | XDG fallback, explicit example, invalid TOML, version and selected viewport/scale PNG through the standalone executable |
| A16 | PASS (headless) | 30-minute llvmpipe soak with 752,676 measured frames, final Radeon Vulkan timing matrix, and 180 seconds of isolated Wayland idle. Live Hyprland pacing and real-service idle remain unverified. |

A fresh static review found duplicate keyboard stops, a seek shortcut that took the volume fraction, a hotplug ordering assumption and ambiguous audio retries. The integrated candidate fixes these with unique focus actions, slider arrow handling, a short output-removal grace window and explicit audio output targets.

The CLI fixture path opens no Wayland connection and starts no real service workers. The manually launched Wayland fixture mode is labeled in the island and uses fixture state. `scripts/validate --private-bus` runs the whole suite in an environment permitted to bind a private Unix socket. The fake daemon uses a temporary socket and a custom configuration with no activation directories.

The visual matrix under `artifacts/demo/` is generated with `scripts/demo`. The assets included in the repository are representative own-rendered views. Live validation instructions are in [compatibility.md](compatibility.md). Expected fallbacks and supported service actions are in [architecture.md](architecture.md) and [configuration.md](configuration.md).

## Verification commands

| Command | Exit | Result |
|---|---:|---|
| `scripts/validate --private-bus` | 0 | fmt, locked all-target check, Clippy, release build, 15 default tests, one GPU test and two private-bus tests. CLI checks and a narrow 1.25-scale demo ran without the live session. |
| `WGPU_BACKEND=gl LIBGL_ALWAYS_SOFTWARE=1 scripts/validate` | 0 | Repeat of default validation and the offscreen alpha/optics test on llvmpipe |
| `LIBGL_ALWAYS_SOFTWARE=1 scripts/demo` | 0 | 16 state/light/scale combinations, alpha diagnostic, optics comparisons and seven motion samples. Checked own-buffer alpha over black, white, blue and checkerboard. |
| `scripts/wayland-headless artifacts/wayland-headless 180` and `scripts/wayland-headless artifacts/wayland-final 2` | 0 / 0 | Virtual Sway initial commit, Vulkan alpha, configure/resize, removal and fallback, controller idle and shutdown. The repeat verified the fixes on the final candidate. |
| `WGPU_BACKEND=vulkan scripts/benchmark artifacts/benchmark-vulkan-final` | 0 | Four 1,200-frame cases with GPU timestamps on the reference Radeon |
| 1,800-second llvmpipe soak via `--benchmark 240 --soak-seconds 1800` | 0 | Full CSV, readback and memory results in the performance report |
| `scripts/package-source` and `makepkg --dir artifacts/package --cleanbuild --force` | 0 / 0 | SHA-256 source verification, isolated locked release build and tests, x86-64 package assembled without installation |

The package was extracted into a temporary directory to check its executable and installed example configuration. The release executable produced an overview PNG using the extracted package's paths.
