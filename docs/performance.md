# Performance

The host was an AMD Ryzen 7 7800X3D on Linux 7.3.9-arch1-1 with Rust 1.100.1 and Mesa 26.3.2-arch1.1. The offscreen checks used the Radeon RX 9060 XT through RADV/Vulkan with render-node access, and llvmpipe with LLVM 23.1.5 through surfaceless EGL/OpenGL. The test Wayland compositor was Sway 1.12 with virtual outputs. Vulkan Wayland presentation in that configuration selected the Raphael iGPU. Hyprland 0.57.2 was installed, but testing used exclusively headless and fake-provider environments. No physical display timing was measured.

## Reference Radeon offscreen

Each case has 1,200 samples after 30 warmup frames and uses synthetic 240 Hz animation steps. A retained renderer repeatedly opens, closes and reverses the island, switches between the overview and network detail and moves the pointer highlight. CPU timing includes model and content updates, encoding, and submission. GPU timestamps measure the material and content pass. Wall timing includes readback. These runs used the final release binary after the software soak finished.

| Backdrop and scale | CPU p50 / p95 / p99 ms | GPU p50 / p95 / p99 ms | Readback wall p50 / p95 / p99 ms | Readback >4.17 ms |
|---|---:|---:|---:|---:|
| Transparent 1× | 0.039 / 0.055 / 3.853 | 0.019 / 0.021 / 0.021 | 0.660 / 1.677 / 4.523 | 20 |
| Transparent 2× | 0.043 / 0.073 / 6.985 | 0.064 / 0.072 / 0.074 | 2.234 / 3.294 / 9.489 | 20 |
| Synthetic texture 1× | 0.039 / 0.057 / 3.820 | 0.023 / 0.023 / 0.024 | 0.668 / 1.723 / 4.530 | 20 |
| Synthetic texture 2× | 0.045 / 0.064 / 6.843 | 0.082 / 0.082 / 0.083 | 2.240 / 3.320 / 9.038 | 20 |

Readback times measure the offscreen workload rather than missed compositor frames. The 1× transparent path's sampled RSS went from 86,400 to 87,764 KiB. At 2× it went from 94,132 to 100,516 KiB. The driver produced a RADV non-conformance warning on this installation, and the headless tests still passed.

## Software mixed soak

The 1× synthetic-texture workload ran for 1,800.00 seconds and completed 752,676 measured frames after 30 warmup frames. The table uses the entire raw CSV. Software render pass timestamps describe llvmpipe execution.

| Metric | p50 ms | p95 ms | p99 ms |
|---|---:|---:|---:|
| CPU update, encode and submit | 1.648 | 1.975 | 6.283 |
| Render pass timestamp | 1.597 | 1.838 | 2.629 |
| Wall time including readback | 2.220 | 2.578 | 6.853 |

17,971 frames exceeded the 4.17 ms readback comparison budget. Sampled RSS went from 167,604 to 167,904 KiB, a 300 KiB change, with samples spanning 165,964–169,708 KiB. The workload finished with exit status 0. It ran concurrently with development checks and package builds. The soak binary was preserved at `artifacts/island-shell-soak`, SHA-256 `e51d90cf1a28cf7dd97c45733da417b26a1ac594e3894e22229912b8dafa1d0a`. It represents the rendering candidate before the later native keyboard, service and lifecycle corrections. Its active-player fixture used the same WGSL, geometry, material and content layout. The full timings are in `artifacts/soak.csv` and the process totals are in `artifacts/soak-time.txt`.

## Native headless clock

The first attached buffer was observed within 131 ms using a polling check with warm host caches. During 180.03 seconds of fixture-clock idle time the process used 0.030 seconds of CPU, or 0.017% of one core. The protocol trace recorded six frame callbacks for three minute-boundary updates, including Mesa's own callbacks. The main thread recorded six voluntary context switches. RSS went from 82,048 to 82,872 KiB and PSS from 35,148 to 35,970 KiB. The fixture mode omits service workers. Cold OS startup, live Hyprland refresh and idle CPU with active Linux services remain unmeasured.

## Reproduction and resource accounting

The launcher attached its first buffer within 54–105 ms across four warm runs on Radeon Vulkan in headless Sway at 1.25× scale. The test samples startup in 50 ms intervals. It uses two fixture desktop entries and measures startup to buffer submission.

```sh
cargo build --locked --release
WGPU_BACKEND=vulkan scripts/benchmark artifacts/benchmark-vulkan-final
WGPU_BACKEND=gl LIBGL_ALWAYS_SOFTWARE=1 scripts/benchmark artifacts/benchmark-gl 1800
scripts/wayland-headless artifacts/wayland-headless 180
scripts/launcher-headless artifacts/launcher-headless
```

The nominal 468×572 target contains approximately 1.02 MiB per four-channel plane at scale 1 and 4.08 MiB at scale 2. Two content planes are retained. The headless benchmark also has one output texture, a padded readback buffer and, in texture mode, an approximately 1.33× mip chain. Driver allocation and native swapchain overhead are additional. Per-frame data, adapter information and external process timings are under `artifacts/benchmark-vulkan-final/`. The native protocol trace and idle logs are under `artifacts/wayland-headless/`. A repeat with the final binary and a fresh XDG cache observed the first buffer within 129 ms and zero callbacks across a 2.02-second interval between minute ticks. The final unstripped executable SHA-256 is `2ccef1ea154545c16627789696d93c2da9d3bc5f8a95c14d10150bd717f80fd0`.
