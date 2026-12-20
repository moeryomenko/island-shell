use std::{
    cell::{Cell, RefCell},
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use dbus::{
    Message, Path,
    arg::{self, PropMap},
    blocking::{
        LocalConnection, Proxy,
        stdintf::org_freedesktop_dbus::{ObjectManager, Properties},
    },
    channel::{BusType, Channel, MatchingReceiver},
    message::{MatchRule, MessageType},
};

use super::{Input, Sink, artwork};
use crate::model::{
    Battery, Bluetooth, Command, Device, Endpoint, Event, MediaKey, Network, Playback, Player,
    Provider, Status, WifiProfile, clean_label,
};

const BUS: &str = "org.freedesktop.DBus";
const PROPS: &str = "org.freedesktop.DBus.Properties";
const OBJECTS: &str = "org.freedesktop.DBus.ObjectManager";
const MPRIS_PREFIX: &str = "org.mpris.MediaPlayer2.";
const PLAYER: &str = "org.mpris.MediaPlayer2.Player";
const PLAYER_PATH: &str = "/org/mpris/MediaPlayer2";
const NM: &str = "org.freedesktop.NetworkManager";
const NM_PATH: &str = "/org/freedesktop/NetworkManager";
const NM_DEVICE: &str = "org.freedesktop.NetworkManager.Device";
const NM_WIFI: &str = "org.freedesktop.NetworkManager.Device.Wireless";
const NM_ACTIVE: &str = "org.freedesktop.NetworkManager.Connection.Active";
const NM_AP: &str = "org.freedesktop.NetworkManager.AccessPoint";
const BLUEZ: &str = "org.bluez";
const ADAPTER: &str = "org.bluez.Adapter1";
const DEVICE: &str = "org.bluez.Device1";
const POWER: &str = "org.freedesktop.UPower";
const POWER_PATH: &str = "/org/freedesktop/UPower/devices/DisplayDevice";
const POWER_DEVICE: &str = "org.freedesktop.UPower.Device";
const LOGIND: &str = "org.freedesktop.login1.Manager";

const READ_TIMEOUT: Duration = Duration::from_millis(650);
const WRITE_TIMEOUT: Duration = Duration::from_secs(3);
const MAX_ITEMS: usize = 32;

type DBus<T> = Result<T, dbus::Error>;

pub fn run(provider: Provider, mut input: Input, sink: Sink, artwork_directories: Vec<PathBuf>) {
    let mut backoff = Duration::from_secs(1);
    loop {
        if !input.drain() {
            return;
        }
        let bus = if provider == Provider::Media {
            BusType::Session
        } else {
            BusType::System
        };
        if let Ok(mut channel) = Channel::get_private(bus) {
            channel.set_watch_enabled(true);
            let bus = LocalConnection::from(channel);
            let mut adapter = Adapter::new(&bus, provider, &artwork_directories);
            if let Ok(watch) = subscribe(&bus, provider) {
                backoff = Duration::from_secs(1);
                adapter.refresh(&sink);
                if connected(&bus, &watch, &mut adapter, &mut input, &sink) {
                    return;
                }
            }
        }
        sink.snapshot(provider, unavailable(provider));
        if input.wait(None, Some(backoff)).is_err() || !input.drain() {
            return;
        }
        while let Ok(request) = input.commands.try_recv() {
            sink.complete(
                &request,
                Err("Service unavailable. Try again when it reconnects.".into()),
            );
        }
        backoff = (backoff * 2).min(Duration::from_secs(60));
    }
}

fn connected(
    bus: &LocalConnection,
    watch: &Watch,
    adapter: &mut Adapter<'_>,
    input: &mut Input,
    sink: &Sink,
) -> bool {
    let fd = bus.channel().watch().fd;
    let mut changed_at: Option<Instant> = None;
    loop {
        let mut drained = true;
        for i in 0..128 {
            match bus.process(Duration::ZERO) {
                Ok(false) => break,
                Ok(true) => {
                    if i == 127 {
                        drained = false;
                    }
                }
                Err(_) => return false,
            }
        }
        if watch.resume.replace(false) {
            sink.send(Event::Resume);
        }
        if watch.changed.replace(false) {
            changed_at.get_or_insert_with(|| Instant::now() + Duration::from_millis(75));
        }
        if changed_at.is_some_and(|at| at <= Instant::now()) {
            adapter.refresh(sink);
            changed_at = None;
        }
        if !input.drain() {
            return true;
        }
        while let Ok(request) = input.commands.try_recv() {
            let result = adapter.command(&request.command, watch, &input.stopping);
            adapter.refresh(sink);
            sink.complete(&request, result);
        }
        if drained
            && input
                .wait(
                    Some(fd),
                    changed_at.map(|at| at.saturating_duration_since(Instant::now())),
                )
                .is_err()
        {
            return false;
        }
    }
}

fn unavailable(provider: Provider) -> Event {
    match provider {
        Provider::Media => Event::Players(Status::Unavailable),
        Provider::Network => Event::Network(Status::Unavailable),
        Provider::Bluetooth => Event::Bluetooth(Status::Unavailable),
        Provider::Power => Event::Power(Status::Unavailable),
        _ => unreachable!("only D-Bus providers use the D-Bus adapter"),
    }
}

struct Watch {
    changed: Rc<Cell<bool>>,
    resume: Rc<Cell<bool>>,
    pending: Rc<RefCell<Option<PendingCall>>>,
}

struct PendingCall {
    name: String,
    owner: String,
    replaced: bool,
}

impl Watch {
    fn call(
        &self,
        conn: &LocalConnection,
        name: &str,
        owner: &str,
        request: Message,
        stopping: &AtomicBool,
    ) -> Result<Message, String> {
        if stopping.load(Ordering::Acquire) {
            return Err("Shell is shutting down.".into());
        }
        let serial = conn
            .channel()
            .send(request)
            .map_err(|_| "Cannot send command to the service.")?;
        self.pending.replace(Some(PendingCall {
            name: name.into(),
            owner: owner.into(),
            replaced: false,
        }));
        let result = Rc::new(RefCell::new(None));
        let tokens = [MessageType::MethodReturn, MessageType::Error].map(|kind| {
            let reply = result.clone();
            let sender = owner.to_owned();
            conn.start_receive(
                MatchRule::new().with_type(kind),
                Box::new(move |message, _| {
                    if message.get_reply_serial() == Some(serial)
                        && message
                            .sender()
                            .is_some_and(|s| &*s == sender.as_str() || &*s == BUS)
                    {
                        reply.replace(Some(message));
                    }
                    true
                }),
            )
        });
        let deadline = Instant::now() + WRITE_TIMEOUT;
        let outcome = loop {
            if stopping.load(Ordering::Acquire) {
                break Err("Shell is shutting down.".into());
            }
            if self
                .pending
                .borrow()
                .as_ref()
                .is_some_and(|call| call.replaced)
            {
                break Err("Service changed while processing the request.".into());
            }
            if let Some(mut response) = result.take() {
                break match response.as_result() {
                    Ok(_) => Ok(response),
                    Err(error) => Err(message(error)),
                };
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                break Err("Service timed out. Try again.".into());
            }
            if let Err(error) = conn.process(left.min(Duration::from_millis(100))) {
                break Err(message(error));
            }
        };
        for token in tokens {
            conn.stop_receive(token);
        }
        self.pending.take();
        outcome
    }
}

fn subscribe(conn: &LocalConnection, provider: Provider) -> DBus<Watch> {
    let watch = Watch {
        changed: Rc::new(Cell::new(false)),
        resume: Rc::new(Cell::new(false)),
        pending: Rc::new(RefCell::new(None)),
    };
    let flag = watch.changed.clone();
    let pending = watch.pending.clone();
    let service = match provider {
        Provider::Media => MPRIS_PREFIX,
        Provider::Network => NM,
        Provider::Bluetooth => BLUEZ,
        Provider::Power => POWER,
        _ => unreachable!(),
    };
    let key = if provider == Provider::Media {
        "arg0namespace"
    } else {
        "arg0"
    };
    let owner_prefix = if provider == Provider::Media {
        "org.mpris.MediaPlayer2"
    } else {
        service
    };
    conn.add_match_no_cb(&format!("type='signal',sender='{BUS}',interface='{BUS}',member='NameOwnerChanged',{key}='{owner_prefix}'"))?;
    conn.start_receive(
        MatchRule::new_signal(BUS, "NameOwnerChanged"),
        Box::new(move |message, _| {
            if let (Some(name), Some(previous), _) = message.get3::<String, String, String>()
                && (name == service || (provider == Provider::Media && name.starts_with(service)))
            {
                flag.set(true);
                if let Some(call) = pending.borrow_mut().as_mut()
                    && call.name == name
                    && call.owner == previous
                {
                    call.replaced = true;
                }
            }
            true
        }),
    );
    let namespace = match provider {
        Provider::Media => PLAYER_PATH,
        Provider::Network => NM_PATH,
        Provider::Bluetooth => "/org/bluez",
        Provider::Power => "/org/freedesktop/UPower",
        _ => unreachable!(),
    };
    let sender = if provider == Provider::Media {
        String::new()
    } else {
        format!(",sender='{service}'")
    };
    conn.add_match_no_cb(&format!("type='signal',interface='{PROPS}',member='PropertiesChanged',path_namespace='{namespace}'{sender}"))?;
    let flag = watch.changed.clone();
    conn.start_receive(
        MatchRule::new_signal(PROPS, "PropertiesChanged"),
        Box::new(move |_, _| {
            flag.set(true);
            true
        }),
    );
    match provider {
        Provider::Media => {
            let flag = watch.changed.clone();
            conn.add_match(
                MatchRule::new_signal(PLAYER, "Seeked").with_path(PLAYER_PATH),
                move |_: (i64,), _, _| {
                    flag.set(true);
                    true
                },
            )?;
        }
        Provider::Bluetooth => {
            for member in ["InterfacesAdded", "InterfacesRemoved"] {
                conn.add_match_no_cb(&format!(
                    "type='signal',sender='{BLUEZ}',interface='{OBJECTS}',member='{member}'"
                ))?;
                let flag = watch.changed.clone();
                conn.start_receive(
                    MatchRule::new_signal(OBJECTS, member),
                    Box::new(move |_, _| {
                        flag.set(true);
                        true
                    }),
                );
            }
        }
        Provider::Network => {
            for (interface, members) in [
                (NM, ["DeviceAdded", "DeviceRemoved"]),
                (
                    "org.freedesktop.NetworkManager.Settings",
                    ["NewConnection", "ConnectionRemoved"],
                ),
                (NM_WIFI, ["AccessPointAdded", "AccessPointRemoved"]),
            ] {
                for member in members {
                    conn.add_match_no_cb(&format!(
                        "type='signal',sender='{NM}',interface='{interface}',member='{member}'"
                    ))?;
                    let flag = watch.changed.clone();
                    conn.start_receive(
                        MatchRule::new_signal(interface, member),
                        Box::new(move |_, _| {
                            flag.set(true);
                            true
                        }),
                    );
                }
            }
        }
        Provider::Power => {
            let flag = watch.resume.clone();
            conn.add_match(
                MatchRule::new_signal(LOGIND, "PrepareForSleep")
                    .with_sender("org.freedesktop.login1"),
                move |(sleeping,): (bool,), _, _| {
                    if !sleeping {
                        flag.set(true);
                    }
                    true
                },
            )?;
        }
        _ => {}
    }
    Ok(watch)
}

struct Adapter<'a> {
    bus: &'a LocalConnection,
    provider: Provider,
    players: BTreeMap<String, Player>,
    network: Option<Network>,
    bluetooth: Option<Bluetooth>,
    battery: Option<Battery>,
    owner: Option<String>,
    artwork_directories: &'a [PathBuf],
    covers: BTreeMap<String, Cover>,
}

struct Cover {
    uri: String,
    cover: Option<Arc<crate::model::Artwork>>,
}

impl<'a> Adapter<'a> {
    fn new(
        bus: &'a LocalConnection,
        provider: Provider,
        artwork_directories: &'a [PathBuf],
    ) -> Self {
        Self {
            bus,
            provider,
            players: BTreeMap::new(),
            network: None,
            bluetooth: None,
            battery: None,
            owner: None,
            artwork_directories,
            covers: BTreeMap::new(),
        }
    }

    fn proxy<'b>(&self, dest: &'b str, path: &'b str) -> Proxy<'b, &'a LocalConnection> {
        self.bus.with_proxy(dest, path, READ_TIMEOUT)
    }

    fn owner(&self, name: &str) -> DBus<Option<String>> {
        match self
            .proxy(BUS, "/org/freedesktop/DBus")
            .method_call(BUS, "GetNameOwner", (name,))
        {
            Ok((owner,)) => Ok(Some(owner)),
            Err(error) if error.name() == Some("org.freedesktop.DBus.Error.NameHasNoOwner") => {
                Ok(None)
            }
            Err(error) => Err(error),
        }
    }

    fn refresh(&mut self, sink: &Sink) {
        if self.provider == Provider::Media {
            let event = match self.read_players() {
                Ok(players) => Event::Players(Status::Available(players)),
                Err(e) => Event::Players(failure(e, None)),
            };
            sink.snapshot(self.provider, event);
            return;
        }
        let name = match self.provider {
            Provider::Network => NM,
            Provider::Bluetooth => BLUEZ,
            Provider::Power => POWER,
            _ => unreachable!(),
        };
        let owner = match self.owner(name) {
            Ok(value) => value,
            Err(error) => {
                let event = match self.provider {
                    Provider::Network => Event::Network(failure(error, self.network.clone())),
                    Provider::Bluetooth => Event::Bluetooth(failure(error, self.bluetooth.clone())),
                    Provider::Power => Event::Power(failure(error, self.battery.clone().map(Some))),
                    _ => unreachable!(),
                };
                sink.snapshot(self.provider, event);
                return;
            }
        };
        if self.owner != owner {
            self.owner.clone_from(&owner);
            self.network = None;
            self.bluetooth = None;
            self.battery = None;
        }
        let Some(owner) = owner else {
            sink.snapshot(self.provider, unavailable(self.provider));
            return;
        };
        let event = match self.provider {
            Provider::Network => Event::Network(match self.read_network(&owner) {
                Ok(state) => {
                    self.network = Some(state.clone());
                    Status::Available(state)
                }
                Err(error) => failure(error, self.network.clone()),
            }),
            Provider::Bluetooth => Event::Bluetooth(match self.read_bluetooth(&owner) {
                Ok(Some(state)) => {
                    self.bluetooth = Some(state.clone());
                    Status::Available(state)
                }
                Ok(None) => {
                    self.bluetooth = None;
                    Status::Unavailable
                }
                Err(error) => failure(error, self.bluetooth.clone()),
            }),
            Provider::Power => Event::Power(match self.read_power(&owner) {
                Ok(state) => {
                    self.battery = state.clone();
                    Status::Available(state)
                }
                Err(error) => failure(error, self.battery.clone().map(Some)),
            }),
            _ => unreachable!(),
        };
        match self.owner(name) {
            Ok(Some(current)) if current == owner => sink.snapshot(self.provider, event),
            _ => sink.snapshot(self.provider, unavailable(self.provider)),
        }
    }

    fn read_players(&mut self) -> DBus<Vec<Player>> {
        let (mut names,): (Vec<String>,) =
            self.proxy(BUS, "/org/freedesktop/DBus")
                .method_call(BUS, "ListNames", ())?;
        names.retain(|name| name.starts_with(MPRIS_PREFIX));
        names.sort_unstable();
        let now = Instant::now();
        let deadline = now + Duration::from_millis(850);
        let mut next = BTreeMap::new();
        for name in names.into_iter().take(MAX_ITEMS) {
            if Instant::now() >= deadline {
                break;
            }
            let Some(owner) = self.owner(&name)? else {
                continue;
            };
            let proxy = self.proxy(&owner, PLAYER_PATH);
            let Ok(properties) = proxy.get_all(PLAYER) else {
                continue;
            };
            if self.owner(&name)?.as_deref() != Some(&owner) {
                continue;
            }
            let previous = self.players.get(&name).filter(|p| p.target.owner == owner);
            let playback = match text(&properties, "PlaybackStatus") {
                Some("Playing") => Playback::Playing,
                Some("Paused") => Playback::Paused,
                _ => Playback::Stopped,
            };
            let metadata = arg::prop_cast::<PropMap>(&properties, "Metadata");
            let title = metadata
                .and_then(|m| text(m, "xesam:title"))
                .filter(|s| !s.is_empty())
                .map(clean_label)
                .unwrap_or_else(|| clean_label(name.trim_start_matches(MPRIS_PREFIX)));
            let artist = metadata
                .and_then(|m| arg::prop_cast::<Vec<String>>(m, "xesam:artist"))
                .and_then(|artists| artists.first())
                .map(|a| clean_label(a))
                .unwrap_or_default();
            let track = metadata
                .and_then(|m| text(m, "mpris:trackid"))
                .filter(|t| *t != "/org/mpris/MediaPlayer2/TrackList/NoTrack")
                .and_then(|value| Path::new(value).ok())
                .map(|value| value.to_string());
            let control = boolean(&properties, "CanControl");
            let activity = previous
                .filter(|p| p.playback == playback && p.title == title && p.track == track)
                .map_or(now, |p| p.activity);
            let paused_since = previous
                .filter(|p| p.playback == Playback::Paused && playback == Playback::Paused)
                .map_or(now, |p| p.paused_since);
            let position = integer(&properties, "Position")
                .or_else(|| proxy.get::<i64>(PLAYER, "Position").ok())
                .unwrap_or(0)
                .max(0);
            let rate = arg::prop_cast::<f64>(&properties, "Rate")
                .copied()
                .filter(|r| r.is_finite())
                .unwrap_or(1.0)
                .clamp(-8.0, 8.0);
            let artwork = if let Some(uri) = metadata
                .and_then(|m| text(m, "mpris:artUrl"))
                .filter(|uri| uri.len() <= 4096 && !self.artwork_directories.is_empty())
            {
                let cached = self.covers.entry(name.clone()).or_insert_with(|| Cover {
                    uri: String::new(),
                    cover: None,
                });
                if cached.uri != uri {
                    cached.uri = uri.into();
                    cached.cover = artwork::load(uri, self.artwork_directories);
                }
                cached.cover.clone()
            } else {
                self.covers.remove(&name);
                None
            };
            let player = Player {
                name: name.clone(),
                target: Endpoint {
                    owner,
                    path: PLAYER_PATH.into(),
                },
                title,
                artist,
                artwork,
                playback,
                activity,
                paused_since,
                measured: Instant::now(),
                position,
                length: metadata
                    .and_then(|m| integer(m, "mpris:length"))
                    .unwrap_or(0)
                    .max(0),
                rate,
                track,
                can_toggle: control
                    && boolean(
                        &properties,
                        if playback == Playback::Playing {
                            "CanPause"
                        } else {
                            "CanPlay"
                        },
                    ),
                can_previous: control && boolean(&properties, "CanGoPrevious"),
                can_next: control && boolean(&properties, "CanGoNext"),
                can_seek: control && boolean(&properties, "CanSeek"),
            };
            next.insert(name, player);
        }
        self.players = next;
        self.covers
            .retain(|name, _| self.players.contains_key(name));
        Ok(self.players.values().cloned().collect())
    }

    fn read_network(&self, owner: &str) -> DBus<Network> {
        let proxy = self.proxy(owner, NM_PATH);
        let props = proxy.get_all(NM)?;
        let wifi = boolean(&props, "WirelessEnabled");
        let hardware_enabled = boolean(&props, "WirelessHardwareEnabled");
        let (mut devices,): (Vec<Path<'static>>,) = proxy.method_call(NM, "GetDevices", ())?;
        devices.sort_unstable();
        let deadline = Instant::now() + Duration::from_millis(800);
        let mut wifi_device = None;
        let mut active = None;
        let mut active_profile = None;
        let mut connecting = false;
        let mut ssid = None;
        let mut access_points = BTreeSet::new();
        for dev in devices.iter().take(MAX_ITEMS) {
            if Instant::now() >= deadline {
                break;
            }
            let device = self.proxy(owner, dev);
            if device.get::<u32>(NM_DEVICE, "DeviceType").ok() != Some(2) {
                continue;
            }
            wifi_device = Some(dev.to_string());
            active = device
                .get::<Path<'static>>(NM_DEVICE, "ActiveConnection")
                .ok()
                .filter(|p| &**p != "/")
                .map(|p| p.to_string());
            if let Some(path) = &active
                && let Ok(properties) = self.proxy(owner, path).get_all(NM_ACTIVE)
            {
                match arg::prop_cast::<u32>(&properties, "State") {
                    Some(1) => connecting = true,
                    Some(2) => active_profile = text(&properties, "Connection").map(str::to_owned),
                    _ => {}
                }
            }
            if let Ok(point) = device.get::<Path<'static>>(NM_WIFI, "ActiveAccessPoint")
                && &*point != "/"
            {
                ssid = self.ap_name(owner, &point);
            }
            if wifi
                && let Ok((points,)) = device.method_call::<(Vec<Path<'static>>,), _, _, _>(
                    NM_WIFI,
                    "GetAccessPoints",
                    (),
                )
            {
                for point in points.iter().take(MAX_ITEMS) {
                    if Instant::now() >= deadline {
                        break;
                    }
                    if let Some(name) = self.ap_name(owner, point) {
                        access_points.insert(name);
                    }
                }
            }
            break;
        }
        let primary = text(&props, "PrimaryConnection").filter(|p| *p != "/");
        let connection = primary
            .and_then(|path| {
                let connection = self.proxy(owner, path).get_all(NM_ACTIVE).ok()?;
                if arg::prop_cast::<u32>(&connection, "State") != Some(&2) {
                    return None;
                }
                let label = text(&connection, "Id")
                    .map(clean_label)
                    .filter(|s| !s.is_empty());
                match text(&connection, "Type") {
                    Some("802-11-wireless") => ssid.clone().or(label),
                    Some("802-3-ethernet") => label
                        .map(|s| format!("Ethernet · {s}"))
                        .or(Some("Ethernet".into())),
                    Some("vpn" | "wireguard") => {
                        label.map(|s| format!("VPN · {s}")).or(Some("VPN".into()))
                    }
                    _ => label,
                }
            })
            .or(ssid.filter(|_| active_profile.is_some()))
            .unwrap_or_else(|| {
                if connecting {
                    "Connecting Wi-Fi…".into()
                } else if wifi {
                    "Disconnected".into()
                } else {
                    "Wi-Fi off".into()
                }
            });
        let mut profiles = Vec::new();
        const SETTINGS: &str = "org.freedesktop.NetworkManager.Settings";
        const SETTINGS_PATH: &str = "/org/freedesktop/NetworkManager/Settings";
        if let Ok((paths,)) = self
            .proxy(owner, SETTINGS_PATH)
            .method_call::<(Vec<Path<'static>>,), _, _, _>(SETTINGS, "ListConnections", ())
        {
            for path in paths.into_iter().take(MAX_ITEMS) {
                if Instant::now() >= deadline {
                    break;
                }
                let settings = self
                    .proxy(owner, &path)
                    .method_call::<(BTreeMap<String, PropMap>,), _, _, _>(
                        "org.freedesktop.NetworkManager.Settings.Connection",
                        "GetSettings",
                        (),
                    );
                if let Ok((map,)) = settings
                    && let Some(connection) = map.get("connection")
                    && text(connection, "type") == Some("802-11-wireless")
                    && let Some(id) = text(connection, "id")
                {
                    profiles.push(WifiProfile {
                        path: path.to_string(),
                        name: clean_label(id),
                    });
                }
            }
        }
        profiles.sort_by(|a, b| a.name.cmp(&b.name).then(a.path.cmp(&b.path)));
        Ok(Network {
            target: Endpoint {
                owner: owner.into(),
                path: NM_PATH.into(),
            },
            wifi,
            hardware_enabled,
            connection,
            wifi_device,
            active,
            active_profile,
            connecting,
            profiles,
            access_points: access_points.into_iter().collect(),
        })
    }

    fn ap_name(&self, owner: &str, path: &str) -> Option<String> {
        let bytes = self.proxy(owner, path).get::<Vec<u8>>(NM_AP, "Ssid").ok()?;
        let label = clean_label(&String::from_utf8_lossy(&bytes));
        (!label.is_empty()).then_some(label)
    }

    fn read_bluetooth(&self, owner: &str) -> DBus<Option<Bluetooth>> {
        let objects = self.proxy(owner, "/").get_managed_objects()?;
        let Some((path, adapter)) = objects
            .iter()
            .filter_map(|(path, interfaces)| interfaces.get(ADAPTER).map(|props| (path, props)))
            .min_by_key(|(path, props)| (!boolean(props, "Powered"), &***path))
        else {
            return Ok(None);
        };
        let mut devices: Vec<_> = objects
            .iter()
            .filter_map(|(device, interfaces)| {
                let props = interfaces.get(DEVICE)?;
                if text(props, "Adapter") != Some(path) || !boolean(props, "Paired") {
                    return None;
                }
                Some(Device {
                    path: device.to_string(),
                    name: clean_label(text(props, "Alias").unwrap_or("Paired device")),
                    connected: boolean(props, "Connected"),
                })
            })
            .collect();
        devices.sort_by(|a, b| {
            (!a.connected, &a.name, &a.path).cmp(&(!b.connected, &b.name, &b.path))
        });
        devices.truncate(MAX_ITEMS);
        Ok(Some(Bluetooth {
            target: Endpoint {
                owner: owner.into(),
                path: path.to_string(),
            },
            powered: boolean(adapter, "Powered"),
            devices,
        }))
    }

    fn read_power(&self, owner: &str) -> DBus<Option<Battery>> {
        let props = self.proxy(owner, POWER_PATH).get_all(POWER_DEVICE)?;
        let kind = arg::prop_cast::<u32>(&props, "Type").copied().unwrap_or(0);
        let pct = arg::prop_cast::<f64>(&props, "Percentage")
            .copied()
            .filter(|p| p.is_finite());
        Ok(pct
            .filter(|_| matches!(kind, 2 | 3) && boolean(&props, "IsPresent"))
            .map(|percent| Battery {
                percent: percent.clamp(0.0, 100.0),
                charging: matches!(arg::prop_cast::<u32>(&props, "State"), Some(1 | 5)),
            }))
    }

    fn command(&self, cmd: &Command, watch: &Watch, stopping: &AtomicBool) -> Result<(), String> {
        use Command::*;
        let (name, endpoint) = match cmd {
            Media(target, _) | Seek(target, ..) => {
                let player = self
                    .players
                    .values()
                    .find(|p| p.target == *target)
                    .ok_or("Player changed. Try again.")?;
                (&*player.name, target)
            }
            Wifi(target, _) | Scan(target, _) | Activate(target, ..) | Disconnect(target, _) => {
                (NM, target)
            }
            Bluetooth(target, _) | Device(target, ..) => (BLUEZ, target),
            _ => return Err("Command does not belong to this service.".into()),
        };
        if self.owner(name).map_err(message)?.as_deref() != Some(&endpoint.owner) {
            return Err("Service changed. Try again after it reconnects.".into());
        }
        let make = |path: &str, interface: &str, method: &str| {
            Message::new_method_call(endpoint.owner.as_str(), path, interface, method)
                .map_err(|_| "Invalid service command. Try again.")
        };
        let request =
            match cmd {
                Media(_, key) => make(
                    &endpoint.path,
                    PLAYER,
                    match key {
                        MediaKey::PlayPause => "PlayPause",
                        MediaKey::Previous => "Previous",
                        MediaKey::Next => "Next",
                    },
                )?,
                Seek(_, track, position) => make(&endpoint.path, PLAYER, "SetPosition")?
                    .append2(object_path(track)?, *position),
                Wifi(_, enabled) => make(&endpoint.path, PROPS, "Set")?.append3(
                    NM,
                    "WirelessEnabled",
                    arg::Variant(*enabled),
                ),
                Scan(_, device) => make(device, NM_WIFI, "RequestScan")?.append1(PropMap::new()),
                Activate(_, profile, device) => make(&endpoint.path, NM, "ActivateConnection")?
                    .append3(
                        object_path(profile)?,
                        object_path(device)?,
                        object_path("/")?,
                    ),
                Disconnect(_, connection) => make(&endpoint.path, NM, "DeactivateConnection")?
                    .append1(object_path(connection)?),
                Bluetooth(_, enabled) => make(&endpoint.path, PROPS, "Set")?.append3(
                    ADAPTER,
                    "Powered",
                    arg::Variant(*enabled),
                ),
                Device(_, path, enabled) => {
                    let p = self.proxy(&endpoint.owner, path);
                    if !p.get::<bool>(DEVICE, "Paired").map_err(message)?
                        || p.get::<Path<'static>>(DEVICE, "Adapter")
                            .map_err(message)?
                            .to_string()
                            != endpoint.path
                    {
                        return Err("Device is no longer paired with this adapter.".into());
                    }
                    make(
                        path,
                        DEVICE,
                        if *enabled { "Connect" } else { "Disconnect" },
                    )?
                }
                _ => unreachable!(),
            };
        let response = watch.call(self.bus, name, &endpoint.owner, request, stopping)?;
        if matches!(cmd, Activate(..)) {
            response
                .read1::<Path<'static>>()
                .map_err(|_| "Network service returned an invalid activation reply.")?;
        }
        if self.owner(name).map_err(message)?.as_deref() != Some(&endpoint.owner) {
            return Err("Service changed while processing the request.".into());
        }
        Ok(())
    }
}

fn object_path(path: &str) -> Result<Path<'_>, String> {
    Path::new(path).map_err(|_| "Invalid service object. Refresh and retry.".into())
}

fn failure<T>(error: dbus::Error, previous: Option<T>) -> Status<T> {
    Status::Error {
        message: message(error),
        previous,
    }
}

fn message(error: dbus::Error) -> String {
    let name = error.name().unwrap_or("");
    if [
        "AccessDenied",
        "NotAuthorized",
        "PermissionDenied",
        "AuthFailed",
        "NotPermitted",
    ]
    .iter()
    .any(|suffix| name.ends_with(suffix))
    {
        "Permission denied by the system service."
    } else if name.ends_with("NoReply") || name.ends_with("Timeout") {
        "Service timed out. Try again."
    } else if name.ends_with("NoSecrets") || name.ends_with("SecretsRequired") {
        "Credentials required. Use the system network manager."
    } else if name.ends_with("UnknownObject") || name.ends_with("NameHasNoOwner") {
        "Service object disappeared. Refresh and retry."
    } else {
        "Service could not complete the request. Try again."
    }
    .into()
}

fn text<'a>(map: &'a PropMap, field: &str) -> Option<&'a str> {
    map.get(field)?.0.as_str()
}

fn boolean(map: &PropMap, field: &str) -> bool {
    arg::prop_cast::<bool>(map, field).copied().unwrap_or(false)
}

fn integer(map: &PropMap, field: &str) -> Option<i64> {
    map.get(field)?.0.as_i64()
}

#[cfg(test)]
mod tests;
