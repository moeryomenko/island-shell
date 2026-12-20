use super::*;
use dbus::{Message, message::MessageType};
use dbus_crossroads::Crossroads;
use std::{
    io::{BufRead, BufReader},
    process::{Child, Command as Process, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

struct Daemon(Child);

impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn fake(
    address: &str,
    name: &str,
    deny: bool,
    slow: bool,
    replace: bool,
) -> (Arc<AtomicBool>, std::thread::JoinHandle<()>) {
    let server = dbus::blocking::Connection::new_address(address).unwrap();
    server.request_name(name, true, replace, true).unwrap();
    let quit = Arc::new(AtomicBool::new(false));
    let stopped = quit.clone();
    let worker = std::thread::spawn(move || {
        let mut router = Crossroads::new();
        let iface = router.register(PLAYER, |b| {
            b.property::<String, _>("PlaybackStatus")
                .get(|_, _: &mut ()| Ok("Playing".into()));
            b.property::<i64, _>("Position").get(|_, _| Ok(12_000_000));
            b.property::<f64, _>("Rate").get(|_, _| Ok(1.0));
            for name in [
                "CanControl",
                "CanPlay",
                "CanPause",
                "CanGoPrevious",
                "CanGoNext",
                "CanSeek",
            ] {
                b.property::<bool, _>(name).get(|_, _| Ok(true));
            }
            b.property::<PropMap, _>("Metadata").get(|_, _| {
                let mut props = PropMap::new();
                props.insert(
                    "xesam:title".into(),
                    arg::Variant(Box::new("Север · Cafe\u{301}".to_string())),
                );
                props.insert(
                    "xesam:artist".into(),
                    arg::Variant(Box::new(vec!["Test artist".to_string()])),
                );
                props.insert(
                    "mpris:length".into(),
                    arg::Variant(Box::new(24_000_000_i64)),
                );
                props.insert(
                    "mpris:trackid".into(),
                    arg::Variant(Box::new(Path::new("/fake/id").unwrap())),
                );
                Ok(props)
            });
            b.method("PlayPause", (), (), move |_, _, (): ()| {
                if deny {
                    Err((
                        "org.freedesktop.DBus.Error.AccessDenied",
                        "test access denied",
                    )
                        .into())
                } else {
                    Ok(())
                }
            });
            b.method("Next", (), (), move |_, _, (): ()| {
                if slow {
                    std::thread::sleep(WRITE_TIMEOUT + Duration::from_millis(120));
                }
                Ok(())
            });
            b.method(
                "SetPosition",
                ("track", "position"),
                (),
                |_, _, (id, pos): (Path<'static>, i64)| {
                    if &*id == "/fake/id" && pos == 6_000_000_i64 {
                        Ok(())
                    } else {
                        Err(dbus::MethodErr::failed(&"bad seek"))
                    }
                },
            );
        });
        router.insert(PLAYER_PATH, &[iface], ());
        server.start_receive(
            MatchRule::new().with_type(MessageType::MethodCall),
            Box::new(move |message: Message, conn| {
                let _ = router.handle_message(message, conn);
                true
            }),
        );
        while !stopped.load(Ordering::Acquire) {
            if server.process(Duration::from_millis(30)).is_err() {
                break;
            }
        }
    });
    (quit, worker)
}

fn private_bus() -> (tempfile::TempDir, Daemon, String) {
    let directory = tempfile::tempdir().unwrap();
    let socket = directory.path().join("bus");
    let config = directory.path().join("dbus.conf");
    std::fs::write(
        &config,
        format!(
            "<busconfig><type>session</type><listen>unix:path={}</listen><auth>EXTERNAL</auth>\
         <policy context='default'><allow send_destination='*'/><allow receive_sender='*'/>\
         <allow own='*'/></policy></busconfig>",
            socket.display()
        ),
    )
    .unwrap();
    let mut daemon = Daemon(
        Process::new("dbus-daemon")
            .args([
                "--config-file",
                config.to_str().unwrap(),
                "--nofork",
                "--print-address=1",
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .expect("dbus-daemon is required for the isolated fake bus"),
    );
    let mut address = String::new();
    BufReader::new(daemon.0.stdout.take().unwrap())
        .read_line(&mut address)
        .unwrap();
    let address = address.trim().to_owned();
    assert!(address.starts_with("unix:"));
    (directory, daemon, address)
}

#[test]
#[ignore = "requires permission to bind a private Unix socket; run scripts/validate --private-bus"]
fn a09_a10_isolated_mpris_lifecycle_timeout_and_commands() {
    let (_directory, _daemon, address) = private_bus();
    let address = address.as_str();
    let name = "org.mpris.MediaPlayer2.IslandFixture";
    let client = LocalConnection::new_address(address).unwrap();
    let watch = subscribe(&client, Provider::Media).unwrap();
    let stop = AtomicBool::new(false);
    let (quit, first) = fake(address, name, true, true, false);
    let media = Media::default();
    let mut adapter = Adapter::new(&client, Provider::Media, &media, None);
    let players = adapter.read_players().unwrap();
    assert_eq!(players.len(), 1);
    assert_eq!(players[0].artist, "Test artist");
    assert_eq!(players[0].title, "Север · Cafe\u{301}");
    assert_eq!(players[0].track.as_deref(), Some("/fake/id"));
    let original = players[0].target.clone();
    assert_eq!(
        adapter
            .command(
                &Command::Media(original.clone(), MediaKey::PlayPause),
                &watch,
                &stop
            )
            .unwrap_err(),
        "Permission denied by the system service."
    );
    assert_eq!(
        adapter
            .command(
                &Command::Media(original.clone(), MediaKey::Next),
                &watch,
                &stop
            )
            .unwrap_err(),
        "Service timed out. Try again."
    );
    quit.store(true, Ordering::Release);
    first.join().unwrap();
    while client.process(Duration::ZERO).unwrap() {}
    assert!(watch.changed.replace(false));
    assert!(adapter.read_players().unwrap().is_empty());
    let (quit, replacement) = fake(address, name, false, true, false);
    let player = adapter.read_players().unwrap().pop().unwrap();
    assert_ne!(player.target.owner, original.owner);
    assert!(
        adapter
            .command(
                &Command::Media(original, MediaKey::PlayPause),
                &watch,
                &stop
            )
            .is_err()
    );
    assert!(
        adapter
            .command(
                &Command::Media(player.target.clone(), MediaKey::PlayPause),
                &watch,
                &stop
            )
            .is_ok()
    );
    assert!(
        adapter
            .command(
                &Command::Seek(player.target.clone(), player.track.unwrap(), 6_000_000),
                &watch,
                &stop
            )
            .is_ok()
    );
    let private_address = address.to_owned();
    let mover = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(120));
        fake(&private_address, name, false, false, true)
    });
    let start = Instant::now();
    assert_eq!(
        adapter
            .command(
                &Command::Media(player.target, MediaKey::Next),
                &watch,
                &stop
            )
            .unwrap_err(),
        "Service changed while processing the request."
    );
    assert!(start.elapsed() < Duration::from_secs(2));
    let (last_quit, last) = mover.join().unwrap();
    quit.store(true, Ordering::Release);
    last_quit.store(true, Ordering::Release);
    replacement.join().unwrap();
    last.join().unwrap();
}

#[test]
#[ignore = "requires permission to bind a private Unix socket; run scripts/validate --private-bus"]
fn a09_a10_isolated_network_and_bluetooth_roundtrip() {
    use std::{
        collections::HashMap,
        sync::atomic::{AtomicU8, AtomicUsize},
    };

    const WIFI_PATH: &str = "/org/freedesktop/NetworkManager/Devices/15";
    const PROFILE: &str = "/org/freedesktop/NetworkManager/Settings/14";
    const AP_PATH: &str = "/org/freedesktop/NetworkManager/AccessPoint/13";
    const ACTIVE_PATH: &str = "/org/freedesktop/NetworkManager/ActiveConnection/12";
    const BT_PATH: &str = "/org/bluez/hci0";
    const DEVICE_PATH: &str = "/org/bluez/hci0/dev_00_00_00_00_00_00";
    const NM_SETTINGS: &str = "org.freedesktop.NetworkManager.Settings";
    type Objects = HashMap<Path<'static>, HashMap<String, PropMap>>;

    struct Fixture {
        wifi: AtomicBool,
        link: AtomicU8,
        scans: AtomicUsize,
        bluetooth: AtomicBool,
        connected: AtomicBool,
    }

    fn path(value: &str) -> Path<'static> {
        Path::new(value.to_owned()).unwrap()
    }

    fn props(values: impl IntoIterator<Item = (&'static str, Box<dyn arg::RefArg>)>) -> PropMap {
        values
            .into_iter()
            .map(|(key, value)| (key.into(), arg::Variant(value)))
            .collect()
    }

    let (_directory, _daemon, address) = private_bus();
    let service = dbus::blocking::Connection::new_address(&address).unwrap();
    service.request_name(NM, false, false, true).unwrap();
    service.request_name(BLUEZ, false, false, true).unwrap();
    let data = Arc::new(Fixture {
        wifi: AtomicBool::new(true),
        link: AtomicU8::new(0),
        scans: AtomicUsize::new(0),
        bluetooth: AtomicBool::new(true),
        connected: AtomicBool::new(false),
    });
    let wire = data.clone();
    let quit = Arc::new(AtomicBool::new(false));
    let should_stop = quit.clone();
    let worker = std::thread::spawn(move || {
        let mut router = Crossroads::new();
        let net = router.register(NM, |b| {
            b.property::<bool, _>("WirelessEnabled")
                .get(|_, d: &mut Arc<Fixture>| Ok(d.wifi.load(Ordering::Acquire)))
                .set(|_, d, value| {
                    d.wifi.store(value, Ordering::Release);
                    Ok(Some(value))
                });
            b.property::<bool, _>("WirelessHardwareEnabled")
                .get(|_, _| Ok(true));
            b.property::<Path<'static>, _>("PrimaryConnection")
                .get(|_, d| {
                    Ok(path(if d.link.load(Ordering::Acquire) == 2 {
                        ACTIVE_PATH
                    } else {
                        "/"
                    }))
                });
            b.method("GetDevices", (), ("devices",), |_, _, (): ()| {
                Ok((vec![path(WIFI_PATH)],))
            });
            b.method("ActivateConnection", ("profile","device","specific"), ("active",),
                |_,d,(profile,device,specific): (Path<'static>,Path<'static>,Path<'static>)| {
                    assert_eq!((&*profile, &*device, &*specific), (PROFILE, WIFI_PATH, "/"));
                    d.link.store(1, Ordering::Release);
                    Ok((path(ACTIVE_PATH),))
                });
            b.method(
                "DeactivateConnection",
                ("active",),
                (),
                |_, d, (active,): (Path<'static>,)| {
                    assert_eq!(&*active, ACTIVE_PATH);
                    d.link.store(0, Ordering::Release);
                    Ok(())
                },
            );
        });
        let nm_device = router.register(NM_DEVICE, |b| {
            b.property::<u32, _>("DeviceType")
                .get(|_, _: &mut Arc<Fixture>| Ok(2));
            b.property::<Path<'static>, _>("ActiveConnection")
                .get(|_, d| {
                    Ok(path(if d.link.load(Ordering::Acquire) > 0 {
                        ACTIVE_PATH
                    } else {
                        "/"
                    }))
                });
        });
        let nm_wifi = router.register(NM_WIFI, |b| {
            b.property::<Path<'static>, _>("ActiveAccessPoint")
                .get(|_, d: &mut Arc<Fixture>| {
                    Ok(path(if d.link.load(Ordering::Acquire) == 2 {
                        AP_PATH
                    } else {
                        "/"
                    }))
                });
            b.method("GetAccessPoints", (), ("points",), |_, _, (): ()| {
                Ok((vec![path(AP_PATH)],))
            });
            b.method("RequestScan", ("options",), (), |_, d, (_,): (PropMap,)| {
                d.scans.fetch_add(1, Ordering::AcqRel);
                Ok(())
            });
        });
        let nm_ap = router.register(NM_AP, |b| {
            b.property::<Vec<u8>, _>("Ssid")
                .get(|_, _: &mut Arc<Fixture>| Ok(b"Fixture SSID".to_vec()));
        });
        let nm_active = router.register(NM_ACTIVE, |b| {
            b.property::<u32, _>("State")
                .get(|_, d: &mut Arc<Fixture>| Ok(u32::from(d.link.load(Ordering::Acquire))));
            b.property::<Path<'static>, _>("Connection")
                .get(|_, _| Ok(path(PROFILE)));
            b.property::<String, _>("Id")
                .get(|_, _| Ok("Saved profile".into()));
            b.property::<String, _>("Type")
                .get(|_, _| Ok("802-11-wireless".into()));
        });
        let nm_settings = router.register(NM_SETTINGS, |b| {
            b.method(
                "ListConnections",
                (),
                ("connections",),
                |_, _: &mut Arc<Fixture>, (): ()| Ok((vec![path(PROFILE)],)),
            );
        });
        let nm_profile =
            router.register("org.freedesktop.NetworkManager.Settings.Connection", |b| {
                b.method(
                    "GetSettings",
                    (),
                    ("settings",),
                    |_, _: &mut Arc<Fixture>, (): ()| {
                        let info: PropMap = props([
                            (
                                "type",
                                Box::new("802-11-wireless".to_string()) as Box<dyn arg::RefArg>,
                            ),
                            (
                                "id",
                                Box::new("Saved profile".to_string()) as Box<dyn arg::RefArg>,
                            ),
                        ]);
                        Ok((BTreeMap::from([("connection".to_string(), info)]),))
                    },
                );
            });
        let object_manager = router.register(OBJECTS, |b| {
            b.method(
                "GetManagedObjects",
                (),
                ("objects",),
                |_, d: &mut Arc<Fixture>, (): ()| {
                    let adapter = props([(
                        "Powered",
                        Box::new(d.bluetooth.load(Ordering::Acquire)) as Box<dyn arg::RefArg>,
                    )]);
                    let device = props([
                        ("Paired", Box::new(true) as Box<dyn arg::RefArg>),
                        (
                            "Connected",
                            Box::new(d.connected.load(Ordering::Acquire)) as Box<dyn arg::RefArg>,
                        ),
                        (
                            "Alias",
                            Box::new("Fixture device".to_string()) as Box<dyn arg::RefArg>,
                        ),
                        ("Adapter", Box::new(path(BT_PATH)) as Box<dyn arg::RefArg>),
                    ]);
                    let objects: Objects = HashMap::from([
                        (path(BT_PATH), HashMap::from([(ADAPTER.into(), adapter)])),
                        (path(DEVICE_PATH), HashMap::from([(DEVICE.into(), device)])),
                    ]);
                    Ok((objects,))
                },
            );
        });
        let adapter = router.register(ADAPTER, |b| {
            b.property::<bool, _>("Powered")
                .get(|_, d: &mut Arc<Fixture>| Ok(d.bluetooth.load(Ordering::Acquire)))
                .set(|_, d, value| {
                    d.bluetooth.store(value, Ordering::Release);
                    Ok(Some(value))
                });
        });
        let bt_device = router.register(DEVICE, |b| {
            b.property::<bool, _>("Paired")
                .get(|_, _: &mut Arc<Fixture>| Ok(true));
            b.property::<Path<'static>, _>("Adapter")
                .get(|_, _| Ok(path(BT_PATH)));
            b.method("Connect", (), (), |_, d, (): ()| {
                d.connected.store(true, Ordering::Release);
                Ok(())
            });
            b.method("Disconnect", (), (), |_, d, (): ()| {
                d.connected.store(false, Ordering::Release);
                Ok(())
            });
        });
        router.insert(NM_PATH, &[net], wire.clone());
        router.insert(WIFI_PATH, &[nm_device, nm_wifi], wire.clone());
        router.insert(AP_PATH, &[nm_ap], wire.clone());
        router.insert(ACTIVE_PATH, &[nm_active], wire.clone());
        router.insert(
            "/org/freedesktop/NetworkManager/Settings",
            &[nm_settings],
            wire.clone(),
        );
        router.insert(PROFILE, &[nm_profile], wire.clone());
        router.insert("/", &[object_manager], wire.clone());
        router.insert(BT_PATH, &[adapter], wire.clone());
        router.insert(DEVICE_PATH, &[bt_device], wire);
        service.start_receive(
            MatchRule::new().with_type(MessageType::MethodCall),
            Box::new(move |message: Message, conn| {
                let _ = router.handle_message(message, conn);
                true
            }),
        );
        while !should_stop.load(Ordering::Acquire) {
            if service.process(Duration::from_millis(30)).is_err() {
                break;
            }
        }
    });
    let stop = AtomicBool::new(false);
    let nw = LocalConnection::new_address(&address).unwrap();
    let watch = subscribe(&nw, Provider::Network).unwrap();
    let media = Media::default();
    let net = Adapter::new(&nw, Provider::Network, &media, None);
    let owner = net.owner(NM).unwrap().unwrap();
    let mut snap = net.read_network(&owner).unwrap();
    assert_eq!(snap.profiles[0].name, "Saved profile");
    assert_eq!(snap.access_points, ["Fixture SSID"]);
    net.command(
        &Command::Scan(snap.target.clone(), WIFI_PATH.into()),
        &watch,
        &stop,
    )
    .unwrap();
    assert_eq!(data.scans.load(Ordering::Acquire), 1);
    net.command(
        &Command::Activate(snap.target.clone(), PROFILE.into(), WIFI_PATH.into()),
        &watch,
        &stop,
    )
    .unwrap();
    snap = net.read_network(&owner).unwrap();
    assert!(snap.connecting);
    assert!(snap.active_profile.is_none());
    data.link.store(2, Ordering::Release);
    snap = net.read_network(&owner).unwrap();
    assert_eq!(snap.active_profile.as_deref(), Some(PROFILE));
    assert_eq!(snap.connection, "Fixture SSID");
    net.command(
        &Command::Disconnect(snap.target.clone(), snap.active.unwrap()),
        &watch,
        &stop,
    )
    .unwrap();
    net.command(&Command::Wifi(snap.target, false), &watch, &stop)
        .unwrap();
    assert!(!net.read_network(&owner).unwrap().wifi);

    let bc = LocalConnection::new_address(&address).unwrap();
    let watch = subscribe(&bc, Provider::Bluetooth).unwrap();
    let bt = Adapter::new(&bc, Provider::Bluetooth, &media, None);
    let owner = bt.owner(BLUEZ).unwrap().unwrap();
    let snap = bt.read_bluetooth(&owner).unwrap().unwrap();
    assert!(snap.powered);
    assert_eq!(snap.devices[0].name, "Fixture device");
    bt.command(
        &Command::Device(snap.target.clone(), DEVICE_PATH.into(), true),
        &watch,
        &stop,
    )
    .unwrap();
    assert!(bt.read_bluetooth(&owner).unwrap().unwrap().devices[0].connected);
    bt.command(
        &Command::Device(snap.target.clone(), DEVICE_PATH.into(), false),
        &watch,
        &stop,
    )
    .unwrap();
    bt.command(&Command::Bluetooth(snap.target, false), &watch, &stop)
        .unwrap();
    assert!(!bt.read_bluetooth(&owner).unwrap().unwrap().powered);

    quit.store(true, Ordering::Release);
    worker.join().unwrap();
}
