use std::{
    io::Write,
    path::PathBuf,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, ensure};
use chrono::{DateTime, Local, NaiveDateTime, TimeZone};
use clap::ValueEnum;

use crate::{
    config::Config,
    geometry::{Motion, pixels},
    launcher::{self, Catalogue, Launcher},
    model::{
        self, Audio, Battery, Bluetooth, Device, Endpoint, Model, Network, Panel, Playback, Player,
        Status, WifiProfile,
    },
    render::{self, Backdrop, Frame, Gpu, Renderer},
    view,
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, ValueEnum)]
pub enum State {
    #[default]
    Clock,
    Media,
    MediaExpanded,
    Overview,
    Network,
    Bluetooth,
    Calendar,
}

#[derive(Clone, Copy, Debug, Default, ValueEnum)]
pub enum Scene {
    #[default]
    Dark,
    Light,
    Alpha,
}

impl From<Scene> for Backdrop {
    fn from(scene: Scene) -> Self {
        match scene {
            Scene::Dark => Self::Dark,
            Scene::Light => Self::Light,
            Scene::Alpha => Self::Transparent,
        }
    }
}

#[derive(clap::Args)]
pub struct Options {
    /// Fixture state to draw.
    #[arg(long, default_value = "clock", requires = "demo")]
    pub state: State,
    /// Synthetic scene or transparent alpha output.
    #[arg(long, default_value = "dark", requires = "demo")]
    pub scene: Scene,
    /// Wayland logical scale (0.5–4).
    #[arg(long, default_value = "1", requires = "demo")]
    pub scale: f32,
    /// Available logical output in WIDTHxHEIGHT.
    #[arg(long, default_value = "1280x720", requires = "demo", value_parser = viewport)]
    pub viewport: [u32; 2],
    /// Local time in YYYY-MM-DDTHH:MM:SS or timestamp with UTC offset.
    #[arg(long, default_value = "2026-03-20T09:41:00", requires = "demo")]
    pub time: String,
    /// Write the application's rendered PNG.
    #[arg(long, default_value = "island-demo.png", requires = "demo")]
    pub png: PathBuf,
    /// Disable optical displacement.
    #[arg(long, requires = "demo")]
    pub no_refraction: bool,
    /// Disable chromatic dispersion.
    #[arg(long, requires = "demo")]
    pub no_dispersion: bool,
    /// Disable backdrop blur mips.
    #[arg(long, requires = "demo")]
    pub no_blur: bool,
    /// Sample an opening, closing and reversal at this elapsed millisecond.
    #[arg(long, requires = "demo")]
    pub transition_ms: Option<u32>,
    /// Measure this many mixed frames after a 30-frame warmup.
    #[arg(long, requires = "demo")]
    pub benchmark: Option<u32>,
    /// Run mixed frames for at least this many seconds.
    #[arg(long, requires = "benchmark")]
    pub soak_seconds: Option<u32>,
    /// Write per-frame timings and RSS in CSV format.
    #[arg(long, requires = "benchmark")]
    pub csv: Option<PathBuf>,
}

fn viewport(value: &str) -> Result<[u32; 2], String> {
    let (width, height) = value.split_once('x').ok_or("expected WIDTHxHEIGHT")?;
    let width: u32 = width.parse().map_err(|_| "invalid viewport width")?;
    let height: u32 = height.parse().map_err(|_| "invalid viewport height")?;
    if !(96..=8192).contains(&width) || !(96..=8192).contains(&height) {
        return Err("viewport dimensions must be 96–8192 logical px".into());
    }
    Ok([width, height])
}

pub fn launcher(config: Config, options: Options, query: Option<&str>, browse: bool) -> Result<()> {
    ensure!(
        options.scale.is_finite() && (0.5..=4.0).contains(&options.scale),
        "--scale must be 0.5–4"
    );
    ensure!(
        options.benchmark.is_none() && options.transition_ms.is_none(),
        "launcher fixtures support static PNG captures"
    );
    let logical_size = launcher::surface_size(options.viewport);
    let logical = logical_size.map(|side| side as f32);
    let physical = pixels(logical_size, (options.scale * 120.0).round() as u32);
    let instance = Gpu::instance();
    let renderer = Renderer::new(
        Gpu::new(&instance, None)?,
        physical,
        render::OFFSCREEN_FORMAT,
        options.scene.into(),
    )?;
    let mut launcher = Launcher::new(Catalogue::fixture());
    if browse {
        launcher.browse();
    }
    if let Some(query) = query {
        launcher.insert(query);
    }
    let appearance = &config.appearance;
    let content = view::launcher(&mut launcher, logical, appearance.theme);
    renderer.set_content(
        1,
        &view::rasterize(&content, logical, physical, appearance)?,
    );
    let output = renderer.offscreen();
    renderer.draw(&output.view, &launcher::frame(logical, appearance));
    let mut bytes = output.read(&renderer)?;
    render::straighten_png(&mut bytes);
    image::save_buffer(
        &options.png,
        &bytes,
        physical[0],
        physical[1],
        image::ColorType::Rgba8,
    )
    .with_context(|| format!("writing {}", options.png.display()))?;
    println!(
        "Launcher fixture {}×{} → {}",
        physical[0],
        physical[1],
        options.png.display()
    );
    Ok(())
}

pub fn fixture(mut config: Config, state: State, time: DateTime<Local>) -> Model {
    let now = Instant::now();
    if state == State::Calendar {
        config.calendar.files.clear();
    }
    let mut m = Model::new(config, now, time);
    m.locale = chrono::Locale::en_US;
    m.update_time(now, time);
    let endpoint = |path: &str| Endpoint {
        owner: ":fixture".into(),
        path: path.into(),
    };
    m.network = Status::Available(Network {
        target: endpoint("/fixture/network"),
        wifi: true,
        hardware_enabled: true,
        connection: "Juniper Studio".into(),
        wifi_device: Some("/fixture/wifi".into()),
        active: Some("/fixture/active".into()),
        active_profile: Some("/fixture/juniper".into()),
        connecting: false,
        profiles: vec![
            WifiProfile {
                path: "/fixture/juniper".into(),
                name: "Juniper Studio".into(),
            },
            WifiProfile {
                path: "/fixture/guest".into(),
                name: "Workshop Guest".into(),
            },
            WifiProfile {
                path: "/fixture/travel".into(),
                name: "Travel hotspot".into(),
            },
        ],
        access_points: vec!["Courtyard".into(), "Workshop Guest".into()],
    });
    m.bluetooth = Status::Available(Bluetooth {
        target: endpoint("/fixture/bt"),
        powered: true,
        devices: vec![
            Device {
                path: "/fixture/headphones".into(),
                name: "Studio headphones".into(),
                connected: true,
            },
            Device {
                path: "/fixture/speaker".into(),
                name: "Desk speaker".into(),
                connected: false,
            },
        ],
    });
    m.audio = Status::Available(Audio {
        target: model::AudioTarget::Fixture,
        sink: "Studio headphones".into(),
        volume: 0.62,
        muted: false,
    });
    m.battery = Status::Available(Some(Battery {
        percent: 84.0,
        charging: false,
    }));
    m.agenda = Status::Available(vec![model::AgendaItem {
        date: time.date_naive() + chrono::Days::new(1),
        time: Some("10:30".into()),
        title: "Design review".into(),
    }]);
    if state != State::Clock {
        m.notify(model::Event::Players(Status::Available(vec![Player {
            name: "org.mpris.MediaPlayer2.Fixture".into(),
            target: endpoint("/org/mpris/MediaPlayer2"),
            title: "Северное сияние · Café nocturne".into(),
            artist: "Aria Vale / Студия".into(),
            artwork: None,
            playback: Playback::Playing,
            activity: now,
            paused_since: now,
            measured: now,
            position: 72_000_000,
            length: 205_000_000,
            rate: 1.0,
            track: Some("/fixture/track".into()),
            can_toggle: true,
            can_previous: true,
            can_next: true,
            can_seek: true,
        }])));
    } else {
        m.players = Status::Available(Vec::new());
    }
    m.set_panel(match state {
        State::Clock | State::Media => Panel::Closed,
        State::MediaExpanded => Panel::Media,
        State::Overview => Panel::Overview,
        State::Network => Panel::Network,
        State::Bluetooth => Panel::Bluetooth,
        State::Calendar => Panel::Calendar,
    });
    m
}

pub fn run(config: Config, options: Options) -> Result<()> {
    ensure!(
        options.scale.is_finite() && (0.5..=4.0).contains(&options.scale),
        "--scale must be 0.5–4"
    );
    if let Some(frames) = options.benchmark {
        ensure!(
            (1..=1_000_000).contains(&frames),
            "--benchmark must be 1–1000000"
        );
    }
    if let Some(ms) = options.transition_ms {
        ensure!(ms <= 1600, "--transition-ms must be 0–1600");
    }
    let time = DateTime::parse_from_rfc3339(&options.time)
        .map(|t| t.with_timezone(&Local))
        .or_else(|_| -> Result<_> {
            let time = NaiveDateTime::parse_from_str(&options.time, "%Y-%m-%dT%H:%M:%S")?;
            Local
                .from_local_datetime(&time)
                .single()
                .context("local fixture time is missing or ambiguous; use an explicit offset")
        })
        .context("invalid --time")?;
    let mut model = fixture(config, options.state, time);
    let buffer_logical = model.desired_surface(options.viewport);
    let logical = buffer_logical.map(|side| side as f32);
    let size = pixels(buffer_logical, (options.scale * 120.0).round() as u32);
    let instance = Gpu::instance();
    let gpu = Gpu::new(&instance, None)?;
    let info = gpu.adapter.get_info();
    let mut renderer = Renderer::new(gpu, size, render::OFFSCREEN_FORMAT, options.scene.into())?;
    let output = renderer.offscreen();
    let [base_w, base_h] = model.body_size(false, logical);
    let mut motion = Motion::new(base_w, base_h);
    let draw = |renderer: &Renderer, motion: &Motion, model: &Model, pointer: [f32; 4]| {
        renderer.draw(
            &output.view,
            &Frame {
                logical,
                shape: motion.shape(logical, model.config.island.notch),
                reveal: motion.reveal(),
                appearance: &model.config.appearance,
                unbacked_overview: model.panel_page() == Panel::Overview,
                pointer,
                displacement: f32::from(!options.no_refraction),
                dispersion: if options.no_dispersion { 0.0 } else { 1.15 },
                blur: if options.no_blur { 0.0 } else { 1.6 },
            },
        );
    };
    if let Some(ms) = options.transition_ms {
        if model.panel == Panel::Closed {
            model.set_panel(Panel::Overview);
        }
        model.retarget(&mut motion, logical);
        motion.advance(f64::from(ms.min(420)) / 1000.0);
        if ms > 420 {
            let original = model.panel;
            model.set_panel(Panel::Closed);
            model.retarget(&mut motion, logical);
            motion.advance(f64::from(ms.min(535) - 420) / 1000.0);
            if ms > 535 {
                model.set_panel(original);
                model.retarget(&mut motion, logical);
                motion.advance(f64::from(ms - 535) / 1000.0);
            }
        }
    } else {
        model.retarget(&mut motion, logical);
        motion.advance(2.0);
    }
    let mut views = view::build(&model, logical);
    renderer.set_content(
        0,
        &view::rasterize(&views.compact, logical, size, &model.config.appearance)?,
    );
    renderer.set_content(
        1,
        &view::rasterize(&views.panel, logical, size, &model.config.appearance)?,
    );
    draw(
        &renderer,
        &motion,
        &model,
        [logical[0] * 0.38, 17.0, 0.75, 0.0],
    );
    let mut bytes = output.read(&renderer)?;
    render::straighten_png(&mut bytes);
    image::save_buffer(
        &options.png,
        &bytes,
        size[0],
        size[1],
        image::ColorType::Rgba8,
    )
    .with_context(|| format!("writing {}", options.png.display()))?;
    println!(
        "Fixture {:?} {:?} {}×{} on {:?} {} ({}) → {}",
        options.state,
        options.scene,
        size[0],
        size[1],
        info.backend,
        info.name,
        info.driver_info,
        options.png.display()
    );

    if let Some(frames) = options.benchmark {
        let timestamped = renderer.enable_timing();
        if !timestamped {
            println!("The adapter does not expose GPU timestamp queries");
        }
        let benchmark_start = Instant::now();
        let soak = Duration::from_secs(u64::from(options.soak_seconds.unwrap_or(0)));
        let mut csv = if let Some(path) = &options.csv {
            Some(std::io::BufWriter::new(std::fs::File::create(path)?))
        } else {
            None
        };
        if let Some(out) = &mut csv {
            writeln!(
                out,
                "frame,wall_ms,update_encode_submit_ms,gpu_pass_ms,rss_kib"
            )?;
        }
        let stride = if soak.is_zero() { 1 } else { 32 };
        let capacity = ((frames + 32) as usize).clamp(8192, 65_536);
        let mut cpu = Vec::with_capacity(capacity);
        let mut wall = Vec::with_capacity(capacity);
        let mut gpu = Vec::with_capacity(capacity);
        let mut first_rss = None;
        let mut last_rss = None;
        let mut misses = 0;
        let mut content_dirty = true;
        let mut i = 0;
        while i < frames + 30 || benchmark_start.elapsed() < soak {
            let now = Instant::now();
            let phase = i % 120;
            let panel = match phase {
                0 | 54 => Some(Panel::Overview),
                48 | 100 => Some(Panel::Closed),
                76 => Some(Panel::Network),
                _ => None,
            };
            if let Some(panel) = panel {
                model.set_panel(panel);
                content_dirty = true;
            }
            if i.is_multiple_of(240) {
                model.progress_now += Duration::from_secs(1);
                content_dirty = true;
            }
            if content_dirty {
                let updated = view::build(&model, logical);
                if updated.compact != views.compact {
                    renderer.set_content(
                        0,
                        &view::rasterize(
                            &updated.compact,
                            logical,
                            size,
                            &model.config.appearance,
                        )?,
                    );
                }
                if updated.panel != views.panel {
                    renderer.set_content(
                        1,
                        &view::rasterize(&updated.panel, logical, size, &model.config.appearance)?,
                    );
                }
                views = updated;
                content_dirty = false;
            }
            model.retarget(&mut motion, logical);
            motion.advance(1.0 / 240.0);
            let xy = [logical[0] * (0.3 + phase as f32 * 0.003), 18.0, 0.6, 0.0];
            draw(&renderer, &motion, &model, xy);
            let submit = now.elapsed().as_secs_f64() * 1000.0;
            let (_pixels, gpu_pass) = output.read_timed(&renderer)?;
            let full = now.elapsed().as_secs_f64() * 1000.0;
            if i >= 30 {
                let rss = if (i - 30).is_multiple_of(120) {
                    rss()
                } else {
                    None
                };
                if first_rss.is_none() {
                    first_rss = rss;
                }
                if rss.is_some() {
                    last_rss = rss;
                }
                misses += u64::from(full > 1000.0 / 240.0);
                if (i - 30).is_multiple_of(stride) && cpu.len() < capacity {
                    cpu.push(submit);
                    wall.push(full);
                    gpu.extend(gpu_pass);
                }
                if let Some(out) = &mut csv {
                    writeln!(
                        out,
                        "{},{full:.4},{submit:.4},{},{}",
                        i - 30,
                        gpu_pass.map_or(String::new(), |n| format!("{n:.4}")),
                        rss.map_or(String::new(), |n| n.to_string())
                    )?;
                }
            }
            i += 1;
        }
        println!(
            "{} measured frames, 30 warmup; workload elapsed {:.2}s",
            i - 30,
            benchmark_start.elapsed().as_secs_f64()
        );
        println!(
            "{} timing samples; CPU update+encode+submit ms p50/p95/p99 = {:?}; readback wall ms p50/p95/p99 = {:?}",
            cpu.len(),
            percentiles(&mut cpu),
            percentiles(&mut wall)
        );
        if !gpu.is_empty() {
            println!(
                "Render pass timestamp ms p50/p95/p99 = {:?}",
                percentiles(&mut gpu)
            );
        }
        println!(
            "Readback frames >4.17ms: {misses}; RSS KiB first/last sampled: {first_rss:?}/{last_rss:?}"
        );
    }
    Ok(())
}

fn percentiles(values: &mut [f64]) -> [f64; 3] {
    values.sort_unstable_by(f64::total_cmp);
    [50, 95, 99].map(|p| values[(values.len() * p).div_ceil(100) - 1])
}

fn rss() -> Option<u32> {
    let text = std::fs::read_to_string("/proc/self/status").ok()?;
    text.lines()
        .find(|line| line.starts_with("VmRSS:"))?
        .split_whitespace()
        .nth(1)?
        .parse()
        .ok()
}
