use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
    sync::Arc,
};

use gdk_pixbuf::Pixbuf;
use gio::{FileIcon, Icon, ThemedIcon, glib, prelude::*};

use crate::model::Artwork;

const SIZE: i32 = 64;

#[derive(Default)]
pub(super) struct Icons {
    paths: Option<HashMap<String, PathBuf>>,
    decoded: HashMap<usize, Option<Arc<Artwork>>>,
}

impl Icons {
    pub fn get(&mut self, index: usize, icon: Option<&Icon>) -> Option<Arc<Artwork>> {
        let icon = icon?;
        self.decoded
            .entry(index)
            .or_insert_with(|| {
                let path = if let Some(icon) = icon.downcast_ref::<FileIcon>() {
                    icon.file().path()
                } else {
                    let names = icon.downcast_ref::<ThemedIcon>()?.names();
                    let paths = self.paths.get_or_insert_with(theme_paths);
                    names
                        .iter()
                        .find_map(|name| paths.get(name.as_str()).cloned())
                }?;
                decode(&path).map(Arc::new)
            })
            .clone()
    }
}

fn theme_paths() -> HashMap<String, PathBuf> {
    let data: Vec<_> = std::iter::once(glib::user_data_dir())
        .chain(glib::system_data_dirs())
        .collect();
    let roots: Vec<_> = std::iter::once(glib::home_dir().join(".icons"))
        .chain(data.iter().map(|dir| dir.join("icons")))
        .collect();
    let settings = glib::KeyFile::new();
    let theme = ["gtk-4.0", "gtk-3.0"].into_iter().find_map(|gtk| {
        let file = glib::user_config_dir().join(gtk).join("settings.ini");
        settings
            .load_from_file(file, glib::KeyFileFlags::NONE)
            .ok()?;
        let name = settings.string("Settings", "gtk-icon-theme-name").ok()?;
        (!name.is_empty() && !name.contains('/') && name.as_str() != "..").then_some(name)
    });
    let mut paths = HashMap::new();
    for theme in theme.as_deref().into_iter().chain(["hicolor", "Adwaita"]) {
        for root in &roots {
            for size in [
                "64x64", "96x96", "128x128", "scalable", "48x48", "256x256", "32x32", "symbolic",
            ] {
                for context in ["apps", "applications", "categories"] {
                    collect(&root.join(theme).join(size).join(context), &mut paths);
                }
            }
        }
    }
    for dir in data {
        collect(&dir.join("pixmaps"), &mut paths);
    }
    paths
}

fn collect(directory: &Path, paths: &mut HashMap<String, PathBuf>) {
    let Ok(entries) = fs::read_dir(directory) else {
        return;
    };
    let mut files: Vec<_> = entries.flatten().map(|entry| entry.path()).collect();
    files.sort_unstable();
    for path in files {
        if matches!(
            path.extension().and_then(|ext| ext.to_str()),
            Some("png" | "svg" | "xpm")
        ) && let Some(name) = path.file_stem().and_then(|name| name.to_str())
        {
            paths.entry(name.to_owned()).or_insert(path);
        }
    }
}

fn decode(path: &Path) -> Option<Artwork> {
    let pixbuf = Pixbuf::from_file_at_scale(path, SIZE, SIZE, true).ok()?;
    let (width, height) = (pixbuf.width() as usize, pixbuf.height() as usize);
    let bytes = pixbuf.read_pixel_bytes();
    let channels = pixbuf.n_channels() as usize;
    if !matches!(channels, 3 | 4) || width > SIZE as usize || height > SIZE as usize {
        return None;
    }
    let stride = pixbuf.rowstride() as usize;
    let mut argb = vec![0; (SIZE * SIZE * 4) as usize];
    let x = (SIZE as usize - width) / 2;
    let y = (SIZE as usize - height) / 2;
    for row in 0..height {
        for (column, pixel) in bytes
            .get(row * stride..row * stride + width * channels)?
            .chunks_exact(channels)
            .enumerate()
        {
            let alpha = pixel.get(3).copied().unwrap_or(255);
            let premultiply = |value| (u32::from(value) * u32::from(alpha) + 127) / 255;
            let value = (u32::from(alpha) << 24)
                | (premultiply(pixel[0]) << 16)
                | (premultiply(pixel[1]) << 8)
                | premultiply(pixel[2]);
            let start = ((row + y) * SIZE as usize + column + x) * 4;
            argb[start..start + 4].copy_from_slice(&value.to_ne_bytes());
        }
    }
    Some(Artwork {
        width: SIZE as u32,
        height: SIZE as u32,
        argb,
    })
}
