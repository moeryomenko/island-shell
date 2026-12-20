use std::{
    io::{self, Read},
    os::fd::AsRawFd,
    process::{Child, ChildStdout, Command as Process, Stdio},
    time::{Duration, Instant},
};

use serde_json::Value;

use super::{Input, Sink};
use crate::model::{Audio, AudioTarget, Command, Event, Provider, Status, clean_label};

pub fn run(mut input: Input, sink: Sink, maximum: f64) {
    let mut subscribe = None;
    let mut last_good: Option<Audio> = None;
    let mut next_retry = Instant::now();
    let mut backoff = Duration::from_secs(2);
    let mut dirty = true;
    loop {
        if !input.drain() {
            return;
        }
        if subscribe.is_none() && Instant::now() >= next_retry {
            subscribe = Subscription::open().ok();
            next_retry = Instant::now() + backoff;
            backoff = (backoff * 2).min(Duration::from_secs(60));
            if subscribe.is_some() && last_good.is_none() {
                dirty = true;
            }
        }
        let mut completions = Vec::new();
        while let Ok(request) = input.commands.try_recv() {
            let result = match &request.command {
                Command::Volume(target, level)
                    if last_good.as_ref().is_some_and(|a| &a.target == target) =>
                {
                    set_output(
                        target,
                        "set-sink-volume",
                        "set-volume",
                        &format!("{:.3}%", level.clamp(0.0, maximum) * 100.0),
                    )
                }
                Command::Mute(target, mute)
                    if last_good.as_ref().is_some_and(|a| &a.target == target) =>
                {
                    set_output(
                        target,
                        "set-sink-mute",
                        "set-mute",
                        if *mute { "1" } else { "0" },
                    )
                }
                _ => Err("Audio output changed. Refresh and retry.".into()),
            };
            completions.push((request, result));
            dirty = true;
        }
        if dirty {
            let state = match pulse_snapshot().or_else(|_| wpctl_snapshot()) {
                Ok(audio) => {
                    last_good = Some(audio.clone());
                    Status::Available(audio)
                }
                Err(message) if last_good.is_some() => Status::Error {
                    message,
                    previous: last_good.take(),
                },
                Err(_) => Status::Unavailable,
            };
            sink.snapshot(Provider::Audio, Event::Audio(state));
            dirty = false;
        }
        for (request, completion) in completions {
            sink.complete(&request, completion);
        }
        let next = if subscribe.is_none() {
            Some(next_retry.saturating_duration_since(Instant::now()))
        } else {
            None
        };
        match input.wait(subscribe.as_ref().map(|sub| sub.stdout.as_raw_fd()), next) {
            Ok(true) => {
                if let Some(sub) = &mut subscribe {
                    match sub.changed() {
                        Ok(changed) => {
                            dirty |= changed;
                            backoff = Duration::from_secs(2);
                        }
                        Err(_) => {
                            subscribe = None;
                            next_retry = Instant::now() + backoff;
                            backoff = (backoff * 2).min(Duration::from_secs(60));
                            dirty = true;
                        }
                    }
                }
            }
            Ok(false) => {}
            Err(_) => return,
        }
    }
}

fn pulse_snapshot() -> Result<Audio, String> {
    let name = output("pactl", &["get-default-sink"])?;
    let name = name.trim();
    if name.is_empty() || name.starts_with('-') {
        return Err("Invalid audio sink name.".into());
    }
    let result = output("pactl", &["--format=json", "list", "sinks"])?;
    let sinks: Value =
        serde_json::from_str(&result).map_err(|_| "Cannot read audio outputs.".to_string())?;
    let sink = sinks
        .as_array()
        .into_iter()
        .flatten()
        .find(|entry| entry["name"].as_str() == Some(name))
        .ok_or("Default sink is unavailable.")?;
    let volume = sink["volume"]
        .as_object()
        .into_iter()
        .flat_map(|channels| channels.values())
        .filter_map(|channel| channel["value"].as_f64())
        .fold(None, |max: Option<f64>, v| {
            Some(max.map_or(v, |m| m.max(v)))
        });
    Ok(Audio {
        target: AudioTarget::Pulse(name.into()),
        sink: clean_label(sink["description"].as_str().unwrap_or(name)),
        volume: volume.ok_or("Audio volume is unavailable.")? / 65_536.0,
        muted: sink["mute"].as_bool().unwrap_or(false),
    })
}

fn wpctl_snapshot() -> Result<Audio, String> {
    let details = output("wpctl", &["inspect", "@DEFAULT_AUDIO_SINK@"])?;
    let id = details
        .lines()
        .next()
        .and_then(|line| line.strip_prefix("id "))
        .and_then(|line| line.split_once(','))
        .and_then(|(id, _)| id.trim().parse::<u32>().ok())
        .ok_or("Cannot identify the audio output.")?;
    let result = output("wpctl", &["get-volume", &id.to_string()])?;
    let volume = result
        .split_whitespace()
        .nth(1)
        .and_then(|v| v.parse::<f64>().ok())
        .filter(|v| v.is_finite() && *v >= 0.0)
        .ok_or("Cannot read audio volume.")?;
    let sink = details
        .lines()
        .find_map(|line| line.trim().strip_prefix("node.description = "))
        .map(|label| clean_label(label.trim_matches('"')))
        .unwrap_or_else(|| "Default output".into());
    Ok(Audio {
        target: AudioTarget::WirePlumber(id),
        sink,
        volume,
        muted: result.contains("[MUTED]"),
    })
}

fn set_output(
    target: &AudioTarget,
    pulse_method: &str,
    wp_method: &str,
    value: &str,
) -> Result<(), String> {
    match target {
        AudioTarget::Pulse(name) => output("pactl", &[pulse_method, name, value]).map(|_| ()),
        AudioTarget::WirePlumber(id) => {
            output("wpctl", &[wp_method, &id.to_string(), value]).map(|_| ())
        }
        AudioTarget::Fixture => Err("Fixture audio has no system output.".into()),
    }
}

struct Subscription {
    child: Child,
    stdout: ChildStdout,
    partial: Vec<u8>,
}

impl Subscription {
    fn open() -> io::Result<Self> {
        let (child, stdout) = spawn("pactl", &["subscribe"])?;
        Ok(Self {
            child,
            stdout,
            partial: Vec::new(),
        })
    }

    fn changed(&mut self) -> io::Result<bool> {
        let mut changed = false;
        let mut buffer = [0; 4096];
        for _ in 0..8 {
            match self.stdout.read(&mut buffer) {
                Ok(0) => return Err(io::Error::from(io::ErrorKind::UnexpectedEof)),
                Ok(count) => {
                    self.partial.extend_from_slice(&buffer[..count]);
                    if let Some(end) = self.partial.iter().rposition(|&b| b == b'\n') {
                        let lines = String::from_utf8_lossy(&self.partial[..end]);
                        changed |= lines.lines().any(|line| {
                            line.contains(" on sink #") || line.contains(" on server #")
                        });
                        self.partial.drain(..=end);
                    }
                    if self.partial.len() > 4096 {
                        self.partial.clear();
                    }
                }
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => return Ok(changed),
                Err(error) => return Err(error),
            }
        }
        Ok(changed)
    }
}

impl Drop for Subscription {
    fn drop(&mut self) {
        stop(&mut self.child);
    }
}

fn spawn(program: &str, args: &[&str]) -> io::Result<(Child, ChildStdout)> {
    let mut child = Process::new(program)
        .args(args)
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let stdout = child.stdout.take().unwrap();
    // Descriptor belongs to this pipe and is used only by the current worker.
    let flags = unsafe { libc::fcntl(stdout.as_raw_fd(), libc::F_GETFL) };
    if flags < 0
        || unsafe { libc::fcntl(stdout.as_raw_fd(), libc::F_SETFL, flags | libc::O_NONBLOCK) } < 0
    {
        stop(&mut child);
        return Err(io::Error::last_os_error());
    }
    Ok((child, stdout))
}

fn output(program: &str, args: &[&str]) -> Result<String, String> {
    let (mut child, mut stdout) =
        spawn(program, args).map_err(|_| "Audio control utilities are unavailable.")?;
    let deadline = Instant::now() + Duration::from_millis(850);
    let mut bytes = Vec::new();
    let mut buffer = [0; 8192];
    let result = loop {
        if Instant::now() >= deadline {
            break Err("Audio command timed out.");
        }
        match stdout.read(&mut buffer) {
            Ok(n) if n > 0 => {
                bytes.extend_from_slice(&buffer[..n]);
                if bytes.len() > 1024 * 1024 {
                    break Err("Audio response exceeds its size limit.");
                }
            }
            Ok(_) => match child.try_wait() {
                Ok(Some(status)) if status.success() => {
                    break Ok(String::from_utf8_lossy(&bytes).into_owned());
                }
                Ok(Some(_)) | Err(_) => break Err("Audio service could not complete the request."),
                Ok(None) => std::thread::sleep(Duration::from_millis(5)),
            },
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                let mut fd = libc::pollfd {
                    fd: stdout.as_raw_fd(),
                    events: libc::POLLIN,
                    revents: 0,
                };
                // The pipe stays open throughout this blocking poll in the provider thread.
                unsafe { libc::poll(&mut fd, 1, 25) };
            }
            Err(_) => break Err("Audio response could not be read."),
        }
    };
    if result.is_err() {
        stop(&mut child);
    }
    result.map_err(str::to_string)
}

fn stop(child: &mut Child) {
    let _ = child.kill();
    let _ = child.wait();
}
