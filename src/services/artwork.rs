use std::{
    collections::BTreeMap,
    fs::File,
    io::{BufReader, Cursor, Read},
    os::unix::net::UnixStream,
    path::{Component, Path, PathBuf},
    process::{Command, Stdio},
    sync::{Arc, OnceLock},
    thread::{self, JoinHandle},
};

use image::{ImageFormat, ImageReader, Limits};
use rustix::fs::{Mode, OFlags, ResolveFlags, open, openat2};

use crate::{config::Media, model::Artwork};

use super::ping;

const MAX_FILE: u64 = 1024 * 1024;
const MAX_ART_DIMENSION: u32 = 2048;
const MAX_URI: usize = 4096;

fn local_file(uri: &str, allowed: &[PathBuf]) -> Option<File> {
    let path = uri.strip_prefix("file://")?;
    if !path.starts_with('/') || path.contains(['?', '#']) || uri.len() > MAX_URI {
        return None;
    }
    let decoded = percent_encoding::percent_decode_str(path)
        .decode_utf8()
        .ok()?;
    let path = Path::new(decoded.as_ref());
    if !path.is_absolute() || path.components().any(|part| part == Component::ParentDir) {
        return None;
    }
    let file = allowed.iter().find_map(|dir| open_allowed(dir, path))?;
    file.metadata().ok()?.is_file().then_some(file)
}

fn load(uri: &str, allowed: &[PathBuf]) -> Option<Arc<Artwork>> {
    let file = local_file(uri, allowed)?;
    if file.metadata().ok()?.len() > MAX_FILE {
        return None;
    }
    decode(read_limited(file)?, MAX_ART_DIMENSION)
}

fn read_limited(input: impl Read) -> Option<Vec<u8>> {
    let mut bytes = Vec::new();
    input.take(MAX_FILE + 1).read_to_end(&mut bytes).ok()?;
    (bytes.len() as u64 <= MAX_FILE).then_some(bytes)
}

fn decode(bytes: Vec<u8>, max_dimension: u32) -> Option<Arc<Artwork>> {
    let mut reader = ImageReader::new(BufReader::new(Cursor::new(bytes)))
        .with_guessed_format()
        .ok()?;
    if !matches!(reader.format(), Some(ImageFormat::Png | ImageFormat::Jpeg)) {
        return None;
    }
    let mut limits = Limits::default();
    limits.max_image_width = Some(max_dimension);
    limits.max_image_height = Some(max_dimension);
    limits.max_alloc = Some(
        if max_dimension == MAX_ART_DIMENSION {
            32
        } else {
            8
        } * 1024
            * 1024,
    );
    reader.limits(limits);
    let decoded = reader.decode().ok()?;
    let pixels = if decoded.width().max(decoded.height()) > 96 {
        decoded.thumbnail(96, 96)
    } else {
        decoded
    }
    .into_rgba8();
    let (width, height) = pixels.dimensions();
    let mut argb = Vec::with_capacity(width as usize * height as usize * 4);
    for [r, g, b, a] in pixels.as_raw().as_chunks::<4>().0.iter().copied() {
        let scale = |c| (u32::from(c) * u32::from(a) + 127) / 255;
        let native = u32::from(a) << 24 | scale(r) << 16 | scale(g) << 8 | scale(b);
        argb.extend(native.to_ne_bytes());
    }
    Some(Arc::new(Artwork {
        width,
        height,
        argb,
    }))
}

fn command_output(command: &mut Command) -> Option<Vec<u8>> {
    let mut child = command
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let bytes = child.stdout.take().and_then(read_limited);
    if child.wait().ok()?.success() {
        bytes
    } else {
        None
    }
}

fn fetch(uri: &str) -> Option<Arc<Artwork>> {
    let bytes = command_output(Command::new("curl").stdin(Stdio::null()).args([
        "--disable",
        "--fail",
        "--silent",
        "--globoff",
        "--disallow-username-in-url",
        "--proto",
        "=https",
        "--proto-redir",
        "=https",
        "--location",
        "--max-redirs",
        "3",
        "--connect-timeout",
        "2",
        "--max-time",
        "4",
        "--max-filesize",
        "1048576",
        "--",
        uri,
    ]))?;
    decode(bytes, MAX_ART_DIMENSION)
}

fn thumbnail(uri: &str, allowed: &[PathBuf]) -> Option<Arc<Artwork>> {
    let file = local_file(uri, allowed)?;
    let bytes = command_output(Command::new("timeout").stdin(file).args([
        "--kill-after=1s",
        "4s",
        "ffmpeg",
        "-v",
        "error",
        "-nostdin",
        "-protocol_whitelist",
        "fd",
        "-threads",
        "1",
        "-max_pixels",
        "16777216",
        "-i",
        "fd:",
        "-map",
        "0:V:0",
        "-frames:v",
        "1",
        "-filter_threads",
        "1",
        "-vf",
        "scale=96:96:force_original_aspect_ratio=decrease,setsar=1",
        "-threads",
        "1",
        "-c:v",
        "png",
        "-f",
        "image2pipe",
        "pipe:1",
    ]))?;
    decode(bytes, 96)
}

#[derive(Clone)]
struct Source {
    owner: String,
    art: Option<String>,
    video: Option<String>,
}

impl Source {
    fn load(&self, config: &Media) -> Option<Arc<Artwork>> {
        self.art
            .as_deref()
            .and_then(|uri| {
                if uri.starts_with("https://") {
                    fetch(uri)
                } else {
                    load(uri, &config.artwork_directories)
                }
            })
            .or_else(|| thumbnail(self.video.as_deref()?, &config.video_thumbnail_directories))
    }
}

struct Entry {
    source: Source,
    result: Option<Arc<CoverResult>>,
}

type CoverResult = OnceLock<Option<Arc<Artwork>>>;

struct Job {
    result: Arc<CoverResult>,
    worker: Option<JoinHandle<()>>,
}

impl Drop for Job {
    fn drop(&mut self) {
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

pub struct Loader<'a> {
    config: &'a Media,
    notifier: Option<&'a UnixStream>,
    entries: BTreeMap<String, Entry>,
    job: Option<Job>,
}

impl<'a> Loader<'a> {
    pub fn new(config: &'a Media, notifier: Option<&'a UnixStream>) -> Self {
        Self {
            config,
            notifier,
            entries: BTreeMap::new(),
            job: None,
        }
    }

    pub fn update(
        &mut self,
        name: &str,
        owner: &str,
        art: Option<&str>,
        video: Option<&str>,
    ) -> Option<Arc<Artwork>> {
        let art = art.filter(|uri| {
            uri.len() <= MAX_URI
                && ((self.config.fetch_remote_artwork && uri.starts_with("https://"))
                    || (!self.config.artwork_directories.is_empty() && uri.starts_with("file:///")))
        });
        let video = video.filter(|uri| {
            !self.config.video_thumbnail_directories.is_empty()
                && uri.len() <= MAX_URI
                && uri.starts_with("file:///")
                && (name == "org.mpris.MediaPlayer2.mpv"
                    || name.starts_with("org.mpris.MediaPlayer2.mpv."))
        });
        if art.is_none() && video.is_none() {
            self.entries.remove(name);
            return None;
        }
        if let Some(entry) = self.entries.get(name)
            && entry.source.owner == owner
            && entry.source.art.as_deref() == art
            && entry.source.video.as_deref() == video
        {
            return entry.result.as_ref()?.get()?.clone();
        }
        self.entries.insert(
            name.to_owned(),
            Entry {
                source: Source {
                    owner: owner.to_owned(),
                    art: art.map(str::to_owned),
                    video: video.map(str::to_owned),
                },
                result: None,
            },
        );
        None
    }

    pub fn schedule(&mut self, mut present: impl FnMut(&str) -> bool) {
        self.entries.retain(|name, _| present(name));
        if self.job.is_some() {
            return;
        }
        let Some(entry) = self
            .entries
            .values_mut()
            .find(|entry| entry.result.is_none())
        else {
            return;
        };
        let Ok(notifier) = self.notifier.map(UnixStream::try_clone).transpose() else {
            return;
        };
        let source = entry.source.clone();
        let config = self.config.clone();
        // A metadata change replaces the entry and drops its reference to this result.
        let result = Arc::new(CoverResult::new());
        let worker_result = result.clone();
        entry.result = Some(result.clone());
        if let Ok(worker) = thread::Builder::new()
            .name("island-artwork".into())
            .spawn(move || {
                let _ = worker_result.set(source.load(&config));
                if let Some(notifier) = notifier {
                    ping(&notifier);
                }
            })
        {
            self.job = Some(Job {
                result,
                worker: Some(worker),
            });
        }
    }

    pub fn receive(&mut self) -> bool {
        let Some(job) = &self.job else { return false };
        if job.result.get().is_none() {
            return false;
        }
        self.job = None;
        true
    }
}

fn open_allowed(root: &Path, path: &Path) -> Option<File> {
    let relative = path.strip_prefix(root).ok()?;
    let directory = open(
        root,
        OFlags::PATH | OFlags::DIRECTORY | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .ok()?;
    // Resolve below the explicitly configured root in one syscall, including concurrent renames.
    openat2(
        directory,
        relative,
        OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NONBLOCK,
        Mode::empty(),
        ResolveFlags::BENEATH | ResolveFlags::NO_SYMLINKS | ResolveFlags::NO_MAGICLINKS,
    )
    .ok()
    .map(File::from)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn finish(loader: &mut Loader<'_>) {
        loader
            .job
            .as_mut()
            .unwrap()
            .worker
            .take()
            .unwrap()
            .join()
            .unwrap();
        assert!(loader.receive());
    }

    #[test]
    fn artwork_worker_discards_a_cover_after_the_url_changes() {
        let directory = tempfile::tempdir().unwrap();
        let config = Media {
            artwork_directories: vec![directory.path().to_path_buf()],
            ..Media::default()
        };
        let path = directory.path().join("cover.png");
        image::save_buffer(&path, &[47, 105, 212, 200], 1, 1, image::ColorType::Rgba8).unwrap();
        let url = format!("file://{}", path.display());
        let missing = "file:///missing.png";
        let mut loader = Loader::new(&config, None);

        assert!(loader.update("player", ":1.1", Some(&url), None).is_none());
        loader.schedule(|_| true);
        assert!(
            loader
                .update("player", ":1.1", Some(missing), None)
                .is_none()
        );
        finish(&mut loader);
        assert!(
            loader
                .update("player", ":1.1", Some(missing), None)
                .is_none()
        );
        loader.schedule(|_| true);
        finish(&mut loader);
        assert!(
            loader
                .update("player", ":1.1", Some(missing), None)
                .is_none()
        );

        assert!(loader.update("player", ":1.1", Some(&url), None).is_none());
        loader.schedule(|_| true);
        finish(&mut loader);
        assert!(loader.update("player", ":1.1", Some(&url), None).is_some());
        assert!(loader.update("player", ":1.2", Some(&url), None).is_none());
    }

    #[test]
    #[ignore = "requires FFmpeg and GNU timeout"]
    fn mpv_thumbnail_fallback_and_artwork_precedence() {
        let directory = tempfile::tempdir().unwrap();
        let video = directory.path().join("clip.mp4");
        assert!(
            Command::new("ffmpeg")
                .args([
                    "-v",
                    "error",
                    "-f",
                    "lavfi",
                    "-i",
                    "color=c=red:s=160x90:d=0.1",
                    "-c:v",
                    "mpeg4",
                    "-threads",
                    "1"
                ])
                .arg(&video)
                .status()
                .unwrap()
                .success()
        );
        let path = directory.path().join("cover.png");
        image::save_buffer(&path, &[47, 105, 212, 200], 1, 1, image::ColorType::Rgba8).unwrap();
        let art_url = format!("file://{}", path.display());
        let video_url = format!("file://{}", video.display());
        let config = Media {
            artwork_directories: vec![directory.path().to_path_buf()],
            video_thumbnail_directories: vec![directory.path().to_path_buf()],
            ..Media::default()
        };
        let mut loader = Loader::new(&config, None);
        let name = "org.mpris.MediaPlayer2.mpv.instance1";
        let invalid_art = "file:///missing.png";
        assert!(
            loader
                .update(name, ":1.1", Some(invalid_art), Some(&video_url))
                .is_none()
        );
        loader.schedule(|_| true);
        finish(&mut loader);
        let image = loader
            .update(name, ":1.1", Some(invalid_art), Some(&video_url))
            .unwrap();
        assert_eq!((image.width, image.height), (96, 54));

        assert!(
            loader
                .update(name, ":1.1", Some(&art_url), Some(&video_url))
                .is_none()
        );
        loader.schedule(|_| true);
        finish(&mut loader);
        let image = loader
            .update(name, ":1.1", Some(&art_url), Some(&video_url))
            .unwrap();
        assert_eq!((image.width, image.height), (1, 1));

        let disallowed = "file:///outside/clip.mp4";
        assert!(
            loader
                .update(name, ":1.1", None, Some(disallowed))
                .is_none()
        );
        loader.schedule(|_| true);
        finish(&mut loader);
        assert!(
            loader
                .update(name, ":1.1", None, Some(disallowed))
                .is_none()
        );

        let invalid = directory.path().join("invalid.mp4");
        std::fs::write(&invalid, b"not a video").unwrap();
        let invalid_url = format!("file://{}", invalid.display());
        assert!(
            loader
                .update(name, ":1.1", None, Some(&invalid_url))
                .is_none()
        );
        loader.schedule(|_| true);
        finish(&mut loader);
        assert!(
            loader
                .update(name, ":1.1", None, Some(&invalid_url))
                .is_none()
        );
    }

    #[test]
    fn local_artwork_scales_firefox_sized_images_and_rejects_oversized_images() {
        let directory = tempfile::tempdir().unwrap();
        let allowed = [directory.path().to_path_buf()];
        let path = directory.path().join("cover.png");
        let uri = format!("file://{}", path.display());
        let color = image::Rgba([47, 105, 212, 200]);
        image::RgbaImage::from_pixel(700, 700, color)
            .save(&path)
            .unwrap();
        let artwork = load(&uri, &allowed).unwrap();
        assert_eq!((artwork.width, artwork.height), (96, 96));

        image::RgbaImage::from_pixel(MAX_ART_DIMENSION + 1, 1, color)
            .save(&path)
            .unwrap();
        assert!(load(&uri, &allowed).is_none());
    }

    #[test]
    fn a11_artwork_allowlist_and_placeholder() {
        let directory = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        let allowed = [directory.path().to_path_buf()];
        let path = directory.path().join("cover.png");
        image::save_buffer(&path, &[47, 105, 212, 200], 1, 1, image::ColorType::Rgba8).unwrap();
        let uri = |path: &Path| format!("file://{}", path.display());
        assert!(load(&uri(&path), &[]).is_none());
        assert!(load("https://example.org/cover.png", &allowed).is_none());
        assert!(load("file://other.local/cover.png", &allowed).is_none());
        let image = load(&uri(&path), &allowed).unwrap();
        assert_eq!((image.width, image.height), (1, 1));
        assert_eq!(
            u32::from_ne_bytes(image.argb[..4].try_into().unwrap()) >> 24,
            200
        );
        let link = directory.path().join("linked.png");
        let external = other.path().join("external.png");
        std::fs::copy(&path, &external).unwrap();
        std::os::unix::fs::symlink(&external, &link).unwrap();
        assert!(load(&uri(&link), &allowed).is_none());
        assert!(load(&uri(&external), &allowed).is_none());
    }
}
