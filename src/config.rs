use std::{
    env, fs,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, ensure};
use chrono::format::{Item, StrftimeItems};
use serde::Deserialize;

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub island: Island,
    pub appearance: Appearance,
    pub clock: Clock,
    pub media: Media,
    pub calendar: Calendar,
    pub audio: Audio,
}

#[derive(Clone, Copy, Debug, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Layer {
    Top,
    #[default]
    Overlay,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Island {
    pub output: String,
    pub layer: Layer,
    pub top_margin: u32,
    pub notch: bool,
    pub exclusive_zone: u32,
    pub reserve_compact: bool,
    pub clock_width: u32,
    pub clock_height: u32,
    pub media_width: u32,
    pub media_height: u32,
    pub panel_width: u32,
    pub panel_max_height: u32,
    pub close_on_pointer_leave: bool,
}

impl Default for Island {
    fn default() -> Self {
        Self {
            output: "auto".into(),
            layer: Layer::Overlay,
            top_margin: 8,
            notch: false,
            exclusive_zone: 0,
            reserve_compact: false,
            clock_width: 232,
            clock_height: 44,
            media_width: 360,
            media_height: 60,
            panel_width: 440,
            panel_max_height: 544,
            close_on_pointer_leave: false,
        }
    }
}

impl Island {
    pub fn body_top_margin(&self) -> u32 {
        if self.notch { 0 } else { self.top_margin }
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Appearance {
    pub theme: Theme,
    pub font_family: String,
    pub neon_text: bool,
    pub tint_opacity: Option<f32>,
    pub bevel: f32,
    pub rim: f32,
    pub reduced_motion: bool,
    pub high_contrast: bool,
}

impl Default for Appearance {
    fn default() -> Self {
        Self {
            theme: Theme::Default,
            font_family: "sans-serif".into(),
            neon_text: false,
            tint_opacity: None,
            bevel: 8.0,
            rim: 1.0,
            reduced_motion: false,
            high_contrast: false,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Theme {
    #[default]
    Default,
    Dark,
    Black,
}

impl Appearance {
    pub fn tint_opacity(&self) -> f32 {
        self.tint_opacity.unwrap_or(match self.theme {
            Theme::Default => 0.34,
            Theme::Dark => 0.83,
            Theme::Black => 0.95,
        })
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Clock {
    pub format: String,
    pub date_format: String,
    pub full_date_format: String,
    pub week_start: WeekStart,
}

#[derive(Clone, Copy, Debug, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WeekStart {
    #[default]
    Monday,
    Sunday,
}

impl Default for Clock {
    fn default() -> Self {
        Self {
            format: "%H:%M".into(),
            date_format: "%a, %b %d".into(),
            full_date_format: "%A, %B %e".into(),
            week_start: WeekStart::Monday,
        }
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Media {
    pub paused_grace_seconds: u64,
    pub preferred_players: Vec<String>,
    pub artwork_directories: Vec<PathBuf>,
    pub fetch_remote_artwork: bool,
    pub video_thumbnail_directories: Vec<PathBuf>,
}

impl Default for Media {
    fn default() -> Self {
        Self {
            paused_grace_seconds: 20,
            preferred_players: Vec::new(),
            artwork_directories: Vec::new(),
            fetch_remote_artwork: false,
            video_thumbnail_directories: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Calendar {
    pub files: Vec<PathBuf>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Audio {
    pub max_volume: f64,
}

impl Default for Audio {
    fn default() -> Self {
        Self { max_volume: 1.0 }
    }
}

impl Config {
    pub fn load(explicit: Option<&Path>) -> Result<Self> {
        let default_path = env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .or_else(|| env::var_os("HOME").map(|p| PathBuf::from(p).join(".config")))
            .map(|p| p.join("island-shell/config.toml"));
        let Some(path) = explicit.or(default_path.as_deref()) else {
            return Ok(Self::default());
        };
        match fs::read_to_string(path) {
            Ok(source) => {
                let mut config = Self::parse(&source)
                    .with_context(|| format!("configuration {}", path.display()))?;
                let absolute_path = if path.is_absolute() {
                    path.to_owned()
                } else {
                    env::current_dir()?.join(path)
                };
                for file in config
                    .calendar
                    .files
                    .iter_mut()
                    .chain(&mut config.media.artwork_directories)
                    .chain(&mut config.media.video_thumbnail_directories)
                {
                    if file.is_relative() {
                        *file = absolute_path
                            .parent()
                            .unwrap_or_else(|| Path::new("/"))
                            .join(&*file);
                    }
                }
                Ok(config)
            }
            Err(error) if explicit.is_none() && error.kind() == std::io::ErrorKind::NotFound => {
                Ok(Self::default())
            }
            Err(error) => Err(error).with_context(|| format!("reading {}", path.display())),
        }
    }

    pub fn parse(source: &str) -> Result<Self> {
        let config: Self = toml::from_str(source)?;
        let island = &config.island;
        for (name, value, range) in [
            ("clock_width", island.clock_width, 120..=640),
            ("clock_height", island.clock_height, 32..=96),
            ("media_width", island.media_width, 180..=800),
            ("media_height", island.media_height, 32..=120),
            ("panel_width", island.panel_width, 260..=800),
            ("panel_max_height", island.panel_max_height, 240..=900),
            ("top_margin", island.top_margin, 0..=96),
            ("exclusive_zone", island.exclusive_zone, 0..=120),
        ] {
            ensure!(range.contains(&value), "island.{name} must be in {range:?}");
        }
        ensure!(
            !island.output.trim().is_empty(),
            "island.output must be auto or an output name"
        );
        let a = &config.appearance;
        ensure!(
            !a.font_family.trim().is_empty() && !a.font_family.chars().any(char::is_control),
            "appearance.font_family must be a nonempty font family name without control characters"
        );
        ensure!(
            (0.15..=0.95).contains(&a.tint_opacity()),
            "appearance.tint_opacity must be 0.15–0.95"
        );
        ensure!(
            (1.0..=16.0).contains(&a.bevel),
            "appearance.bevel must be 1–16 logical px"
        );
        ensure!(
            (0.5..=3.0).contains(&a.rim),
            "appearance.rim must be 0.5–3 logical px"
        );
        ensure!(
            (0.2..=1.5).contains(&config.audio.max_volume),
            "audio.max_volume must be 0.2–1.5"
        );
        ensure!(
            config.media.paused_grace_seconds <= 600,
            "media.paused_grace_seconds must be at most 600"
        );
        ensure!(
            config.media.artwork_directories.len() <= 8,
            "media.artwork_directories accepts at most 8 local directories"
        );
        ensure!(
            config.media.video_thumbnail_directories.len() <= 8,
            "media.video_thumbnail_directories accepts at most 8 local directories"
        );
        ensure!(
            config.calendar.files.len() <= 16,
            "calendar.files accepts at most 16 files"
        );
        for (key, format) in [
            ("format", &config.clock.format),
            ("date_format", &config.clock.date_format),
            ("full_date_format", &config.clock.full_date_format),
        ] {
            ensure!(
                !format.is_empty()
                    && format.len() <= 128
                    && !StrftimeItems::new(format).any(|item| matches!(item, Item::Error)),
                "clock.{key} must be a nonempty strftime format of at most 128 bytes"
            );
        }
        Ok(config)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn sample_and_validation() {
        Config::parse(include_str!("../config/island-shell.toml")).unwrap();
        for bad in [
            "[appearance]\nbevel = nan",
            "[appearance]\ntheme = 'unknown'",
            "[clock]\nformat = '%Q'",
            "[island]\nunknown = 1",
        ] {
            assert!(Config::parse(bad).is_err());
        }
        let dark = Config::parse("[appearance]\ntheme = 'dark'").unwrap();
        let custom = Config::parse("[appearance]\ntheme = 'dark'\ntint_opacity = 0.6").unwrap();
        assert!(dark.appearance.tint_opacity() > Config::default().appearance.tint_opacity());
        assert_eq!(custom.appearance.tint_opacity(), 0.6);
    }
}
