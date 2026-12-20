mod artwork;
mod audio;
mod bus;
mod calendar;

use std::{
    collections::BTreeMap,
    io::{self, Read, Write},
    os::{fd::AsRawFd, unix::net::UnixStream},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, SyncSender},
    },
    thread::{self, JoinHandle},
    time::Duration,
};

use anyhow::{Context, Result, bail};
use chrono::NaiveDate;

use crate::{
    config::Config,
    model::{Event, Provider, Request},
};

pub struct Bridge {
    outlets: BTreeMap<Provider, Outlet>,
    shared: Arc<Mutex<BTreeMap<Provider, Event>>>,
    ordered: Option<Receiver<Event>>,
    workers: Vec<JoinHandle<()>>,
    stopping: Arc<AtomicBool>,
}

impl Bridge {
    pub fn start(config: &Config, month: NaiveDate, wake: UnixStream) -> Result<Self> {
        let shared = Arc::new(Mutex::new(BTreeMap::new()));
        let (send, receive) = mpsc::sync_channel(32);
        let stopping = Arc::new(AtomicBool::new(false));
        let mut bridge = Self {
            outlets: BTreeMap::new(),
            shared: shared.clone(),
            ordered: Some(receive),
            workers: Vec::new(),
            stopping: stopping.clone(),
        };
        for provider in [
            Provider::Media,
            Provider::Network,
            Provider::Bluetooth,
            Provider::Power,
            Provider::Audio,
            Provider::Calendar,
        ] {
            let (commands, inbox) = mpsc::sync_channel(8);
            let (wire, notifier) = UnixStream::pair()?;
            wire.set_nonblocking(true)?;
            notifier.set_nonblocking(true)?;
            let config = config.clone();
            let stopping = stopping.clone();
            let sink = Sink {
                shared: shared.clone(),
                ordered: send.clone(),
                wake: wake.try_clone()?,
            };
            let change_notifier = notifier.try_clone()?;
            let handle = thread::Builder::new()
                .name(format!("island-{provider:?}"))
                .spawn(move || {
                    let input = Input {
                        commands: inbox,
                        wire,
                        stopping,
                    };
                    match provider {
                        Provider::Audio => audio::run(input, sink, config.audio.max_volume),
                        Provider::Calendar => calendar::run(
                            input,
                            sink,
                            change_notifier,
                            month,
                            config.calendar.files,
                        ),
                        _ => bus::run(provider, input, sink, config.media.artwork_directories),
                    }
                })
                .context("starting a provider thread")?;
            // Calendar gets a clone for its inotify callback. Shutdown also closes the command sender.
            // A separate outlet wire is used so the UI can wake any provider without blocking it.
            bridge
                .outlets
                .insert(provider, Outlet { commands, notifier });
            bridge.workers.push(handle);
        }
        Ok(bridge)
    }

    pub fn request(&self, request: Request) -> Result<()> {
        let Some(outlet) = self.outlets.get(&request.command.provider()) else {
            bail!("provider has no command queue");
        };
        outlet
            .commands
            .try_send(request)
            .map_err(|_| anyhow::anyhow!("provider command queue busy"))?;
        ping(&outlet.notifier);
        Ok(())
    }

    pub fn receive(&self) -> Option<Event> {
        // An authoritative snapshot queued before its command completion is always observed first.
        if let Some((_, event)) = self.shared.lock().unwrap().pop_first() {
            return Some(event);
        }
        self.ordered.as_ref()?.try_recv().ok()
    }
}

impl Drop for Bridge {
    fn drop(&mut self) {
        self.stopping.store(true, Ordering::Release);
        self.ordered.take();
        // Wake each worker before closing its command queue and joining it.
        for (_, outlet) in std::mem::take(&mut self.outlets) {
            let Outlet { commands, notifier } = outlet;
            drop(commands);
            let _ = notifier.shutdown(std::net::Shutdown::Both);
        }
        for thread in self.workers.drain(..) {
            let _ = thread.join();
        }
    }
}

struct Outlet {
    commands: SyncSender<Request>,
    notifier: UnixStream,
}

struct Sink {
    shared: Arc<Mutex<BTreeMap<Provider, Event>>>,
    ordered: SyncSender<Event>,
    wake: UnixStream,
}

impl Sink {
    fn snapshot(&self, provider: Provider, event: Event) {
        self.shared.lock().unwrap().insert(provider, event);
        ping(&self.wake);
    }

    fn send(&self, event: Event) {
        if self.ordered.send(event).is_ok() {
            ping(&self.wake);
        }
    }

    fn complete(&self, request: &Request, outcome: Result<(), String>) {
        self.send(Event::Completion(
            request.id,
            request.command.provider(),
            outcome,
        ));
    }
}

struct Input {
    commands: Receiver<Request>,
    wire: UnixStream,
    stopping: Arc<AtomicBool>,
}

impl Input {
    fn wait(&self, external: Option<i32>, timeout: Option<Duration>) -> io::Result<bool> {
        let mut fds = [
            libc::pollfd {
                fd: self.wire.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            },
            libc::pollfd {
                fd: external.unwrap_or(-1),
                events: libc::POLLIN,
                revents: 0,
            },
        ];
        let millis = timeout.map_or(-1, |t| t.as_millis().clamp(1, i32::MAX as u128) as i32);
        // poll reads and writes only the initialized elements in this local array.
        let result = unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, millis) };
        if result < 0 && io::Error::last_os_error().kind() != io::ErrorKind::Interrupted {
            return Err(io::Error::last_os_error());
        }
        Ok(fds[1].revents != 0)
    }

    fn drain(&mut self) -> bool {
        if self.stopping.load(Ordering::Acquire) {
            return false;
        }
        let mut buf = [0; 128];
        loop {
            match self.wire.read(&mut buf) {
                Ok(0) => return false,
                Ok(_) => {}
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => return true,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(_) => return false,
            }
        }
    }
}

fn ping(mut wire: &UnixStream) {
    let _ = wire.write(&[1]);
}
