use std::{
    fs::File,
    io::{BufReader, Cursor, Read},
    path::{Component, Path, PathBuf},
    sync::Arc,
};

use image::{ImageFormat, ImageReader, Limits};
use rustix::fs::{Mode, OFlags, ResolveFlags, open, openat2};

use crate::model::Artwork;

const MAX_FILE: u64 = 1024 * 1024;

pub fn load(uri: &str, allowed: &[PathBuf]) -> Option<Arc<Artwork>> {
    let path = uri.strip_prefix("file://")?;
    if !path.starts_with('/') || path.contains(['?', '#']) || path.len() > 4096 {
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
    let meta = file.metadata().ok()?;
    if !meta.is_file() || meta.len() > MAX_FILE {
        return None;
    }
    let mut bytes = Vec::new();
    file.take(MAX_FILE + 1).read_to_end(&mut bytes).ok()?;
    if bytes.len() as u64 > MAX_FILE {
        return None;
    }
    let mut reader = ImageReader::new(BufReader::new(Cursor::new(bytes)))
        .with_guessed_format()
        .ok()?;
    if !matches!(reader.format(), Some(ImageFormat::Png | ImageFormat::Jpeg)) {
        return None;
    }
    let mut limits = Limits::default();
    limits.max_image_width = Some(512);
    limits.max_image_height = Some(512);
    limits.max_alloc = Some(8 * 1024 * 1024);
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
