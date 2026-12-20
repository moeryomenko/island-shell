use std::{
    collections::BTreeMap,
    time::{Duration, Instant},
};

use chrono::format::{Fixed, Item, Numeric, StrftimeItems};
use chrono::{DateTime, Datelike, FixedOffset, Locale, NaiveDate, TimeZone, Timelike};

use crate::{
    config::{Config, Theme},
    geometry::{Motion, PADDING},
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Panel {
    #[default]
    Closed,
    Overview,
    Media,
    Network,
    Bluetooth,
    Calendar,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Provider {
    Media,
    Network,
    Bluetooth,
    Audio,
    Power,
    Calendar,
}

#[derive(Clone, Debug)]
pub enum Status<T> {
    Loading,
    Unavailable,
    Available(T),
    Error {
        message: String,
        previous: Option<T>,
    },
}

impl<T> Status<T> {
    pub fn value(&self) -> Option<&T> {
        match self {
            Self::Available(value) => Some(value),
            Self::Error { previous, .. } => previous.as_ref(),
            _ => None,
        }
    }

    pub fn available(&self) -> Option<&T> {
        match self {
            Self::Available(value) => Some(value),
            _ => None,
        }
    }

    pub fn label(&self) -> &str {
        match self {
            Self::Loading => "Loading…",
            Self::Unavailable => "Unavailable",
            Self::Error { message, .. } => message,
            Self::Available(_) => "",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Endpoint {
    pub owner: String,
    pub path: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Playback {
    Playing,
    Paused,
    Stopped,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Artwork {
    pub width: u32,
    pub height: u32,
    pub argb: Vec<u8>,
}

#[derive(Clone, Debug)]
pub struct Player {
    pub name: String,
    pub target: Endpoint,
    pub title: String,
    pub artist: String,
    pub artwork: Option<std::sync::Arc<Artwork>>,
    pub playback: Playback,
    pub activity: Instant,
    pub paused_since: Instant,
    pub measured: Instant,
    pub position: i64,
    pub length: i64,
    pub rate: f64,
    pub track: Option<String>,
    pub can_toggle: bool,
    pub can_previous: bool,
    pub can_next: bool,
    pub can_seek: bool,
}

impl Player {
    pub fn progress(&self, now: Instant) -> f64 {
        let elapsed = if self.playback == Playback::Playing {
            now.saturating_duration_since(self.measured).as_secs_f64() * self.rate * 1_000_000.0
        } else {
            0.0
        };
        ((self.position as f64 + elapsed) / self.length.max(1) as f64).clamp(0.0, 1.0)
    }
}

#[derive(Clone, Debug)]
pub struct WifiProfile {
    pub path: String,
    pub name: String,
}

#[derive(Clone, Debug)]
pub struct Network {
    pub target: Endpoint,
    pub wifi: bool,
    pub hardware_enabled: bool,
    pub connection: String,
    pub wifi_device: Option<String>,
    pub active: Option<String>,
    pub active_profile: Option<String>,
    pub connecting: bool,
    pub profiles: Vec<WifiProfile>,
    pub access_points: Vec<String>,
}

#[derive(Clone, Debug)]
pub struct Device {
    pub path: String,
    pub name: String,
    pub connected: bool,
}

#[derive(Clone, Debug)]
pub struct Bluetooth {
    pub target: Endpoint,
    pub powered: bool,
    pub devices: Vec<Device>,
}

#[derive(Clone, Debug)]
pub struct Audio {
    pub target: AudioTarget,
    pub sink: String,
    pub volume: f64,
    pub muted: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AudioTarget {
    Pulse(String),
    WirePlumber(u32),
    Fixture,
}

#[derive(Clone, Debug)]
pub struct Battery {
    pub percent: f64,
    pub charging: bool,
}

#[derive(Clone, Debug)]
pub struct AgendaItem {
    pub date: NaiveDate,
    pub time: Option<String>,
    pub title: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MediaKey {
    Previous,
    PlayPause,
    Next,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Command {
    Media(Endpoint, MediaKey),
    Seek(Endpoint, String, i64),
    Wifi(Endpoint, bool),
    Scan(Endpoint, String),
    Activate(Endpoint, String, String),
    Disconnect(Endpoint, String),
    Bluetooth(Endpoint, bool),
    Device(Endpoint, String, bool),
    Volume(AudioTarget, f64),
    Mute(AudioTarget, bool),
    Agenda(NaiveDate),
}

impl Command {
    pub fn provider(&self) -> Provider {
        match self {
            Self::Media(..) | Self::Seek(..) => Provider::Media,
            Self::Wifi(..) | Self::Scan(..) | Self::Activate(..) | Self::Disconnect(..) => {
                Provider::Network
            }
            Self::Bluetooth(..) | Self::Device(..) => Provider::Bluetooth,
            Self::Volume(..) | Self::Mute(..) => Provider::Audio,
            Self::Agenda(_) => Provider::Calendar,
        }
    }

    fn owner(&self) -> Option<&str> {
        match self {
            Self::Media(target, _)
            | Self::Seek(target, ..)
            | Self::Wifi(target, _)
            | Self::Scan(target, _)
            | Self::Activate(target, ..)
            | Self::Disconnect(target, _)
            | Self::Bluetooth(target, _)
            | Self::Device(target, ..) => Some(&target.owner),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Request {
    pub id: u64,
    pub command: Command,
}

pub enum Event {
    Players(Status<Vec<Player>>),
    Network(Status<Network>),
    Bluetooth(Status<Bluetooth>),
    Audio(Status<Audio>),
    Power(Status<Option<Battery>>),
    Calendar(NaiveDate, Status<Vec<AgendaItem>>),
    Completion(u64, Provider, Result<(), String>),
    Resume,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    Toggle,
    Open(Panel),
    Month(i32),
    Media(MediaKey),
    Seek,
    Wifi,
    Scan,
    Activate(String),
    Disconnect,
    Bluetooth,
    Device(String),
    Volume,
    Mute,
}

pub struct Model {
    pub config: Config,
    pub now: Instant,
    pub progress_now: Instant,
    pub wall: DateTime<FixedOffset>,
    pub time: String,
    pub date: String,
    pub full_date: String,
    pub fixture_banner: bool,
    pub locale: Locale,
    pub panel: Panel,
    pub last_panel: Panel,
    pub month: NaiveDate,
    pub scroll: f32,
    pub focus: Option<Action>,
    pub players: Status<Vec<Player>>,
    pub network: Status<Network>,
    pub bluetooth: Status<Bluetooth>,
    pub audio: Status<Audio>,
    pub battery: Status<Option<Battery>>,
    pub agenda: Status<Vec<AgendaItem>>,
    active: Option<String>,
    pending: BTreeMap<Provider, Request>,
    pub errors: BTreeMap<Provider, String>,
    serial: u64,
    next_volume: Option<(AudioTarget, f64)>,
    scan_after: Option<Instant>,
}

impl Model {
    pub fn new(config: Config, now: Instant, wall: DateTime<impl TimeZone>) -> Self {
        let wall = wall.fixed_offset();
        let locale = ["LC_ALL", "LC_TIME", "LANG"]
            .into_iter()
            .filter_map(|key| std::env::var(key).ok())
            .find(|value| !value.is_empty())
            .and_then(|value| {
                value
                    .split(['.', '@'])
                    .next()
                    .and_then(|name| Locale::try_from(name).ok())
            })
            .unwrap_or(Locale::en_US);
        let date = wall.date_naive();
        let mut model = Self {
            config,
            now,
            progress_now: now,
            wall,
            time: String::new(),
            date: String::new(),
            full_date: String::new(),
            fixture_banner: false,
            locale,
            panel: Panel::Closed,
            last_panel: Panel::Overview,
            month: date.with_day(1).unwrap(),
            scroll: 0.0,
            focus: None,
            players: Status::Loading,
            network: Status::Loading,
            bluetooth: Status::Loading,
            audio: Status::Loading,
            battery: Status::Loading,
            agenda: Status::Loading,
            active: None,
            pending: BTreeMap::new(),
            errors: BTreeMap::new(),
            serial: 0,
            next_volume: None,
            scan_after: None,
        };
        model.update_time(now, wall);
        model
    }

    pub fn update_time(&mut self, now: Instant, wall: DateTime<impl TimeZone>) -> bool {
        let wall = wall.fixed_offset();
        let prior_month = self.wall.date_naive().with_day(1).unwrap();
        let new_month = wall.date_naive().with_day(1).unwrap();
        if self.month == prior_month && new_month != prior_month {
            self.month = new_month;
        }
        self.wall = wall;
        self.now = now;
        self.progress_now = now;
        let clock = &self.config.clock;
        let time = wall
            .format_localized(&clock.format, self.locale)
            .to_string();
        let date = wall
            .format_localized(&clock.date_format, self.locale)
            .to_string();
        let full_date = wall
            .format_localized(&clock.full_date_format, self.locale)
            .to_string();
        let dirty = self.time != time || self.date != date || self.full_date != full_date;
        self.time = time;
        self.date = date;
        self.full_date = full_date;
        self.refresh_selection() || dirty
    }

    pub fn deadline(&self) -> Duration {
        let clock = &self.config.clock;
        let seconds = [&clock.format, &clock.date_format, &clock.full_date_format]
            .into_iter()
            .flat_map(|format| StrftimeItems::new_with_locale(format, self.locale))
            .any(|item| {
                matches!(
                    item,
                    Item::Numeric(
                        Numeric::Second | Numeric::Nanosecond | Numeric::Timestamp,
                        _
                    ) | Item::Fixed(
                        Fixed::RFC2822
                            | Fixed::RFC3339
                            | Fixed::Nanosecond
                            | Fixed::Nanosecond3
                            | Fixed::Nanosecond6
                            | Fixed::Nanosecond9
                            | Fixed::Internal(_)
                    )
                )
            });
        let until_clock = Duration::from_secs(if seconds {
            1
        } else {
            u64::from(60 - self.wall.second())
        })
        .saturating_sub(Duration::from_nanos(u64::from(self.wall.nanosecond())));
        let until_player_expiry = self
            .player()
            .filter(|p| p.playback == Playback::Paused)
            .map(|p| (p.paused_since + self.grace()).saturating_duration_since(self.now))
            .unwrap_or(until_clock);
        let until_progress = if self.tracks_progress() {
            Duration::from_secs(1)
        } else {
            until_clock
        };
        until_clock
            .min(until_player_expiry)
            .min(until_progress)
            .max(Duration::from_millis(1))
    }

    fn grace(&self) -> Duration {
        Duration::from_secs(self.config.media.paused_grace_seconds)
    }

    pub fn tracks_progress(&self) -> bool {
        matches!(self.panel, Panel::Overview | Panel::Media)
            && self
                .panel_player()
                .is_some_and(|p| p.playback == Playback::Playing && p.length > 0)
    }

    fn refresh_selection(&mut self) -> bool {
        let next = self.select_player(true).map(|p| p.name.clone());
        if self.active == next {
            return false;
        }
        self.active = next;
        true
    }

    fn select_player(&self, compact: bool) -> Option<&Player> {
        let preferences = &self.config.media.preferred_players;
        self.players
            .available()?
            .iter()
            .filter(|p| {
                !compact
                    || p.playback == Playback::Playing
                    || (p.playback == Playback::Paused
                        && self.now.saturating_duration_since(p.paused_since) < self.grace())
            })
            .min_by_key(|p| {
                (
                    p.playback,
                    preferences
                        .iter()
                        .position(|name| p.name == *name)
                        .unwrap_or(usize::MAX),
                    std::cmp::Reverse(p.activity),
                    p.name.as_str(),
                )
            })
    }

    pub fn player(&self) -> Option<&Player> {
        let selected = self.active.as_deref()?;
        self.players
            .available()?
            .iter()
            .find(|p| p.name == selected)
    }

    pub fn panel_player(&self) -> Option<&Player> {
        self.player().or_else(|| self.select_player(false))
    }

    fn control_player(&self) -> Option<&Player> {
        if self.panel == Panel::Closed {
            self.player()
        } else {
            self.panel_player()
        }
    }

    pub fn pending(&self, provider: Provider) -> bool {
        self.pending.contains_key(&provider)
    }

    pub fn notify(&mut self, event: Event) -> Option<Request> {
        match event {
            Event::Players(value) => {
                self.players = value;
                self.refresh_selection();
            }
            Event::Network(value) => self.network = value,
            Event::Bluetooth(value) => self.bluetooth = value,
            Event::Audio(value) => self.audio = value,
            Event::Power(value) => self.battery = value,
            Event::Calendar(month, value) if month == self.month => self.agenda = value,
            Event::Calendar(..) | Event::Resume => {}
            Event::Completion(id, provider, result) => {
                let pending = self
                    .pending
                    .get(&provider)
                    .filter(|pending| pending.id == id)?;
                let current = pending.command.owner().is_none_or(|owner| match provider {
                    Provider::Media => self
                        .players
                        .value()
                        .is_some_and(|players| players.iter().any(|p| p.target.owner == owner)),
                    Provider::Network => self
                        .network
                        .value()
                        .is_some_and(|n| n.target.owner == owner),
                    Provider::Bluetooth => self
                        .bluetooth
                        .value()
                        .is_some_and(|b| b.target.owner == owner),
                    _ => true,
                }) && match &pending.command {
                    Command::Volume(target, _) | Command::Mute(target, _) => self
                        .audio
                        .value()
                        .is_some_and(|audio| &audio.target == target),
                    _ => true,
                };
                self.pending.remove(&provider);
                if !current {
                    return if provider == Provider::Audio {
                        self.send_next_volume()
                    } else {
                        None
                    };
                }
                match result {
                    Ok(()) if provider == Provider::Audio => return self.send_next_volume(),
                    Ok(()) => {}
                    Err(message) => {
                        if provider == Provider::Audio {
                            self.next_volume = None;
                        }
                        self.errors.insert(provider, message);
                    }
                }
            }
        }
        None
    }

    pub fn set_panel(&mut self, panel: Panel) {
        self.panel = panel;
        if panel != Panel::Closed {
            self.last_panel = panel;
        }
        self.scroll = 0.0;
        self.focus = None;
    }

    pub fn act(&mut self, action: Action, fraction: f64) -> Option<Request> {
        let command = match action {
            Action::Toggle => {
                self.set_panel(if self.panel == Panel::Closed {
                    if self.config.appearance.theme == Theme::Black && self.player().is_some() {
                        Panel::Media
                    } else {
                        Panel::Overview
                    }
                } else {
                    Panel::Closed
                });
                return None;
            }
            Action::Open(panel) => {
                self.set_panel(panel);
                return None;
            }
            Action::Month(delta) => {
                let months = chrono::Months::new(delta.unsigned_abs());
                self.month = if delta < 0 {
                    self.month.checked_sub_months(months)
                } else {
                    self.month.checked_add_months(months)
                }?;
                self.agenda = Status::Loading;
                self.errors.remove(&Provider::Calendar);
                return Some(self.next_request(Command::Agenda(self.month)));
            }
            Action::Media(key) => {
                let player = self.control_player()?;
                let allowed = match key {
                    MediaKey::Previous => player.can_previous,
                    MediaKey::Next => player.can_next,
                    MediaKey::PlayPause => player.can_toggle,
                };
                if !allowed {
                    return None;
                }
                Command::Media(player.target.clone(), key)
            }
            Action::Seek => {
                let player = self
                    .control_player()
                    .filter(|p| p.can_seek && p.length > 0)?;
                Command::Seek(
                    player.target.clone(),
                    player.track.clone()?,
                    (player.length as f64 * fraction.clamp(0.0, 1.0)) as i64,
                )
            }
            Action::Wifi => {
                let network = self.network.available().filter(|n| n.hardware_enabled)?;
                Command::Wifi(network.target.clone(), !network.wifi)
            }
            Action::Scan => {
                if self.scan_after.is_some_and(|deadline| self.now < deadline)
                    || self.pending(Provider::Network)
                {
                    return None;
                }
                let network = self.network.available().filter(|n| n.wifi)?;
                let command = Command::Scan(network.target.clone(), network.wifi_device.clone()?);
                self.scan_after = Some(self.now + Duration::from_secs(15));
                command
            }
            Action::Activate(path) => {
                let network = self.network.available().filter(|n| {
                    n.wifi
                        && !n.connecting
                        && n.active_profile.as_ref() != Some(&path)
                        && n.profiles.iter().any(|p| p.path == path)
                })?;
                Command::Activate(network.target.clone(), path, network.wifi_device.clone()?)
            }
            Action::Disconnect => {
                let network = self.network.available()?;
                Command::Disconnect(network.target.clone(), network.active.clone()?)
            }
            Action::Bluetooth => {
                let bt = self.bluetooth.available()?;
                Command::Bluetooth(bt.target.clone(), !bt.powered)
            }
            Action::Device(path) => {
                let bt = self.bluetooth.available().filter(|b| b.powered)?;
                let device = bt.devices.iter().find(|d| d.path == path)?;
                Command::Device(bt.target.clone(), path, !device.connected)
            }
            Action::Volume => {
                let target = self.audio.available()?.target.clone();
                let volume = fraction.clamp(0.0, 1.0) * self.config.audio.max_volume;
                if self.pending(Provider::Audio) {
                    self.next_volume = Some((target, volume));
                    return None;
                }
                Command::Volume(target, volume)
            }
            Action::Mute => {
                let audio = self.audio.available()?;
                Command::Mute(audio.target.clone(), !audio.muted)
            }
        };
        self.request(command)
    }

    fn send_next_volume(&mut self) -> Option<Request> {
        let (target, volume) = self.next_volume.take()?;
        if self
            .audio
            .available()
            .is_some_and(|audio| audio.target == target)
        {
            self.request(Command::Volume(target, volume))
        } else {
            None
        }
    }

    fn next_request(&mut self, command: Command) -> Request {
        self.serial += 1;
        Request {
            id: self.serial,
            command,
        }
    }

    fn request(&mut self, command: Command) -> Option<Request> {
        let provider = command.provider();
        if self.pending(provider) {
            return None;
        }
        let request = self.next_request(command);
        self.errors.remove(&provider);
        self.pending.insert(provider, request.clone());
        Some(request)
    }

    pub fn desired_surface(&self, monitor: [u32; 2]) -> [u32; 2] {
        let c = &self.config.island;
        let pad = (PADDING * 2.0) as u32;
        let available_width = monitor[0].saturating_sub(12);
        let available_height = monitor[1].saturating_sub(c.body_top_margin() + 12);
        [
            (c.panel_width.max(c.media_width).max(c.clock_width) + pad + 4)
                .min(available_width)
                .max(1),
            (c.panel_max_height.max(c.media_height).max(c.clock_height) + pad + 4)
                .min(available_height)
                .max(1),
        ]
    }

    pub fn panel_page(&self) -> Panel {
        if self.panel == Panel::Closed {
            self.last_panel
        } else {
            self.panel
        }
    }

    pub fn body_size(&self, open: bool, logical: [f32; 2]) -> [f32; 2] {
        let c = &self.config.island;
        let (w, h) = if open {
            if self.panel_page() == Panel::Media {
                (c.panel_width.min(320), c.panel_max_height.min(164))
            } else {
                (c.panel_width, c.panel_max_height)
            }
        } else if self.player().is_some() {
            (c.media_width, c.media_height)
        } else {
            (c.clock_width, c.clock_height)
        };
        [
            (w as f32).min((logical[0] - PADDING * 2.0).max(1.0)),
            (h as f32).min((logical[1] - PADDING * 2.0).max(1.0)),
        ]
    }

    pub fn retarget(&self, motion: &mut Motion, logical: [f32; 2]) {
        let open = self.panel != Panel::Closed;
        let [w, h] = self.body_size(open, logical);
        motion.target(w, h, open, self.config.appearance.reduced_motion);
    }

    pub fn exclusive_zone(&self, logical: [f32; 2]) -> i32 {
        if self.config.island.reserve_compact {
            // Layer-shell adds the top margin; compensate for the offscreen optical padding.
            (self.body_size(false, logical)[1] + PADDING).ceil() as i32
        } else {
            self.config.island.exclusive_zone as i32
        }
    }
}

pub fn clean_label(value: &str) -> String {
    use unicode_segmentation::UnicodeSegmentation;
    value[..value.floor_char_boundary(2048)]
        .graphemes(true)
        .take(180)
        .flat_map(str::chars)
        .filter(|c| {
            !c.is_control() && !matches!(*c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::demo::{self, State};
    use chrono::Utc;

    #[test]
    fn compact_reservation_tracks_player_without_growing_with_panel() {
        let mut config = Config::default();
        config.island.notch = true;
        config.island.reserve_compact = true;
        config.island.clock_height = 32;
        config.island.media_height = 44;
        let logical = [468.0, 572.0];
        let clock = demo::fixture(config.clone(), State::Clock, local_fixture_date());
        let mut media = demo::fixture(config, State::Media, local_fixture_date());
        assert_eq!(clock.exclusive_zone(logical), 44);
        assert_eq!(media.exclusive_zone(logical), 56);
        media.set_panel(Panel::Overview);
        assert_eq!(media.exclusive_zone(logical), 56);
    }

    #[test]
    fn a01_minute_day_dst_and_resume() {
        let instant = Instant::now();
        let zone = chrono_tz::America::New_York;
        let before = zone.with_ymd_and_hms(2026, 3, 8, 1, 59, 42).unwrap();
        let mut model = Model::new(Config::default(), instant, before);
        assert_eq!(model.time, "01:59");
        assert_eq!(model.deadline(), Duration::from_secs(18));
        assert!(!model.update_time(
            instant + Duration::from_secs(1),
            before + chrono::TimeDelta::seconds(1)
        ));
        assert!(model.update_time(
            instant + Duration::from_secs(18),
            before + chrono::TimeDelta::seconds(18)
        ));
        assert_eq!(model.time, "03:00");
        let later = zone.with_ymd_and_hms(2026, 4, 1, 0, 0, 2).unwrap();
        assert!(model.update_time(instant + Duration::from_secs(75_000), later));
        assert_eq!(model.month, later.date_naive());
        assert_eq!(model.time, "00:00");
        assert_eq!(model.deadline(), Duration::from_secs(58));
        model.config.clock.format = "%H:%M:%S".into();
        assert_eq!(model.deadline(), Duration::from_secs(1));
    }

    #[test]
    fn a02_player_order_pause_grace_and_open_survives_disappearance() {
        let mut model = demo::fixture(Config::default(), State::Overview, local_fixture_date());
        let p = model.player().unwrap().clone();
        let mut second = p.clone();
        let mut first = p.clone();
        first.name = "A".into();
        second.name = "B".into();
        let playing = |items| Event::Players(Status::Available(items));
        model.notify(playing(vec![second.clone(), first.clone()]));
        assert_eq!(model.player().unwrap().name, "A");
        model.config.media.preferred_players = vec!["B".into()];
        model.notify(playing(vec![first.clone(), second.clone()]));
        assert_eq!(model.player().unwrap().name, "B");
        second.playback = Playback::Paused;
        model.notify(playing(vec![second.clone(), first]));
        assert_eq!(model.player().unwrap().name, "A");
        model.notify(playing(vec![second]));
        assert!(model.player().is_some());
        model.update_time(model.now + model.grace(), model.wall);
        assert!(model.player().is_none());
        assert_eq!(model.panel_player().unwrap().playback, Playback::Paused);
        model.notify(Event::Players(Status::Unavailable));
        assert_eq!(model.panel, Panel::Overview);
    }

    #[test]
    fn a03_navigation_and_control_intents() {
        let mut model = demo::fixture(Config::default(), State::Media, local_fixture_date());
        assert_eq!(model.panel, Panel::Closed);
        assert!(matches!(
            model
                .act(Action::Media(MediaKey::PlayPause), 0.0)
                .unwrap()
                .command,
            Command::Media(_, MediaKey::PlayPause)
        ));
        assert_eq!(model.panel, Panel::Closed);
        model.act(Action::Toggle, 0.0);
        model.act(Action::Open(Panel::Network), 0.0);
        assert_eq!(model.panel, Panel::Network);
        model.act(Action::Open(Panel::Overview), 0.0);
        model.act(Action::Toggle, 0.0);
        assert_eq!(model.panel, Panel::Closed);
        assert!(model.focus.is_none());
    }

    #[test]
    fn a09_late_duplicate_denied_and_retry() {
        let mut model = demo::fixture(Config::default(), State::Network, local_fixture_date());
        let profile = "/fixture/guest".to_string();
        let first = model.act(Action::Activate(profile.clone()), 0.0).unwrap();
        assert!(model.act(Action::Activate(profile.clone()), 0.0).is_none());
        model.notify(Event::Completion(first.id + 100, Provider::Network, Ok(())));
        assert!(model.pending(Provider::Network));
        assert_eq!(model.network.value().unwrap().connection, "Juniper Studio");
        model.notify(Event::Completion(
            first.id,
            Provider::Network,
            Err("Permission denied".into()),
        ));
        assert_eq!(model.errors[&Provider::Network], "Permission denied");
        let retry = model.act(Action::Activate(profile), 0.0).unwrap();
        assert_ne!(retry.id, first.id);
        let mut replacement = model.network.value().unwrap().clone();
        replacement.target.owner = ":new".into();
        model.notify(Event::Network(Status::Available(replacement)));
        model.notify(Event::Completion(
            retry.id,
            Provider::Network,
            Err("old owner timed out".into()),
        ));
        assert_eq!(model.panel, Panel::Network);
        assert!(!model.errors.contains_key(&Provider::Network));
        assert!(!model.pending(Provider::Network));
    }

    #[test]
    fn a10_coalesced_audio_and_typed_connectivity() {
        let mut model = demo::fixture(Config::default(), State::Overview, local_fixture_date());
        let volume = model.act(Action::Volume, 0.2).unwrap();
        assert_eq!(volume.command, Command::Volume(AudioTarget::Fixture, 0.2));
        for next in [0.3, 0.6, 0.85] {
            assert!(model.act(Action::Volume, next).is_none());
        }
        let final_volume = model
            .notify(Event::Completion(volume.id, Provider::Audio, Ok(())))
            .unwrap();
        assert_eq!(
            final_volume.command,
            Command::Volume(AudioTarget::Fixture, 0.85)
        );
        let mut replacement = model.audio.available().unwrap().clone();
        replacement.target = AudioTarget::Pulse("fixture.second".into());
        model.notify(Event::Audio(Status::Available(replacement)));
        assert!(model.act(Action::Volume, 0.35).is_none());
        let new_volume = model
            .notify(Event::Completion(
                final_volume.id,
                Provider::Audio,
                Err("old output went away".into()),
            ))
            .unwrap();
        assert_eq!(
            new_volume.command,
            Command::Volume(AudioTarget::Pulse("fixture.second".into()), 0.35)
        );
        assert!(!model.errors.contains_key(&Provider::Audio));
        assert_eq!(model.audio.value().unwrap().volume, 0.62);
        assert!(matches!(
            model.act(Action::Scan, 0.0).unwrap().command,
            Command::Scan(..)
        ));
        assert!(model.act(Action::Scan, 0.0).is_none());
        assert!(matches!(
            model
                .act(Action::Device("/fixture/headphones".into()), 0.0)
                .unwrap()
                .command,
            Command::Device(_, _, false)
        ));
        assert!(
            model
                .act(Action::Device("/fixture/unpaired".into()), 0.0)
                .is_none()
        );
        assert!(matches!(
            model.act(Action::Seek, 0.5).unwrap().command,
            Command::Seek(_, _, 102_500_000)
        ));
        model.notify(Event::Players(Status::Unavailable));
        assert!(model.act(Action::Media(MediaKey::Next), 0.0).is_none());
    }

    fn local_fixture_date() -> DateTime<chrono::Local> {
        Utc.with_ymd_and_hms(2026, 3, 20, 9, 41, 0)
            .unwrap()
            .with_timezone(&chrono::Local)
    }
}
