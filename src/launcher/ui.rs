use std::sync::Arc;

use anyhow::Result;
use unicode_segmentation::UnicodeSegmentation;

use crate::{
    config::Appearance,
    geometry::{Rect, Shape},
    model::Artwork,
    render::Frame,
};

use super::{Application, Catalogue, Category, icons::Icons};

pub fn surface_size(output: [u32; 2]) -> [u32; 2] {
    [
        output[0].saturating_sub(24).clamp(1, 780),
        output[1].saturating_sub(96).clamp(1, 510),
    ]
}

pub fn frame(size: [f32; 2], appearance: &Appearance) -> Frame<'_> {
    Frame {
        logical: size,
        shape: Shape {
            rect: Rect::new(0.0, 0.0, size[0], size[1]),
            radius: 0.0,
            notch: false,
        },
        appearance,
        reveal: 1.0,
        unbacked_overview: true,
        pointer: [0.0; 4],
        displacement: 0.0,
        dispersion: 0.0,
        blur: 0.0,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hit {
    App(usize),
    Filter(Category),
    Browse,
    Clear,
    Close,
}

pub struct Layout {
    pub search: Rect,
    pub results: Rect,
    pub panel: Option<Rect>,
    pub clear: Rect,
    pub browse: Rect,
    pub close: Rect,
    pub filters: Vec<(Rect, Category)>,
    pub apps: Vec<(Rect, usize)>,
    pub footer: Rect,
    pub cols: usize,
    pub rows: usize,
    pub more: bool,
}

impl Layout {
    pub fn hit(&self, point: [f32; 2]) -> Option<Hit> {
        if self.close.contains(point) {
            return Some(Hit::Close);
        }
        if self.browse.contains(point) {
            return Some(Hit::Browse);
        }
        if self.clear.contains(point) {
            return Some(Hit::Clear);
        }
        self.filters
            .iter()
            .find_map(|(rect, category)| rect.contains(point).then_some(Hit::Filter(*category)))
            .or_else(|| {
                self.apps
                    .iter()
                    .find_map(|(rect, index)| rect.contains(point).then_some(Hit::App(*index)))
            })
    }
}

pub struct Launcher {
    catalogue: Catalogue,
    icons: Icons,
    pub query: String,
    pub category: Category,
    results: Vec<usize>,
    pub selected: usize,
    pub error: Option<String>,
    browsing: bool,
}

impl Launcher {
    pub fn new(catalogue: Catalogue) -> Self {
        let results = catalogue.search("", Category::All);
        Self {
            catalogue,
            icons: Icons::default(),
            query: String::new(),
            category: Category::All,
            results,
            selected: 0,
            error: None,
            browsing: false,
        }
    }

    fn refresh(&mut self) {
        self.results = self.catalogue.search(&self.query, self.category);
        self.selected = 0;
        self.error = None;
    }

    pub fn insert(&mut self, text: &str) {
        let remaining = 256usize.saturating_sub(self.query.chars().count());
        self.query
            .extend(text.chars().filter(|ch| !ch.is_control()).take(remaining));
        self.refresh();
    }

    pub fn backspace(&mut self) {
        if let Some((index, _)) = self.query.grapheme_indices(true).next_back() {
            self.query.truncate(index);
            self.refresh();
        }
    }

    pub fn clear(&mut self) {
        self.query.clear();
        self.refresh();
    }

    pub fn filter(&mut self, category: Category) {
        self.browse();
        self.category = category;
        self.refresh();
    }

    pub fn cycle_filter(&mut self, backwards: bool) {
        let categories: Vec<_> = self.catalogue.categories().collect();
        let current = categories
            .iter()
            .position(|&item| item == self.category)
            .unwrap_or(0);
        let next = if backwards {
            current + categories.len() - 1
        } else {
            current + 1
        };
        self.filter(categories[next % categories.len()]);
    }

    pub fn step(&mut self, delta: isize) {
        self.selected = self
            .selected
            .saturating_add_signed(delta)
            .min(self.results.len().saturating_sub(1));
        self.error = None;
    }

    pub fn browse(&mut self) {
        self.browsing = true;
    }

    pub fn shows_results(&self) -> bool {
        self.browsing || !self.query.trim().is_empty()
    }

    pub fn launch(&self, position: usize) -> Result<bool> {
        if let Some(app) = self.app(position) {
            app.launch()?;
            Ok(true)
        } else {
            Ok(false)
        }
    }

    pub fn app(&self, position: usize) -> Option<&Application> {
        self.results
            .get(position)
            .map(|&index| self.catalogue.app(index))
    }

    pub fn icon(&mut self, position: usize) -> Option<Arc<Artwork>> {
        let &index = self.results.get(position)?;
        self.icons
            .get(index, self.catalogue.app(index).icon.as_ref())
    }

    pub fn layout(&self, size: [f32; 2]) -> Layout {
        let width = (size[0] - 16.0).max(0.0);
        let show_grid = self.shows_results();
        let search_height = 52.0;
        let search_y = if show_grid {
            5.0
        } else {
            ((size[1] - search_height) / 2.0).max(0.0)
        };
        let search = Rect::new(
            8.0,
            search_y,
            width - if show_grid { 49.0 } else { 107.0 },
            search_height,
        );
        let close = Rect::new(size[0] - 50.0, search.y, 42.0, search.h);
        let browse = if show_grid {
            Rect::default()
        } else {
            Rect::new(close.x - 54.0, search.y + 3.0, 46.0, 46.0)
        };
        let close = Rect::new(close.x - 4.0, close.y + 3.0, 46.0, 46.0);
        let clear = if self.query.is_empty() {
            Rect::default()
        } else {
            Rect::new(search.x + search.w - 39.0, search.y + 7.0, 32.0, 33.0)
        };
        let results = Rect::new(search.x, 57.0, width, (size[1] - 64.0).max(0.0));
        let panel = show_grid.then_some(Rect::new(
            search.x,
            search.y,
            width,
            (size[1] - 10.0).max(0.0),
        ));
        let inset = 16.0;
        let inside = (results.w - inset * 2.0).max(1.0);
        let categories: Vec<_> = self.catalogue.categories().collect();
        let per_line = ((inside / 58.0) as usize).clamp(1, categories.len());
        let chip_width = inside / per_line as f32;
        let filters = categories
            .iter()
            .enumerate()
            .filter(|_| show_grid)
            .map(|(i, &category)| {
                (
                    Rect::new(
                        results.x + inset + (i % per_line) as f32 * chip_width,
                        results.y + 12.0 + (i / per_line) as f32 * 29.0,
                        chip_width - 4.0,
                        25.0,
                    ),
                    category,
                )
            })
            .collect();
        let top = results.y + 19.0 + categories.len().div_ceil(per_line) as f32 * 29.0;
        let footer = Rect::new(
            results.x + inset + 3.0,
            results.y + results.h - 32.0,
            inside - 6.0,
            24.0,
        );
        let cols = ((inside / 103.0) as usize).clamp(1, 7);
        let step = if size[1] < 380.0 { 65.0 } else { 89.0 };
        let cell_height = step - 4.0;
        let rows = (((footer.y - top) / step) as usize).max(1);
        let cell_width = inside / cols as f32;
        let start = (self.selected / cols + 1).saturating_sub(rows) * cols;
        let end = (start + rows * cols).min(self.results.len());
        let apps = (start..end)
            .enumerate()
            .filter(|_| show_grid)
            .filter_map(|(i, index)| {
                let y = top + (i / cols) as f32 * step;
                (y + cell_height <= footer.y).then_some((
                    Rect::new(
                        results.x + inset + (i % cols) as f32 * cell_width,
                        y,
                        cell_width - 4.0,
                        cell_height,
                    ),
                    index,
                ))
            })
            .collect();
        Layout {
            search,
            results,
            panel,
            close,
            browse,
            clear,
            filters,
            apps,
            footer,
            cols,
            rows,
            more: start > 0 || end < self.results.len(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grid_hit_testing_and_selection_follow_the_viewport() {
        let mut launcher = Launcher::new(Catalogue::fixture());
        let size = [296.0, 354.0];
        let layout = launcher.layout(size);
        assert!(layout.apps.is_empty());
        assert_eq!(layout.search.y + layout.search.h / 2.0, size[1] / 2.0);
        launcher.browse();
        let layout = launcher.layout(size);
        let panel = layout.panel.unwrap();
        assert_eq!(panel.y + panel.h / 2.0, size[1] / 2.0);
        let (cell, result) = layout.apps[0];
        assert_eq!(
            layout.hit([cell.x + 8.0, cell.y + 8.0]),
            Some(Hit::App(result))
        );
        assert!(layout.apps.len() < launcher.results.len());
        launcher.step(isize::MAX);
        assert!(
            launcher
                .layout(size)
                .apps
                .iter()
                .any(|(_, index)| *index == launcher.selected)
        );
        launcher.insert("e\u{301}");
        launcher.backspace();
        assert!(launcher.query.is_empty());
        launcher.filter(Category::Media);
        launcher.insert("missing");
        assert!(launcher.layout(size).apps.is_empty());
        assert!(!launcher.launch(0).unwrap());
    }
}
