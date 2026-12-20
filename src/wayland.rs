use std::{
    collections::BTreeMap,
    fs::File,
    io::{self, Read},
    os::{
        fd::{AsFd, AsRawFd},
        unix::{fs::FileExt, net::UnixStream},
    },
    ptr::NonNull,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, anyhow, bail};
use chrono::Local;
use raw_window_handle::{
    RawDisplayHandle, RawWindowHandle, WaylandDisplayHandle, WaylandWindowHandle,
};
use wayland_client::{
    Connection, Dispatch, DispatchError, Proxy, QueueHandle, WEnum,
    backend::WaylandError,
    delegate_noop,
    globals::{GlobalListContents, registry_queue_init},
    protocol::{
        wl_callback, wl_compositor, wl_keyboard, wl_output, wl_pointer, wl_region, wl_registry,
        wl_seat, wl_surface,
    },
};
use wayland_protocols::{
    wp::{
        cursor_shape::v1::client::{wp_cursor_shape_device_v1, wp_cursor_shape_manager_v1},
        fractional_scale::v1::client::{wp_fractional_scale_manager_v1, wp_fractional_scale_v1},
        viewporter::client::{wp_viewport, wp_viewporter},
    },
    xdg::xdg_output::zv1::client::{zxdg_output_manager_v1, zxdg_output_v1},
};
use wayland_protocols_wlr::layer_shell::v1::client::{
    zwlr_layer_shell_v1 as shell, zwlr_layer_surface_v1 as layer,
};
use xkbcommon::xkb;

use crate::{
    config::{Config, Layer},
    geometry::{Motion, PADDING, Shape, Spring, pixels},
    launcher::{self, Catalogue, Hit, Launcher},
    model::{Action, Command, Event, Model, Panel, Request},
    render::{self, Backdrop, Frame, Gpu, Renderer},
    services::Bridge,
    view::{self, Control, Views},
};

const BTN_LEFT: u32 = 0x110;
const NAMESPACE: &str = "island-shell";
const LAUNCHER_NAMESPACE: &str = "island-shell-launcher";
const RETRY: Duration = Duration::from_millis(150);
const CLOSED_GRACE: Duration = Duration::from_millis(250);

#[derive(Default)]
struct Output {
    proxy: Option<wl_output::WlOutput>,
    description: Option<zxdg_output_v1::ZxdgOutputV1>,
    name: String,
    logical: Option<[u32; 2]>,
    mode: [u32; 2],
    transform: Option<wl_output::Transform>,
    scale: u32,
}

impl Output {
    fn size(&self) -> [u32; 2] {
        self.logical.unwrap_or_else(|| {
            let [w, h] = self.mode.map(|side| side / self.scale.max(1));
            if [w, h].contains(&0) {
                return [1920, 1080];
            }
            match self.transform {
                Some(
                    wl_output::Transform::_90
                    | wl_output::Transform::_270
                    | wl_output::Transform::Flipped90
                    | wl_output::Transform::Flipped270,
                ) => [h, w],
                _ => [w, h],
            }
        })
    }

    fn release(self) {
        if let Some(output) = self.description {
            output.destroy();
        }
        if let Some(output) = self.proxy.filter(|proxy| proxy.version() >= 3) {
            output.release();
        }
    }
}

struct Window {
    // Drop graphics resources before destroying the native handles they borrow.
    renderer: Option<Renderer>,
    target: Option<wgpu::Surface<'static>>,
    gpu: Option<Gpu>,
    format: Option<wgpu::TextureFormat>,
    role: layer::ZwlrLayerSurfaceV1,
    surface: wl_surface::WlSurface,
    viewport: Option<wp_viewport::WpViewport>,
    fractional: Option<wp_fractional_scale_v1::WpFractionalScaleV1>,
    output: u32,
    token: u64,
    wanted: [u32; 2],
    configured: Option<[u32; 2]>,
    layout: Option<([u32; 2], u32)>,
    preferred_integer: Option<u32>,
    preferred_fractional: Option<u32>,
    awaiting_frame: bool,
    region: Vec<[i32; 4]>,
    exclusive_zone: i32,
    keyboard_open: bool,
    closed: Option<Instant>,
}

impl Drop for Window {
    fn drop(&mut self) {
        self.renderer.take();
        self.target.take();
        self.gpu.take();
        if let Some(fractional) = self.fractional.take() {
            fractional.destroy();
        }
        if let Some(viewport) = self.viewport.take() {
            viewport.destroy();
        }
        self.role.destroy();
        self.surface.destroy();
    }
}

impl Window {
    fn update_input_region(
        &mut self,
        compositor: &wl_compositor::WlCompositor,
        qh: &QueueHandle<Host>,
        region: Vec<[i32; 4]>,
    ) {
        if self.region != region {
            let input = compositor.create_region(qh, ());
            for &[x, y, w, h] in &region {
                input.add(x, y, w, h);
            }
            self.surface.set_input_region(Some(&input));
            input.destroy();
            self.region = region;
        }
    }
}

struct Signals(Vec<signal_hook::SigId>);

impl Drop for Signals {
    fn drop(&mut self) {
        for id in self.0.drain(..) {
            signal_hook::low_level::unregister(id);
        }
    }
}

pub struct Options {
    pub diagnostics: bool,
    pub fixtures: bool,
    pub launcher: bool,
    pub browse: bool,
}

pub fn run(config: Config, options: Options) -> Result<()> {
    let conn = Connection::connect_to_env().context("connecting to the Wayland compositor")?;
    let (globals, mut queue) = registry_queue_init::<Host>(&conn)?;
    let qh = queue.handle();
    let compositor = globals
        .bind(&qh, 4..=6, ())
        .context("Wayland compositor version 4 is required")?;
    let shell: shell::ZwlrLayerShellV1 = globals
        .bind(&qh, 1..=5, ())
        .context("the compositor must support wlr layer-shell")?;
    let viewporter = globals.bind(&qh, 1..=1, ()).ok();
    let fractional = globals.bind(&qh, 1..=1, ()).ok();
    let output_manager = globals.bind(&qh, 1..=3, ()).ok();
    let cursor_manager = globals.bind(&qh, 1..=1, ()).ok();
    let mut graphics = wgpu::InstanceDescriptor::new_without_display_handle_from_env();
    graphics.backends &= wgpu::Backends::VULKAN;
    if graphics.backends.is_empty() {
        bail!("Wayland presentation requires Vulkan with premultiplied surface alpha");
    }
    let (mut wake, writer) = UnixStream::pair()?;
    wake.set_nonblocking(true)?;
    writer.set_nonblocking(true)?;
    let mut signals = Signals(Vec::new());
    for signal in [libc::SIGINT, libc::SIGTERM] {
        signals.0.push(signal_hook::low_level::pipe::register(
            signal,
            writer.try_clone()?,
        )?);
    }
    let now = Instant::now();
    let launcher = options.launcher.then(|| {
        let catalogue = if options.fixtures {
            Catalogue::fixture()
        } else {
            Catalogue::discover()
        };
        let mut launcher = Launcher::new(catalogue);
        if options.browse {
            launcher.browse();
        }
        launcher
    });
    let mut host = Host {
        compositor,
        shell,
        viewporter,
        fractional,
        output_manager,
        cursor_manager,
        cursor: None,
        outputs: BTreeMap::new(),
        seats: BTreeMap::new(),
        seat_id: None,
        pointer: None,
        keyboard: None,
        xkb: None,
        keyboard_focused: false,
        window: None,
        serial: 0,
        gpu_instance: wgpu::Instance::new(graphics),
        launcher,
        launcher_pressed: None,
        options,
        model: Model::new(config, now, Local::now()),
        motion: Motion::new(232.0, 44.0),
        last_motion: now,
        light: Spring::at(0.0),
        press_light: Spring::at(0.0),
        pointer_xy: [0.0; 2],
        last_pointer_inside: false,
        pressed: None,
        recent_shape: None,
        views: Views::default(),
        dirty: true,
        retry: None,
        leave: None,
        bridge: None,
        clock: now,
        clock_timer: ClockTimer::new().ok(),
        progress_due: None,
        playback_due: None,
        stop: false,
    };
    globals.contents().with_list(|list| {
        for global in list {
            host.global(
                globals.registry(),
                &qh,
                global.name,
                &global.interface,
                global.version,
            );
        }
    });
    queue.roundtrip(&mut host)?;
    if host.launcher.is_some() {
        host.clock_timer = None;
    } else if host.options.fixtures {
        host.model = crate::demo::fixture(
            host.model.config.clone(),
            crate::demo::State::Clock,
            host.model.wall.with_timezone(&Local),
        );
        host.model.fixture_banner = true;
    } else {
        host.bridge = Some(Bridge::start(&host.model.config, host.model.month, writer)?);
    }
    if host.outputs.is_empty() {
        eprintln!("No Wayland outputs available; waiting for an output");
    }

    loop {
        if let Err(error) = queue.dispatch_pending(&mut host) {
            if matches!(&error, DispatchError::Backend(error) if connection_closed(error)) {
                break;
            }
            return Err(error).context("dispatching Wayland events");
        }
        if host.stop {
            break;
        }
        host.receive();
        let now = Instant::now();
        if host.launcher.is_none() && host.clock <= now {
            host.update_clock(now);
        }
        if host.leave.is_some_and(|deadline| deadline <= now) {
            host.leave = None;
            if !host.keyboard_focused
                && !host.last_pointer_inside
                && host.model.panel != Panel::Closed
            {
                host.action(Action::Toggle, 0.0);
            }
        }
        host.ensure_window(&qh)?;
        if host.stop {
            break;
        }
        if host.retry.is_some_and(|deadline| deadline <= now) {
            host.retry = None;
        }
        if host.can_render() {
            host.render(&conn, &qh)?;
        }
        let Some(guard) = queue.prepare_read() else {
            continue;
        };
        let mut events = libc::POLLIN;
        if let Err(error) = queue.flush() {
            match error {
                WaylandError::Io(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    events |= libc::POLLOUT
                }
                error if connection_closed(&error) => break,
                error => return Err(error).context("flushing Wayland requests"),
            }
        }
        let mut poll_fds = [
            libc::pollfd {
                fd: conn.as_fd().as_raw_fd(),
                events,
                revents: 0,
            },
            libc::pollfd {
                fd: wake.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            },
            libc::pollfd {
                fd: host.clock_timer.as_ref().map_or(-1, |t| t.0.as_raw_fd()),
                events: libc::POLLIN,
                revents: 0,
            },
        ];
        let closed_deadline = host
            .window
            .as_ref()
            .and_then(|w| w.closed)
            .map(|closed| closed + CLOSED_GRACE);
        let clock_deadline = host.launcher.is_none().then_some(host.clock);
        let playback_deadline = host.frame_ready().then_some(host.playback_due).flatten();
        let next = [
            host.retry,
            host.leave,
            clock_deadline,
            closed_deadline,
            playback_deadline,
        ]
        .into_iter()
        .flatten()
        .min();
        let timeout = next.map_or(-1, |next| {
            next.saturating_duration_since(Instant::now())
                .as_millis()
                .clamp(1, i32::MAX as u128) as i32
        });
        // The array provides exactly three initialized pollfd entries for this synchronous syscall.
        let result = unsafe {
            libc::poll(
                poll_fds.as_mut_ptr(),
                poll_fds.len() as libc::nfds_t,
                timeout,
            )
        };
        if result < 0 {
            let error = io::Error::last_os_error();
            if error.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return Err(error).context("waiting for Wayland and provider events");
        }
        if poll_fds[0].revents & libc::POLLIN != 0 {
            match guard.read() {
                Ok(_) => {}
                Err(WaylandError::Io(e)) if e.kind() == io::ErrorKind::WouldBlock => {}
                Err(error) if connection_closed(&error) => break,
                Err(error) => return Err(error).context("reading Wayland events"),
            }
        } else {
            drop(guard);
            if poll_fds[0].revents & (libc::POLLHUP | libc::POLLERR) != 0 {
                break;
            }
        }
        if poll_fds[1].revents & libc::POLLIN != 0 {
            let mut bytes = [0; 512];
            while let Ok(size) = wake.read(&mut bytes) {
                if size == 0 {
                    break;
                }
                if bytes[..size].contains(&b'X') {
                    host.stop = true;
                    break;
                }
            }
        }
        if poll_fds[2].revents & libc::POLLIN != 0 {
            if let Some(timer) = &mut host.clock_timer {
                let _ = timer.0.read(&mut [0; 8]);
            }
            host.clock = Instant::now();
        }
    }
    host.window.take();
    let _ = queue.flush();
    Ok(())
}

fn connection_closed(error: &WaylandError) -> bool {
    matches!(error, WaylandError::Io(error) if matches!(error.kind(),
        io::ErrorKind::BrokenPipe | io::ErrorKind::ConnectionReset | io::ErrorKind::UnexpectedEof |
        io::ErrorKind::NotConnected | io::ErrorKind::ConnectionAborted))
}

struct ClockTimer(File);

impl ClockTimer {
    fn new() -> io::Result<Self> {
        use std::os::fd::FromRawFd;
        // timerfd_create returns ownership of a new descriptor on success.
        let fd = unsafe {
            libc::timerfd_create(libc::CLOCK_REALTIME, libc::TFD_CLOEXEC | libc::TFD_NONBLOCK)
        };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Self(unsafe { File::from_raw_fd(fd) }))
    }

    fn arm(&self, wall: chrono::DateTime<chrono::FixedOffset>) {
        let it = libc::itimerspec {
            it_interval: libc::timespec {
                tv_sec: 0,
                tv_nsec: 0,
            },
            it_value: libc::timespec {
                tv_sec: wall.timestamp().div_euclid(60) * 60 + 60,
                tv_nsec: 0,
            },
        };
        // The absolute timer follows realtime adjustments and wakes on wall-clock jumps or resume.
        unsafe {
            libc::timerfd_settime(
                self.0.as_raw_fd(),
                libc::TFD_TIMER_ABSTIME | libc::TFD_TIMER_CANCEL_ON_SET,
                &it,
                std::ptr::null_mut(),
            )
        };
    }
}

struct Host {
    compositor: wl_compositor::WlCompositor,
    shell: shell::ZwlrLayerShellV1,
    viewporter: Option<wp_viewporter::WpViewporter>,
    fractional: Option<wp_fractional_scale_manager_v1::WpFractionalScaleManagerV1>,
    output_manager: Option<zxdg_output_manager_v1::ZxdgOutputManagerV1>,
    cursor_manager: Option<wp_cursor_shape_manager_v1::WpCursorShapeManagerV1>,
    cursor: Option<wp_cursor_shape_device_v1::WpCursorShapeDeviceV1>,
    outputs: BTreeMap<u32, Output>,
    seats: BTreeMap<u32, wl_seat::WlSeat>,
    seat_id: Option<u32>,
    pointer: Option<wl_pointer::WlPointer>,
    keyboard: Option<wl_keyboard::WlKeyboard>,
    xkb: Option<xkb::State>,
    keyboard_focused: bool,
    window: Option<Window>,
    serial: u64,
    gpu_instance: wgpu::Instance,
    options: Options,
    model: Model,
    launcher: Option<Launcher>,
    launcher_pressed: Option<Hit>,
    motion: Motion,
    last_motion: Instant,
    light: Spring,
    press_light: Spring,
    pointer_xy: [f32; 2],
    last_pointer_inside: bool,
    pressed: Option<Action>,
    recent_shape: Option<Shape>,
    views: Views,
    dirty: bool,
    retry: Option<Instant>,
    leave: Option<Instant>,
    bridge: Option<Bridge>,
    clock: Instant,
    clock_timer: Option<ClockTimer>,
    progress_due: Option<Instant>,
    playback_due: Option<Instant>,
    stop: bool,
}

impl Host {
    fn global(
        &mut self,
        r: &wl_registry::WlRegistry,
        qh: &QueueHandle<Self>,
        id: u32,
        kind: &str,
        version: u32,
    ) {
        match kind {
            "wl_output" => {
                let proxy: wl_output::WlOutput = r.bind(id, version.min(4), qh, id);
                let description = self
                    .output_manager
                    .as_ref()
                    .map(|m| m.get_xdg_output(&proxy, qh, id));
                self.outputs.insert(
                    id,
                    Output {
                        proxy: Some(proxy),
                        description,
                        ..Default::default()
                    },
                );
            }
            "wl_seat" => {
                self.seats.insert(id, r.bind(id, version.min(8), qh, id));
                if self.seat_id.is_none() {
                    self.seat_id = Some(id);
                }
            }
            _ => {}
        }
    }

    fn update_clock(&mut self, now: Instant) {
        let wall = Local::now();
        let month = self.model.month;
        self.dirty |= self.model.update_time(now, wall);
        if month != self.model.month {
            self.send(Request {
                id: 0,
                command: Command::Agenda(self.model.month),
            });
        }
        if self.progress_due.is_some_and(|deadline| deadline <= now) {
            self.dirty = true;
        }
        self.schedule_clock(now);
    }

    fn schedule_clock(&mut self, now: Instant) {
        self.clock = now + self.model.deadline();
        self.progress_due = self
            .model
            .tracks_progress()
            .then_some(now + Duration::from_secs(1));
        if let Some(timer) = &self.clock_timer {
            timer.arm(self.model.wall);
        }
    }

    fn receive(&mut self) {
        while let Some(event) = self.bridge.as_ref().and_then(Bridge::receive) {
            let resume = matches!(event, Event::Resume);
            self.model.now = Instant::now();
            self.dirty |= self.model.panel != Panel::Closed
                || matches!(event, Event::Players(_) | Event::Resume);
            if let Some(request) = self.model.notify(event) {
                self.send(request);
            }
            self.clock = self.model.now;
            if resume {
                self.last_motion = Instant::now() - Duration::from_secs(2);
                if let Some(w) = &mut self.window {
                    w.awaiting_frame = false;
                    w.layout = None;
                }
            }
            if self.options.diagnostics {
                eprintln!(
                    "providers media={} network={} bluetooth={} audio={} battery={}",
                    self.model.players.available().is_some(),
                    self.model.network.available().is_some(),
                    self.model.bluetooth.available().is_some(),
                    self.model.audio.available().is_some(),
                    self.model.battery.available().is_some_and(Option::is_some)
                );
            }
        }
    }

    fn send(&mut self, request: Request) {
        let id = request.id;
        let provider = request.command.provider();
        if let Some(bridge) = &self.bridge {
            if bridge.request(request).is_err() {
                self.model.notify(Event::Completion(
                    id,
                    provider,
                    Err("Service busy or unavailable. Try again.".into()),
                ));
            }
        } else if id != 0 {
            self.model.notify(Event::Completion(id, provider, Ok(())));
        }
    }

    fn ensure_window(&mut self, qh: &QueueHandle<Self>) -> Result<()> {
        let is_launcher = self.launcher.is_some();
        let wanted = self
            .outputs
            .iter()
            .filter(|(_, out)| out.proxy.is_some())
            .min_by_key(|(id, out)| {
                (
                    out.name != self.model.config.island.output,
                    out.name.is_empty(),
                    out.name.as_str(),
                    **id,
                )
            })
            .map(|(&id, out)| {
                (
                    id,
                    if is_launcher {
                        launcher::surface_size(out.size())
                    } else {
                        self.model.desired_surface(out.size())
                    },
                )
            });
        if let Some(window) = &self.window {
            let transfer = !self.outputs.contains_key(&window.output)
                || wanted.is_some_and(|(id, _)| id != window.output);
            if !transfer && window.closed.is_some_and(|at| at.elapsed() < CLOSED_GRACE) {
                // A compositor can close the role just before announcing output removal.
                return Ok(());
            }
            if transfer || window.closed.is_some() {
                let compositor_closed = !transfer;
                self.window.take();
                self.recent_shape = None;
                self.keyboard_focused = false;
                self.last_pointer_inside = false;
                self.pressed = None;
                self.launcher_pressed = None;
                if compositor_closed {
                    self.stop = true;
                    return Ok(());
                }
            }
        }
        let Some((id, wanted)) = wanted else {
            return Ok(());
        };
        if let Some(window) = &mut self.window {
            if window.wanted != wanted {
                window.wanted = wanted;
                window.role.set_size(wanted[0], wanted[1]);
                window.surface.commit();
            }
            return Ok(());
        }
        self.serial += 1;
        let token = self.serial;
        let output = &self.outputs[&id];
        let surface = self.compositor.create_surface(qh, token);
        let role_layer = match (is_launcher, self.model.config.island.layer) {
            (true, _) => shell::Layer::Overlay,
            (false, Layer::Top) => shell::Layer::Top,
            (false, Layer::Overlay) => shell::Layer::Overlay,
        };
        let role = self.shell.get_layer_surface(
            &surface,
            output.proxy.as_ref(),
            role_layer,
            if is_launcher {
                LAUNCHER_NAMESPACE
            } else {
                NAMESPACE
            }
            .into(),
            qh,
            token,
        );
        role.set_size(wanted[0], wanted[1]);
        let exclusive_zone = if is_launcher {
            role.set_anchor(layer::Anchor::empty());
            // Center on the output, including any space reserved by panels.
            -1
        } else {
            role.set_anchor(layer::Anchor::Top);
            let margin = self.model.config.island.body_top_margin() as i32 - PADDING as i32;
            role.set_margin(margin, 0, 0, 0);
            self.model.exclusive_zone(wanted.map(|side| side as f32))
        };
        role.set_exclusive_zone(exclusive_zone);
        role.set_keyboard_interactivity(if is_launcher {
            layer::KeyboardInteractivity::Exclusive
        } else {
            layer::KeyboardInteractivity::None
        });
        let empty = self.compositor.create_region(qh, ());
        surface.set_input_region(Some(&empty));
        empty.destroy();
        let viewport = self
            .viewporter
            .as_ref()
            .map(|v| v.get_viewport(&surface, qh, ()));
        let fractional = viewport
            .as_ref()
            .and(self.fractional.as_ref())
            .map(|m| m.get_fractional_scale(&surface, qh, token));
        surface.commit();
        self.window = Some(Window {
            renderer: None,
            target: None,
            gpu: None,
            format: None,
            role,
            surface,
            viewport,
            fractional,
            output: id,
            token,
            wanted,
            configured: None,
            layout: None,
            preferred_integer: None,
            preferred_fractional: None,
            awaiting_frame: false,
            region: Vec::new(),
            exclusive_zone,
            keyboard_open: is_launcher,
            closed: None,
        });
        self.dirty = true;
        Ok(())
    }

    fn frame_ready(&self) -> bool {
        self.retry.is_none()
            && self
                .window
                .as_ref()
                .is_some_and(|w| w.closed.is_none() && w.configured.is_some() && !w.awaiting_frame)
    }

    fn can_render(&self) -> bool {
        self.frame_ready()
            && (self.dirty
                || self.motion.moving()
                || self.light.moving()
                || self.press_light.moving()
                || self.playback_due.is_some_and(|due| due <= Instant::now()))
    }

    fn render(&mut self, conn: &Connection, qh: &QueueHandle<Self>) -> Result<()> {
        let window = self.window.as_mut().unwrap();
        let logical_size = window.configured.unwrap();
        let integer_scale = window
            .preferred_integer
            .unwrap_or_else(|| self.outputs[&window.output].scale.max(1));
        let scale = window.preferred_fractional.unwrap_or(integer_scale * 120);
        let physical = pixels(logical_size, scale);
        let logical = logical_size.map(|size| size as f32);
        if window.layout != Some((logical_size, scale)) {
            if window.target.is_none() {
                let display = NonNull::new(conn.backend().display_ptr().cast())
                    .context("Wayland display handle disappeared")?;
                let surface = NonNull::new(window.surface.id().as_ptr().cast())
                    .context("Wayland surface handle disappeared")?;
                // Window drops this wgpu surface before destroying wl_surface. Connection outlives Host.
                let target = unsafe {
                    self.gpu_instance
                        .create_surface_unsafe(wgpu::SurfaceTargetUnsafe::RawHandle {
                            raw_display_handle: Some(RawDisplayHandle::Wayland(
                                WaylandDisplayHandle::new(display),
                            )),
                            raw_window_handle: RawWindowHandle::Wayland(WaylandWindowHandle::new(
                                surface,
                            )),
                        })
                }
                .context("creating the Wayland graphics surface")?;
                let gpu = Gpu::new(&self.gpu_instance, Some(&target))
                    .context("no Vulkan adapter can present to this Wayland display")?;
                let format = render::surface_format(&target.get_capabilities(&gpu.adapter))?;
                window.target = Some(target);
                window.gpu = Some(gpu);
                window.format = Some(format);
            }
            let target = window.target.as_ref().unwrap();
            let gpu = window.gpu.as_ref().unwrap();
            let format = window.format.unwrap();
            let mut config = target
                .get_default_config(&gpu.adapter, physical[0], physical[1])
                .ok_or_else(|| anyhow!("adapter offers no Wayland surface configuration"))?;
            config.format = format;
            config.alpha_mode = wgpu::CompositeAlphaMode::PreMultiplied;
            config.present_mode = wgpu::PresentMode::Fifo;
            target.configure(&gpu.device, &config);
            window.renderer = Some(Renderer::new(
                gpu.clone(),
                physical,
                format,
                Backdrop::Transparent,
            )?);
            if let Some(view) = &window.viewport {
                view.set_destination(logical_size[0] as i32, logical_size[1] as i32);
                window.surface.set_buffer_scale(1);
            } else {
                window.surface.set_buffer_scale(integer_scale as i32);
            }
            if self.options.diagnostics {
                let info = gpu.adapter.get_info();
                let output = &self.outputs[&window.output].name;
                eprintln!(
                    "{} {} backend={:?} adapter={} output={} alpha=premultiplied buffer={}x{} scale={} fractional={} layer-shell-v{}",
                    if self.launcher.is_some() {
                        LAUNCHER_NAMESPACE
                    } else {
                        NAMESPACE
                    },
                    env!("CARGO_PKG_VERSION"),
                    info.backend,
                    info.name,
                    output,
                    physical[0],
                    physical[1],
                    scale as f32 / 120.0,
                    window.fractional.is_some(),
                    self.shell.version()
                );
            }
            window.layout = Some((logical_size, scale));
            self.views = Views::default();
        }
        let target = window.target.as_ref().unwrap();
        let (output, suboptimal) = match target.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(frame) => (frame, false),
            wgpu::CurrentSurfaceTexture::Suboptimal(frame) => (frame, true),
            wgpu::CurrentSurfaceTexture::Lost => {
                window.renderer.take();
                window.target.take();
                window.gpu.take();
                window.layout = None;
                self.retry = Some(Instant::now() + RETRY);
                return Ok(());
            }
            wgpu::CurrentSurfaceTexture::Outdated => {
                window.layout = None;
                self.retry = Some(Instant::now() + RETRY);
                return Ok(());
            }
            wgpu::CurrentSurfaceTexture::Timeout | wgpu::CurrentSurfaceTexture::Occluded => {
                self.retry = Some(Instant::now() + Duration::from_millis(500));
                return Ok(());
            }
            wgpu::CurrentSurfaceTexture::Validation => {
                bail!("Wayland presentation configuration was rejected")
            }
        };
        if let Some(launcher) = &mut self.launcher {
            let appearance = &self.model.config.appearance;
            let view = view::launcher(launcher, logical, appearance.theme);
            let layout = launcher.layout(logical);
            let input = if let Some(panel) = layout.panel {
                vec![(panel, 25.0)]
            } else {
                vec![
                    (layout.search, 26.0),
                    (layout.browse, 23.0),
                    (layout.close, 23.0),
                ]
            };
            window.update_input_region(
                &self.compositor,
                qh,
                input
                    .into_iter()
                    .flat_map(|(rect, radius)| {
                        Shape {
                            rect,
                            radius,
                            notch: false,
                        }
                        .region()
                    })
                    .collect(),
            );
            let renderer = window.renderer.as_ref().unwrap();
            if self.views.panel != view {
                renderer.set_content(1, &view::rasterize(&view, logical, physical, appearance)?);
                self.views.panel = view;
            }
            window.surface.frame(qh, window.token);
            window.awaiting_frame = true;
            renderer.draw(
                &output.texture.create_view(&Default::default()),
                &launcher::frame(logical, appearance),
            );
            renderer.gpu.queue.present(output);
            self.dirty = suboptimal;
            if suboptimal {
                window.layout = None;
            }
            return Ok(());
        }
        let renderer = window.renderer.as_ref().unwrap();
        let now = Instant::now();
        let dt = (now - self.last_motion).as_secs_f64();
        self.last_motion = now;
        self.model.now = now;
        self.motion.advance(dt);
        self.model.retarget(&mut self.motion, logical);
        if self.recent_shape.is_none() {
            self.motion.advance(2.0);
        }
        for spring in [&mut self.light, &mut self.press_light] {
            if self.model.config.appearance.reduced_motion || dt > 1.0 {
                spring.settle();
            } else if spring.moving() {
                spring.advance(dt, 0.26, 0.9);
                if (spring.value - spring.target).abs() < 0.001 && spring.velocity.abs() < 0.02 {
                    spring.settle();
                }
            }
        }
        let shape = self.motion.shape(logical, self.model.config.island.notch);
        let mut views = view::build(&self.model, logical);
        if self.model.scroll > views.panel.max_scroll {
            self.model.scroll = views.panel.max_scroll;
            views = view::build(&self.model, logical);
        }
        if self.views.compact != views.compact {
            renderer.set_content(
                0,
                &view::rasterize(
                    &views.compact,
                    logical,
                    physical,
                    &self.model.config.appearance,
                )?,
            );
        }
        if self.views.panel != views.panel {
            renderer.set_content(
                1,
                &view::rasterize(
                    &views.panel,
                    logical,
                    physical,
                    &self.model.config.appearance,
                )?,
            );
        }
        self.views = views;
        let open = self.model.panel != Panel::Closed;
        let active_view = if open {
            &self.views.panel
        } else {
            &self.views.compact
        };
        if self.playback_due.is_none_or(|due| due <= now) || !active_view.animates_playback() {
            self.playback_due = active_view
                .animates_playback()
                .then_some(now + view::PLAYBACK_FRAME);
        }
        let zone = self.model.exclusive_zone(logical);
        // Keep the previous reserve until a shrinking compact island has finished animating.
        if zone != window.exclusive_zone
            && (zone > window.exclusive_zone || open || !self.motion.moving())
        {
            window.role.set_exclusive_zone(zone);
            window.exclusive_zone = zone;
        }
        if self.shell.version() >= 4 && window.keyboard_open != open {
            window.role.set_keyboard_interactivity(if open {
                layer::KeyboardInteractivity::OnDemand
            } else {
                layer::KeyboardInteractivity::None
            });
            window.keyboard_open = open;
        }
        window.update_input_region(&self.compositor, qh, shape.region());
        let renderer = window.renderer.as_ref().unwrap();
        window.surface.frame(qh, window.token);
        window.awaiting_frame = true;
        renderer.draw(
            &output.texture.create_view(&Default::default()),
            &Frame {
                logical,
                shape,
                reveal: self.motion.reveal(),
                appearance: &self.model.config.appearance,
                unbacked_overview: self.model.panel_page() == Panel::Overview,
                pointer: [
                    self.pointer_xy[0],
                    self.pointer_xy[1],
                    self.light.value as f32,
                    self.press_light.value as f32,
                ],
                displacement: 0.0,
                dispersion: 0.0,
                blur: 0.0,
            },
        );
        renderer.gpu.queue.present(output);
        self.recent_shape = Some(shape);
        self.dirty = suboptimal;
        if suboptimal {
            window.layout = None;
        }
        Ok(())
    }

    fn action(&mut self, action: Action, fraction: f64) {
        self.model.now = Instant::now();
        if !self.motion.moving() {
            self.last_motion = self.model.now;
        }
        if let Some(request) = self.model.act(action, fraction) {
            self.send(request);
        }
        self.clock = self.model.now;
        self.dirty = true;
    }

    fn input_view(&self) -> &view::View {
        if self.model.panel == Panel::Closed {
            &self.views.compact
        } else {
            &self.views.panel
        }
    }

    fn control_at_pointer(&self) -> Option<Control> {
        let shape = self.recent_shape?;
        if self.model.panel != Panel::Closed && self.motion.reveal() < 0.60 {
            return None;
        }
        self.input_view().hit(shape, self.pointer_xy).cloned()
    }

    fn move_pointer(&mut self, x: f64, y: f64) {
        self.pointer_xy = [x as f32, y as f32];
        if self.launcher.is_some() {
            return;
        }
        let now = Instant::now();
        if !self.light.moving() && !self.motion.moving() && !self.press_light.moving() {
            self.last_motion = now;
        }
        self.last_pointer_inside = true;
        self.light.target = 1.0;
        self.leave = None;
        self.dirty = true;
        if self.pressed == Some(Action::Volume)
            && let Some(control) = self
                .input_view()
                .controls
                .iter()
                .find(|c| c.action == Action::Volume)
        {
            self.action(Action::Volume, control.fraction(self.pointer_xy));
        }
    }

    fn button(&mut self, pressed: bool) {
        if let Some(launcher) = &self.launcher {
            let hit = self
                .launcher_size()
                .and_then(|size| launcher.layout(size).hit(self.pointer_xy));
            if pressed {
                self.launcher_pressed = hit;
            } else if let Some(action) = self
                .launcher_pressed
                .take()
                .filter(|hit_on_press| Some(*hit_on_press) == hit)
            {
                self.launcher_action(action);
            }
            return;
        }
        let Some(shape) = self.recent_shape else {
            return;
        };
        if !self.motion.moving() && !self.press_light.moving() && !self.light.moving() {
            self.last_motion = Instant::now();
        }
        self.press_light.target = f64::from(pressed);
        self.dirty = true;
        let control = self.control_at_pointer();
        if pressed {
            self.model.focus = None;
            if !shape.contains(self.pointer_xy) {
                return;
            }
            self.pressed = control.as_ref().map(|hit| hit.action.clone()).or_else(|| {
                (self.model.panel == Panel::Closed || self.pointer_xy[1] <= shape.rect.y + 52.0)
                    .then_some(Action::Toggle)
            });
            if let Some(control) = control.filter(|c| c.enabled && c.action == Action::Volume) {
                self.action(Action::Volume, control.fraction(self.pointer_xy));
            }
        } else if let Some(action) = self.pressed.take() {
            if action == Action::Volume || !shape.contains(self.pointer_xy) {
                return;
            }
            match control {
                Some(hit) if hit.action == action && hit.enabled => {
                    self.action(action, hit.fraction(self.pointer_xy))
                }
                None if action == Action::Toggle
                    && (self.model.panel == Panel::Closed
                        || self.pointer_xy[1] <= shape.rect.y + 52.0) =>
                {
                    self.action(action, 0.0)
                }
                _ => {}
            }
        }
    }

    fn launcher_size(&self) -> Option<[f32; 2]> {
        self.window
            .as_ref()?
            .configured
            .map(|size| size.map(|side| side as f32))
    }

    fn launcher_action(&mut self, action: Hit) {
        let Some(launcher) = &mut self.launcher else {
            return;
        };
        match action {
            Hit::Close => self.stop = true,
            Hit::Browse => launcher.browse(),
            Hit::Clear => launcher.clear(),
            Hit::Filter(category) => launcher.filter(category),
            Hit::App(position) => {
                let name = launcher.app(position).map(|app| app.name.clone());
                match launcher.launch(position) {
                    Ok(true) => {
                        if self.options.diagnostics
                            && let Some(name) = name
                        {
                            eprintln!("launcher opened {name}");
                        }
                        self.stop = true;
                    }
                    Ok(false) => {}
                    Err(error) => launcher.error = Some(format!("{error:#}")),
                }
            }
        }
        self.dirty = true;
    }

    fn launcher_key(&mut self, key: u32, text: &str, shift: bool, ctrl: bool) {
        if !self.keyboard_focused {
            return;
        }
        let Some(size) = self.launcher_size() else {
            return;
        };
        let Some(launcher) = &mut self.launcher else {
            return;
        };
        let layout = launcher.layout(size);
        let row = layout.cols as isize;
        let page = row * layout.rows as isize;
        match key {
            xkb::keysyms::KEY_Escape => self.launcher_action(Hit::Close),
            xkb::keysyms::KEY_Return | xkb::keysyms::KEY_KP_Enter if launcher.shows_results() => {
                let selected = launcher.selected;
                self.launcher_action(Hit::App(selected));
            }
            xkb::keysyms::KEY_Return | xkb::keysyms::KEY_KP_Enter => launcher.browse(),
            xkb::keysyms::KEY_BackSpace => launcher.backspace(),
            xkb::keysyms::KEY_u | xkb::keysyms::KEY_U if ctrl => launcher.clear(),
            xkb::keysyms::KEY_Tab | xkb::keysyms::KEY_ISO_Left_Tab => {
                launcher.cycle_filter(shift || key == xkb::keysyms::KEY_ISO_Left_Tab)
            }
            xkb::keysyms::KEY_Down
            | xkb::keysyms::KEY_Up
            | xkb::keysyms::KEY_Left
            | xkb::keysyms::KEY_Right
            | xkb::keysyms::KEY_Page_Down
            | xkb::keysyms::KEY_Page_Up => {
                let open = launcher.shows_results();
                launcher.browse();
                if open {
                    let delta = match key {
                        xkb::keysyms::KEY_Down => row,
                        xkb::keysyms::KEY_Up => -row,
                        xkb::keysyms::KEY_Left => -1,
                        xkb::keysyms::KEY_Right => 1,
                        xkb::keysyms::KEY_Page_Down => page,
                        _ => -page,
                    };
                    launcher.step(delta);
                }
            }
            _ if !text.is_empty() => launcher.insert(text),
            _ => return,
        }
        self.dirty = true;
    }

    fn key(&mut self, key: u32, shift: bool) {
        if !self.keyboard_focused || self.model.panel == Panel::Closed {
            return;
        }
        match key {
            xkb::keysyms::KEY_Escape => self.action(Action::Toggle, 0.0),
            xkb::keysyms::KEY_Tab | xkb::keysyms::KEY_ISO_Left_Tab => {
                let Some(shape) = self.recent_shape else {
                    return;
                };
                let enabled = self.views.panel.tab_order(shape);
                if enabled.is_empty() {
                    return;
                }
                let reverse = shift || key == xkb::keysyms::KEY_ISO_Left_Tab;
                let next = match self.model.focus.as_ref().and_then(|focus| {
                    enabled
                        .iter()
                        .position(|&i| self.views.panel.controls[i].action == *focus)
                }) {
                    Some(i) if reverse => (i + enabled.len() - 1) % enabled.len(),
                    Some(i) => (i + 1) % enabled.len(),
                    None if reverse => enabled.len() - 1,
                    None => 0,
                };
                self.model.focus = Some(self.views.panel.controls[enabled[next]].action.clone());
                self.dirty = true;
            }
            xkb::keysyms::KEY_Return | xkb::keysyms::KEY_KP_Enter | xkb::keysyms::KEY_space => {
                if let Some(c) = self
                    .model
                    .focus
                    .as_ref()
                    .and_then(|action| {
                        self.views
                            .panel
                            .controls
                            .iter()
                            .find(|c| &c.action == action)
                    })
                    .filter(|c| {
                        c.enabled && self.recent_shape.is_some_and(|shape| c.visible(shape))
                    })
                    .filter(|c| !matches!(c.action, Action::Volume | Action::Seek))
                    .cloned()
                {
                    self.action(c.action, 0.0);
                }
            }
            xkb::keysyms::KEY_Left | xkb::keysyms::KEY_Right => {
                if let Some(c) = self
                    .model
                    .focus
                    .as_ref()
                    .and_then(|action| {
                        self.views
                            .panel
                            .controls
                            .iter()
                            .find(|c| &c.action == action)
                    })
                    .filter(|c| c.enabled)
                    .cloned()
                {
                    let delta = if key == xkb::keysyms::KEY_Left {
                        -0.05
                    } else {
                        0.05
                    };
                    match c.action {
                        Action::Volume => {
                            let old = self
                                .model
                                .audio
                                .value()
                                .map_or(0.5, |a| a.volume / self.model.config.audio.max_volume);
                            self.action(c.action, old + delta);
                        }
                        Action::Seek => {
                            let old = self
                                .model
                                .panel_player()
                                .map_or(0.5, |p| p.progress(self.model.now));
                            self.action(c.action, old + delta);
                        }
                        _ => {}
                    }
                }
            }
            xkb::keysyms::KEY_Up
            | xkb::keysyms::KEY_Down
            | xkb::keysyms::KEY_Page_Up
            | xkb::keysyms::KEY_Page_Down => {
                let dy = match key {
                    xkb::keysyms::KEY_Up => -24.0,
                    xkb::keysyms::KEY_Down => 24.0,
                    xkb::keysyms::KEY_Page_Up => -120.0,
                    _ => 120.0,
                };
                self.scroll(dy);
            }
            _ => {}
        }
    }

    fn scroll(&mut self, delta: f32) {
        let size = self.launcher_size();
        if let (Some(launcher), Some(size)) = (&mut self.launcher, size) {
            if launcher.shows_results() && delta != 0.0 {
                let cols = launcher.layout(size).cols as isize;
                launcher.step(if delta < 0.0 { -cols } else { cols });
                self.dirty = true;
            }
            return;
        }
        if self.model.panel != Panel::Closed {
            self.model.scroll = (self.model.scroll + delta).clamp(0.0, self.views.panel.max_scroll);
            self.model.focus = None;
            self.dirty = true;
        }
    }
}

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for Host {
    fn event(
        state: &mut Self,
        proxy: &wl_registry::WlRegistry,
        event: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        match event {
            wl_registry::Event::Global {
                name,
                interface,
                version,
            } => state.global(proxy, qh, name, &interface, version),
            wl_registry::Event::GlobalRemove { name } => {
                if let Some(output) = state.outputs.remove(&name) {
                    output.release();
                }
                if let Some(seat) = state.seats.remove(&name) {
                    if seat.version() >= 5 {
                        seat.release();
                    }
                    if state.seat_id == Some(name) {
                        if let Some(cursor) = state.cursor.take() {
                            cursor.destroy();
                        }
                        if let Some(p) = state.pointer.take().filter(|p| p.version() >= 3) {
                            p.release();
                        }
                        if let Some(k) = state.keyboard.take().filter(|k| k.version() >= 3) {
                            k.release();
                        }
                        state.seat_id = state.seats.keys().next().copied();
                        if let Some((&id, seat)) = state.seats.first_key_value() {
                            // Rebind so capabilities are replayed for the new active seat.
                            let replacement = proxy.bind(id, seat.version(), qh, id);
                            if seat.version() >= 5 {
                                seat.release();
                            }
                            state.seats.insert(id, replacement);
                        }
                    }
                }
            }
            _ => {}
        }
    }
}

impl Dispatch<wl_output::WlOutput, u32> for Host {
    fn event(
        state: &mut Self,
        _: &wl_output::WlOutput,
        event: wl_output::Event,
        id: &u32,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let Some(output) = state.outputs.get_mut(id) else {
            return;
        };
        match event {
            wl_output::Event::Name { name } => output.name = name,
            wl_output::Event::Geometry { transform, .. } => {
                output.transform = transform.into_result().ok()
            }
            wl_output::Event::Mode {
                flags: WEnum::Value(flags),
                width,
                height,
                ..
            } if flags.contains(wl_output::Mode::Current) && width > 0 && height > 0 => {
                output.mode = [width as u32, height as u32]
            }
            wl_output::Event::Scale { factor } => {
                output.scale = factor.clamp(1, 8) as u32;
                state.dirty = true;
            }
            _ => {}
        }
    }
}

impl Dispatch<zxdg_output_v1::ZxdgOutputV1, u32> for Host {
    fn event(
        state: &mut Self,
        _: &zxdg_output_v1::ZxdgOutputV1,
        event: zxdg_output_v1::Event,
        id: &u32,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let Some(output) = state.outputs.get_mut(id) else {
            return;
        };
        match event {
            zxdg_output_v1::Event::Name { name } => output.name = name,
            zxdg_output_v1::Event::LogicalSize { width, height } if width > 0 && height > 0 => {
                output.logical = Some([width as u32, height as u32])
            }
            _ => {}
        }
    }
}

impl Dispatch<wl_surface::WlSurface, u64> for Host {
    fn event(
        state: &mut Self,
        _: &wl_surface::WlSurface,
        event: wl_surface::Event,
        token: &u64,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let Some(window) = state.window.as_mut().filter(|w| w.token == *token) else {
            return;
        };
        if let wl_surface::Event::PreferredBufferScale { factor } = event {
            window.preferred_integer = Some(factor.clamp(1, 8) as u32);
            state.dirty = true;
        }
    }
}

impl Dispatch<wp_fractional_scale_v1::WpFractionalScaleV1, u64> for Host {
    fn event(
        state: &mut Self,
        _: &wp_fractional_scale_v1::WpFractionalScaleV1,
        event: wp_fractional_scale_v1::Event,
        token: &u64,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let Some(window) = state.window.as_mut().filter(|w| w.token == *token) else {
            return;
        };
        if let wp_fractional_scale_v1::Event::PreferredScale { scale } = event {
            window.preferred_fractional = Some(scale.clamp(60, 960));
            state.dirty = true;
        }
    }
}

impl Dispatch<layer::ZwlrLayerSurfaceV1, u64> for Host {
    fn event(
        state: &mut Self,
        proxy: &layer::ZwlrLayerSurfaceV1,
        event: layer::Event,
        token: &u64,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let Some(window) = state.window.as_mut().filter(|w| w.token == *token) else {
            return;
        };
        match event {
            layer::Event::Configure {
                serial,
                width,
                height,
            } => {
                proxy.ack_configure(serial);
                window.configured = Some([
                    if width == 0 {
                        window.wanted[0]
                    } else {
                        width.min(window.wanted[0])
                    },
                    if height == 0 {
                        window.wanted[1]
                    } else {
                        height.min(window.wanted[1])
                    },
                ]);
                state.dirty = true;
            }
            layer::Event::Closed => window.closed = Some(Instant::now()),
            _ => {}
        }
    }
}

impl Dispatch<wl_callback::WlCallback, u64> for Host {
    fn event(
        state: &mut Self,
        _: &wl_callback::WlCallback,
        _: wl_callback::Event,
        token: &u64,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let Some(window) = state.window.as_mut().filter(|w| w.token == *token) {
            window.awaiting_frame = false;
        }
    }
}

impl Dispatch<wl_seat::WlSeat, u32> for Host {
    fn event(
        state: &mut Self,
        proxy: &wl_seat::WlSeat,
        event: wl_seat::Event,
        id: &u32,
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        if state.seat_id != Some(*id) || state.seats.get(id) != Some(proxy) {
            return;
        }
        let wl_seat::Event::Capabilities {
            capabilities: WEnum::Value(caps),
        } = event
        else {
            return;
        };
        if caps.contains(wl_seat::Capability::Pointer) {
            if state.pointer.is_none() {
                let pointer = proxy.get_pointer(qh, ());
                state.cursor = state
                    .cursor_manager
                    .as_ref()
                    .map(|manager| manager.get_pointer(&pointer, qh, ()));
                state.pointer = Some(pointer);
            }
        } else {
            if let Some(cursor) = state.cursor.take() {
                cursor.destroy();
            }
            if let Some(pointer) = state.pointer.take().filter(|p| p.version() >= 3) {
                pointer.release();
            }
        }
        if caps.contains(wl_seat::Capability::Keyboard) {
            if state.keyboard.is_none() {
                state.keyboard = Some(proxy.get_keyboard(qh, ()));
            }
        } else if let Some(keyboard) = state.keyboard.take().filter(|k| k.version() >= 3) {
            keyboard.release();
        }
    }
}

impl Dispatch<wl_pointer::WlPointer, ()> for Host {
    fn event(
        state: &mut Self,
        proxy: &wl_pointer::WlPointer,
        event: wl_pointer::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if state.pointer.as_ref() != Some(proxy) {
            return;
        }
        match event {
            wl_pointer::Event::Enter {
                serial,
                surface,
                surface_x,
                surface_y,
                ..
            } if state.window.as_ref().is_some_and(|w| w.surface == surface) => {
                if let Some(cursor) = &state.cursor {
                    cursor.set_shape(serial, wp_cursor_shape_device_v1::Shape::Default);
                }
                state.move_pointer(surface_x, surface_y)
            }
            wl_pointer::Event::Motion {
                surface_x,
                surface_y,
                ..
            } => state.move_pointer(surface_x, surface_y),
            wl_pointer::Event::Leave { .. } => {
                state.last_pointer_inside = false;
                state.pressed = None;
                state.launcher_pressed = None;
                if state.launcher.is_some() {
                    return;
                }
                state.press_light.target = 0.0;
                state.light.target = 0.0;
                state.last_motion = Instant::now();
                state.dirty = true;
                if state.model.config.island.close_on_pointer_leave {
                    state.leave = Some(Instant::now() + Duration::from_millis(450));
                }
            }
            wl_pointer::Event::Button {
                button: BTN_LEFT,
                state: WEnum::Value(button_state),
                ..
            } => state.button(button_state == wl_pointer::ButtonState::Pressed),
            wl_pointer::Event::Axis {
                axis: WEnum::Value(wl_pointer::Axis::VerticalScroll),
                value,
                ..
            } => state.scroll(value as f32 * 2.0),
            _ => {}
        }
    }
}

impl Dispatch<wl_keyboard::WlKeyboard, ()> for Host {
    fn event(
        state: &mut Self,
        proxy: &wl_keyboard::WlKeyboard,
        event: wl_keyboard::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if state.keyboard.as_ref() != Some(proxy) {
            return;
        }
        match event {
            wl_keyboard::Event::Keymap {
                format: WEnum::Value(wl_keyboard::KeymapFormat::XkbV1),
                fd,
                size,
            } if size <= 4 * 1024 * 1024 => {
                let mut bytes = vec![0; size as usize];
                // The Wayland keymap FD can share an offset with another client.
                if File::from(fd).read_exact_at(&mut bytes, 0).is_ok()
                    && let Ok(description) = String::from_utf8(bytes)
                {
                    let description = description.trim_end_matches('\0');
                    let context = xkb::Context::new(xkb::CONTEXT_NO_FLAGS);
                    state.xkb = xkb::Keymap::new_from_string(
                        &context,
                        description.to_owned(),
                        xkb::KEYMAP_FORMAT_TEXT_V1,
                        xkb::KEYMAP_COMPILE_NO_FLAGS,
                    )
                    .map(|keymap| xkb::State::new(&keymap));
                }
            }
            wl_keyboard::Event::Enter { surface, .. } => {
                state.keyboard_focused = state.window.as_ref().is_some_and(|w| w.surface == surface)
            }
            wl_keyboard::Event::Leave { .. } => {
                state.keyboard_focused = false;
                state.model.focus = None;
                state.dirty = true;
            }
            wl_keyboard::Event::Modifiers {
                mods_depressed,
                mods_latched,
                mods_locked,
                group,
                ..
            } => {
                if let Some(xkb) = &mut state.xkb {
                    xkb.update_mask(mods_depressed, mods_latched, mods_locked, 0, 0, group);
                }
            }
            wl_keyboard::Event::Key {
                key,
                state: WEnum::Value(wl_keyboard::KeyState::Pressed),
                ..
            } => {
                if let Some(xkb) = &state.xkb {
                    let code = xkb::Keycode::new(key.saturating_add(8));
                    let symbol = xkb.key_get_one_sym(code);
                    let shift =
                        xkb.mod_name_is_active(xkb::MOD_NAME_SHIFT, xkb::STATE_MODS_EFFECTIVE);
                    if state.launcher.is_some() {
                        let active = |name| xkb.mod_name_is_active(name, xkb::STATE_MODS_EFFECTIVE);
                        let ctrl = active(xkb::MOD_NAME_CTRL);
                        let text =
                            if ctrl || active(xkb::MOD_NAME_ALT) || active(xkb::MOD_NAME_LOGO) {
                                String::new()
                            } else {
                                xkb.key_get_utf8(code)
                            };
                        state.launcher_key(symbol.raw(), &text, shift, ctrl);
                    } else {
                        state.key(symbol.raw(), shift);
                    }
                }
            }
            _ => {}
        }
    }
}

delegate_noop!(Host: ignore wl_compositor::WlCompositor);
delegate_noop!(Host: ignore shell::ZwlrLayerShellV1);
delegate_noop!(Host: ignore wl_region::WlRegion);
delegate_noop!(Host: ignore wp_viewport::WpViewport);
delegate_noop!(Host: ignore wp_viewporter::WpViewporter);
delegate_noop!(Host: ignore wp_fractional_scale_manager_v1::WpFractionalScaleManagerV1);
delegate_noop!(Host: ignore zxdg_output_manager_v1::ZxdgOutputManagerV1);
delegate_noop!(Host: ignore wp_cursor_shape_device_v1::WpCursorShapeDeviceV1);
delegate_noop!(Host: ignore wp_cursor_shape_manager_v1::WpCursorShapeManagerV1);
