use anyhow::{Context, Result};
use cairo::{Context as Cairo, Format, ImageSurface, LinearGradient};
use chrono::{Datelike, NaiveDate};
use pango::glib::translate::{ToGlibPtr, from_glib_full};

use crate::{
    config::{Appearance, Theme, WeekStart},
    geometry::{PADDING, Rect, Shape},
    launcher::{Category, Launcher},
    model::{Action, Artwork, MediaKey, Model, Panel, Playback, Player, Provider},
};

const WHITE: [f64; 4] = [0.99, 0.99, 1.0, 1.0];
const SUBTLE: [f64; 4] = [0.85, 0.91, 0.99, 1.0];
const ACCENT: [f64; 4] = [0.44, 0.88, 0.97, 1.0];
const MUTED: [f64; 4] = [0.75, 0.81, 0.88, 0.85];
const TILE: [f64; 4] = [0.022, 0.045, 0.075, 0.53];
const HAIRLINE: [f64; 4] = [0.79, 0.89, 0.99, 0.16];
const WARM: [f64; 4] = [0.84, 0.76, 0.45, 1.0];
const NETWORK_GLASS: [[f64; 4]; 2] = [[0.10, 0.40, 0.49, 0.78], [0.06, 0.22, 0.34, 0.82]];
const BLUETOOTH_GLASS: [[f64; 4]; 2] = [[0.18, 0.32, 0.57, 0.80], [0.09, 0.20, 0.40, 0.84]];
const MEDIA_GLASS: [[f64; 4]; 2] = [[0.25, 0.27, 0.53, 0.82], [0.11, 0.14, 0.34, 0.88]];
const SOUND_GLASS: [[f64; 4]; 2] = [[0.12, 0.38, 0.66, 0.84], [0.08, 0.23, 0.47, 0.86]];
const CALENDAR_GLASS: [[f64; 4]; 2] = [[0.16, 0.24, 0.41, 0.77], [0.08, 0.14, 0.27, 0.85]];
const CHARCOAL_GLASS: [[f64; 4]; 2] = [[0.16, 0.16, 0.18, 0.96], [0.04, 0.04, 0.05, 0.95]];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Icon {
    Back,
    Collapse,
    Previous,
    Next,
    SkipBack,
    SkipForward,
    PlaybackMark(Option<u8>),
    Play,
    Pause,
    Wifi,
    Bluetooth,
    Volume,
    Muted,
    Calendar,
    Note,
    Search,
    Close,
    AppGrid,
    Document,
    Globe,
    Terminal,
    Gamepad,
    LauncherNote,
}

#[derive(Clone, Debug, PartialEq)]
enum Draw {
    Text {
        bounds: Rect,
        text: String,
        size: f64,
        strong: bool,
        centered: bool,
        color: [f64; 4],
    },
    Fill(Rect, f64, [f64; 4]),
    GlassTile(Rect, f64, [[f64; 4]; 2]),
    LauncherGlass(Rect, f64),
    Stroke(Rect, f64, [f64; 4]),
    Icon(Rect, Icon, [f64; 4]),
    Cover(Rect, std::sync::Arc<Artwork>),
    Clip(Rect),
    Restore,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Control {
    pub rect: Rect,
    pub clip: Rect,
    pub action: Action,
    pub enabled: bool,
}

impl Control {
    pub fn hit(&self, shape: Shape, point: [f32; 2]) -> bool {
        self.rect.contains(point) && self.clip.contains(point) && shape.contains(point)
    }

    pub fn fraction(&self, point: [f32; 2]) -> f64 {
        f64::from(((point[0] - self.rect.x) / self.rect.w.max(1.0)).clamp(0.0, 1.0))
    }

    pub fn visible(&self, shape: Shape) -> bool {
        let start = (self.rect.y + 2.0).max(self.clip.y);
        let end = (self.rect.y + self.rect.h - 2.0).min(self.clip.y + self.clip.h);
        end > start + 5.0 && shape.contains([self.rect.x + self.rect.w / 2.0, (start + end) / 2.0])
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct View {
    draws: Vec<Draw>,
    theme: Theme,
    pub controls: Vec<Control>,
    pub max_scroll: f32,
}

impl View {
    pub fn animates_playback(&self) -> bool {
        self.draws
            .iter()
            .any(|draw| matches!(draw, Draw::Icon(_, Icon::PlaybackMark(Some(_)), _)))
    }

    fn control_color(&self, [r, g, b, a]: [f64; 4]) -> [f64; 4] {
        if self.theme == Theme::Default {
            [r, g, b, a]
        } else {
            let gray = 0.2126 * r + 0.7152 * g + 0.0722 * b;
            [gray, gray, gray, a]
        }
    }

    fn text(&mut self, bounds: Rect, text: &str, size: f64, strong: bool, color: [f64; 4]) {
        self.draws.push(Draw::Text {
            bounds,
            text: text.into(),
            size,
            strong,
            centered: false,
            color,
        });
    }

    fn center(&mut self, bounds: Rect, text: &str, size: f64, color: [f64; 4]) {
        self.draws.push(Draw::Text {
            bounds,
            text: text.into(),
            size,
            strong: true,
            centered: true,
            color,
        });
    }

    fn fill(&mut self, rect: Rect, radius: f64, color: [f64; 4]) {
        if rect.w > 0.0 && rect.h > 0.0 {
            self.draws.push(Draw::Fill(rect, radius, color));
        }
    }

    fn icon(&mut self, rect: Rect, icon: Icon, active: bool) {
        self.draws
            .push(Draw::Icon(rect, icon, if active { WHITE } else { MUTED }));
    }

    fn glass_tile(&mut self, rect: Rect, radius: f64, colors: [[f64; 4]; 2]) {
        if rect.w > 1.0 && rect.h > 1.0 {
            let colors = if self.theme == Theme::Default {
                colors
            } else {
                CHARCOAL_GLASS
            };
            self.draws.push(Draw::GlassTile(rect, radius, colors));
        }
    }

    fn round_icon(&mut self, rect: Rect, icon: Icon, enabled: bool, selected: bool) {
        let (fill, color) = if selected {
            ([0.88, 0.97, 1.0, 1.0], [0.04, 0.28, 0.48, 1.0])
        } else {
            ([0.72, 0.86, 1.0, 0.13], if enabled { WHITE } else { MUTED })
        };
        self.fill(rect, f64::from(rect.h) * 0.5, self.control_color(fill));
        self.draws
            .push(Draw::Icon(rect, icon, self.control_color(color)));
    }

    fn control(&mut self, rect: Rect, clip: Rect, action: Action, enabled: bool) {
        if rect.w > 0.0 && rect.h > 0.0 {
            self.controls.push(Control {
                rect,
                clip,
                action,
                enabled,
            });
        }
    }

    fn pill(&mut self, rect: Rect, clip: Rect, text: &str, action: Action, enabled: bool) {
        self.fill(rect, 9.0, self.control_color(TILE));
        self.center(rect, text, 11.0, if enabled { SUBTLE } else { MUTED });
        self.control(rect, clip, action, enabled);
    }

    fn glyph_button(&mut self, rect: Rect, clip: Rect, icon: Icon, action: Action, enabled: bool) {
        self.fill(rect, 10.0, self.control_color(TILE));
        self.icon(rect, icon, enabled);
        self.control(rect, clip, action, enabled);
    }

    fn slider(&mut self, rect: Rect, clip: Rect, value: f64, action: Action, enabled: bool) {
        let line = Rect::new(rect.x, rect.y + rect.h * 0.5 - 2.0, rect.w, 4.0);
        self.fill(line, 2.0, self.control_color(HAIRLINE));
        let filled = rect.w * value.clamp(0.0, 1.0) as f32;
        self.fill(
            Rect { w: filled, ..line },
            2.0,
            self.control_color(if enabled { ACCENT } else { MUTED }),
        );
        if enabled {
            self.fill(
                Rect::new(line.x + filled - 4.0, line.y - 2.0, 8.0, 8.0),
                4.0,
                WHITE,
            );
        }
        self.control(rect, clip, action, enabled);
    }

    pub fn hit(&self, shape: Shape, point: [f32; 2]) -> Option<&Control> {
        self.controls
            .iter()
            .rev()
            .find(|control| control.hit(shape, point))
    }

    pub fn tab_order(&self, shape: Shape) -> Vec<usize> {
        let mut order: Vec<usize> = Vec::new();
        for (index, control) in self
            .controls
            .iter()
            .enumerate()
            .filter(|(_, c)| c.enabled && c.visible(shape))
        {
            if order
                .iter()
                .all(|&previous| self.controls[previous].action != control.action)
            {
                order.push(index);
            }
        }
        order
    }

    fn apply_focus(&mut self, focus: Option<&Action>) {
        if let Some(control) = focus
            .and_then(|action| self.controls.iter().find(|c| &c.action == action))
            .filter(|control| control.enabled)
        {
            self.draws.extend([
                Draw::Clip(control.clip),
                Draw::Stroke(control.rect, 9.0, self.control_color(ACCENT)),
                Draw::Restore,
            ]);
        }
    }
}

#[derive(Default)]
pub struct Views {
    pub compact: View,
    pub panel: View,
}

pub fn build(model: &Model, size: [f32; 2]) -> Views {
    Views {
        compact: compact(model, size),
        panel: panel(model, size),
    }
}

pub fn launcher(launcher: &mut Launcher, size: [f32; 2], theme: Theme) -> View {
    let mut view = View {
        theme,
        ..View::default()
    };
    let layout = launcher.layout(size);
    let search = layout.search;
    let results = layout.results;
    if let Some(panel) = layout.panel {
        view.draws.push(Draw::LauncherGlass(panel, 25.0));
        view.fill(
            Rect::new(panel.x + 17.0, results.y, panel.w - 34.0, 1.0),
            0.0,
            HAIRLINE,
        );
        view.icon(layout.close, Icon::Close, false);
    } else {
        view.draws.push(Draw::LauncherGlass(search, 26.0));
        view.draws.push(Draw::LauncherGlass(layout.browse, 23.0));
        view.draws.push(Draw::LauncherGlass(layout.close, 23.0));
        view.icon(layout.browse, Icon::AppGrid, true);
        view.icon(layout.close, Icon::Close, false);
    }
    view.icon(
        Rect::new(search.x + 12.0, search.y, 23.0, search.h),
        if launcher.shows_results() && launcher.query.is_empty() {
            Icon::AppGrid
        } else {
            Icon::Search
        },
        true,
    );
    let text_x = search.x + 45.0;
    let text_width = search.w
        - if launcher.query.is_empty() {
            55.0
        } else {
            86.0
        };
    if launcher.query.is_empty() {
        view.fill(
            Rect::new(text_x - 8.0, search.y + 13.0, 1.5, 21.0),
            0.75,
            view.control_color(ACCENT),
        );
    }
    view.text(
        Rect::new(text_x, search.y, text_width, search.h),
        if launcher.query.is_empty() {
            if launcher.shows_results() {
                "Applications"
            } else if search.w < 250.0 {
                "Search apps"
            } else {
                "Find an application"
            }
        } else {
            &launcher.query
        },
        21.0,
        false,
        if launcher.query.is_empty() {
            SUBTLE
        } else {
            WHITE
        },
    );
    if !launcher.query.is_empty() {
        view.round_icon(
            Rect::new(layout.clear.x + 3.0, layout.clear.y + 3.0, 26.0, 26.0),
            Icon::Close,
            true,
            false,
        );
    }

    if !launcher.shows_results() {
        return view;
    }
    view.draws.push(Draw::Clip(Rect::new(
        results.x + 5.0,
        results.y + 5.0,
        results.w - 10.0,
        results.h - 10.0,
    )));
    for (rect, category) in layout.filters {
        let active = category == launcher.category;
        if active {
            view.fill(rect, 10.0, [0.26, 0.56, 0.78, 0.26]);
            view.draws
                .push(Draw::Stroke(rect, 9.0, [0.57, 0.80, 1.0, 0.55]));
        } else {
            view.fill(rect, 10.0, [1.0, 1.0, 1.0, 0.08]);
        }
        view.center(
            rect,
            category.label(),
            11.0,
            if active { WHITE } else { SUBTLE },
        );
    }
    if launcher.app(0).is_none() {
        view.center(
            Rect::new(
                results.x + 12.0,
                results.y + results.h * 0.47,
                results.w - 24.0,
                30.0,
            ),
            if launcher.query.is_empty() {
                "No applications found"
            } else {
                "No matching applications"
            },
            15.0,
            SUBTLE,
        );
    }
    for (cell, position) in layout.apps {
        if position == launcher.selected {
            view.fill(cell, 12.0, [0.23, 0.48, 0.72, 0.24]);
            view.draws
                .push(Draw::Stroke(cell, 12.0, [0.54, 0.75, 0.98, 0.60]));
        }
        let icon_size = (cell.h - 29.0).min(52.0);
        let badge = Rect::new(
            cell.x + (cell.w - icon_size) / 2.0,
            cell.y + 6.0,
            icon_size,
            icon_size,
        );
        view.fill(badge, 12.0, [0.085, 0.17, 0.28, 1.0]);
        view.draws
            .push(Draw::Stroke(badge, 12.0, [0.30, 0.57, 0.82, 0.43]));
        let art = launcher.icon(position);
        let app = launcher
            .app(position)
            .expect("layout refers to a visible application");
        if let Some(artwork) = art {
            let image = Rect::new(badge.x + 3.0, badge.y + 3.0, badge.w - 6.0, badge.h - 6.0);
            view.draws.push(Draw::Cover(image, artwork));
        } else {
            let glyph = match app.category {
                Category::Work => Icon::Document,
                Category::Internet => Icon::Globe,
                Category::Media => Icon::LauncherNote,
                Category::Games => Icon::Gamepad,
                Category::System => Icon::Terminal,
                _ => Icon::AppGrid,
            };
            view.draws
                .push(Draw::Icon(badge, glyph, [0.46, 0.72, 0.98, 1.0]));
        }
        view.center(
            Rect::new(cell.x + 3.0, cell.y + cell.h - 23.0, cell.w - 6.0, 20.0),
            &app.name,
            12.0,
            WHITE,
        );
    }
    let footer = layout.footer;
    view.fill(
        Rect::new(footer.x, footer.y - 2.0, footer.w, 1.0),
        0.0,
        HAIRLINE,
    );
    if let Some(note) = launcher.error.as_deref() {
        view.text(footer, note, 11.0, false, WHITE);
    } else if let Some(app) = launcher.app(launcher.selected) {
        let suffix = if layout.more && footer.w >= 350.0 {
            "↑↓ Browse  ↵ Open"
        } else if layout.more {
            "↑↓   ↵ Open"
        } else {
            "↵ Open"
        };
        let hint_width = if layout.more {
            121.0_f32.min(footer.w * 0.38)
        } else {
            57.0
        };
        view.text(
            Rect {
                w: footer.w - hint_width,
                ..footer
            },
            if app.description.is_empty() {
                &app.name
            } else {
                &app.description
            },
            11.0,
            false,
            SUBTLE,
        );
        view.text(
            Rect::new(
                footer.x + footer.w - hint_width + 5.0,
                footer.y,
                hint_width - 5.0,
                footer.h,
            ),
            suffix,
            11.0,
            true,
            WHITE,
        );
    }
    view.draws.push(Draw::Restore);
    view
}

fn base_rect(model: &Model, size: [f32; 2], open: bool) -> Rect {
    let [width, height] = model.body_size(open, size);
    Rect::new((size[0] - width) / 2.0, PADDING, width, height)
}

fn compact(model: &Model, size: [f32; 2]) -> View {
    let mut view = View::default();
    let r = base_rect(model, size, false);
    let x = r.x + 15.0;
    let width = (r.w - 30.0).max(0.0);
    let date = if model.fixture_banner {
        "Fixture data"
    } else {
        &model.date
    };
    if model.config.appearance.theme == Theme::Black
        && let Some(player) = model.player().filter(|_| width >= 112.0)
    {
        let art_size = (r.h - 10.0).clamp(1.0, 24.0);
        cover(
            &mut view,
            player,
            Rect::new(r.x + 10.0, r.y + (r.h - art_size) * 0.5, art_size, art_size),
        );
        if r.w >= 210.0 {
            let center = r.x + r.w * 0.5;
            view.center(
                Rect::new(center - 69.0, r.y, 56.0, r.h),
                &model.time,
                17.0,
                WHITE,
            );
            view.center(Rect::new(center - 9.0, r.y, 83.0, r.h), date, 11.0, SUBTLE);
        } else {
            view.center(
                Rect::new(r.x + 36.0, r.y, r.w - 72.0, r.h),
                &model.time,
                17.0,
                WHITE,
            );
        }
        let playback = Rect::new(r.x + r.w - 36.0, r.y, 30.0, r.h);
        let icon = if player.playback == Playback::Playing {
            playback_mark(model, player, Panel::Closed)
        } else {
            Icon::Play
        };
        let enabled = player.can_toggle && !model.pending(Provider::Media);
        view.draws.push(Draw::Icon(
            playback,
            icon,
            if enabled { WARM } else { MUTED },
        ));
        view.control(playback, r, Action::Media(MediaKey::PlayPause), enabled);
        return view;
    }
    if let Some(player) = model.player().filter(|_| width >= 150.0) {
        let clock_w = 54.0;
        let buttons = if width >= 310.0 { 3 } else { 1 };
        let controls_w = buttons as f32 * 27.0;
        let controls_x = x + width - controls_w;
        view.text(
            Rect::new(x, r.y, clock_w, r.h),
            &model.time,
            18.0,
            true,
            WHITE,
        );
        let mut divider_x = x + clock_w;
        if width >= 220.0 {
            view.text(
                Rect::new(divider_x + 4.0, r.y, 76.0, r.h),
                date,
                12.0,
                true,
                WHITE,
            );
            divider_x += 84.0;
        }
        view.fill(
            Rect::new(divider_x, r.y + r.h * 0.26, 1.0, r.h * 0.48),
            0.0,
            HAIRLINE,
        );
        let title_x = divider_x + 9.0;
        view.text(
            Rect::new(title_x, r.y, controls_x - title_x - 5.0, r.h),
            &player.title,
            12.0,
            true,
            WHITE,
        );
        let mut bx = controls_x;
        let y = r.y + r.h * 0.5 - 13.0;
        if buttons == 3 {
            view.glyph_button(
                Rect::new(bx, y, 24.0, 26.0),
                r,
                Icon::Previous,
                Action::Media(MediaKey::Previous),
                player.can_previous && !model.pending(Provider::Media),
            );
            bx += 27.0;
        }
        view.glyph_button(
            Rect::new(bx, y, 24.0, 26.0),
            r,
            playback_icon(player.playback),
            Action::Media(MediaKey::PlayPause),
            player.can_toggle && !model.pending(Provider::Media),
        );
        if buttons == 3 {
            view.glyph_button(
                Rect::new(bx + 27.0, y, 24.0, 26.0),
                r,
                Icon::Next,
                Action::Media(MediaKey::Next),
                player.can_next && !model.pending(Provider::Media),
            );
        }
    } else {
        let height = r.h.min(40.0);
        let label_y = r.y + (r.h - height) * 0.5;
        let clock_w = (width * 0.41).clamp(38.0, 100.0).min(width);
        view.center(
            Rect::new(x, label_y, clock_w, height),
            &model.time,
            22.0,
            WHITE,
        );
        if width >= 100.0 {
            view.fill(
                Rect::new(
                    x + clock_w + 4.0,
                    label_y + height * 0.28,
                    1.0,
                    height * 0.44,
                ),
                0.0,
                HAIRLINE,
            );
            view.center(
                Rect::new(x + clock_w + 11.0, label_y, width - clock_w - 12.0, height),
                date,
                14.0,
                WHITE,
            );
        }
    }
    view
}

fn playback_icon(playback: Playback) -> Icon {
    if playback == Playback::Playing {
        Icon::Pause
    } else {
        Icon::Play
    }
}

fn overview_header(view: &mut View, model: &Model, body: Rect, area: Rect) {
    let width = area.w.min(324.0);
    let pill = Rect::new(area.x + (area.w - width) * 0.5, area.y, width, 40.0);
    view.glass_tile(pill, 20.0, CALENDAR_GLASS);
    let clock_width = (width * 0.30).min(94.0);
    let divider = pill.x + clock_width + 5.0;
    let close = Rect::new(pill.x + width - 34.0, pill.y + 7.0, 26.0, 26.0);
    view.center(
        Rect::new(pill.x + 5.0, pill.y, clock_width, pill.h),
        &model.time,
        21.0,
        WHITE,
    );
    view.fill(
        Rect::new(divider, pill.y + 12.0, 1.0, 16.0),
        0.5,
        view.control_color(HAIRLINE),
    );
    let date = if model.fixture_banner {
        "Fixture data"
    } else if width < 275.0 {
        &model.date
    } else {
        &model.full_date
    };
    let date_x = divider + 10.0;
    view.text(
        Rect::new(date_x, pill.y, close.x - date_x - 4.0, pill.h),
        date,
        13.0,
        false,
        WHITE,
    );
    view.round_icon(close, Icon::Collapse, true, false);
    view.control(pill, body, Action::Toggle, true);
}

fn panel(model: &Model, size: [f32; 2]) -> View {
    let mut view = View {
        theme: model.config.appearance.theme,
        ..View::default()
    };
    let r = base_rect(model, size, true);
    let x = r.x + 16.0;
    let w = (r.w - 32.0).max(0.0);
    let header = Rect::new(x, r.y + 9.0, w, 44.0);
    let page = model.panel_page();
    if page == Panel::Media {
        return media_panel(view, model, r);
    }
    let is_overview = matches!(page, Panel::Overview | Panel::Closed);
    let title = match page {
        Panel::Closed | Panel::Overview => "",
        Panel::Network => "Network",
        Panel::Bluetooth => "Bluetooth",
        Panel::Calendar => "Calendar",
        Panel::Media => unreachable!(),
    };
    let content_top = if is_overview {
        overview_header(&mut view, model, r, header);
        57.0
    } else {
        let button_y = header.y + 7.0;
        view.glyph_button(
            Rect::new(x, button_y, 27.0, 28.0),
            r,
            Icon::Back,
            Action::Open(Panel::Overview),
            true,
        );
        view.text(
            Rect::new(x + 34.0, header.y, (w - 67.0).max(0.0), 31.0),
            title,
            20.0,
            true,
            WHITE,
        );
        let close = Rect::new(x + w - 28.0, button_y, 28.0, 28.0);
        view.round_icon(close, Icon::Collapse, true, false);
        view.control(close, r, Action::Toggle, true);
        view.fill(
            Rect::new(x, r.y + 57.0, w, 1.0),
            0.0,
            view.control_color(HAIRLINE),
        );
        63.0
    };
    let clip = Rect::new(
        x - 3.0,
        r.y + content_top,
        w + 6.0,
        (r.h - content_top - 16.0).max(0.0),
    );
    let scroll = model.scroll.max(0.0);
    let start_y = clip.y + 3.0 - scroll;
    view.draws.push(Draw::Clip(clip));
    let end = match page {
        Panel::Closed | Panel::Overview => overview(&mut view, model, clip, x, start_y, w),
        Panel::Network => network(&mut view, model, clip, x, start_y, w),
        Panel::Bluetooth => bluetooth(&mut view, model, clip, x, start_y, w),
        Panel::Calendar => calendar(&mut view, model, clip, x, start_y, w, true),
        Panel::Media => unreachable!(),
    };
    view.draws.push(Draw::Restore);
    view.max_scroll = (end - (clip.y + clip.h) + scroll + 2.0).max(0.0);
    if view.max_scroll > 1.0 && clip.h > 20.0 {
        let available = (clip.h - 26.0).max(1.0);
        view.fill(
            Rect::new(
                clip.x + clip.w + 1.0,
                clip.y + available * (scroll / view.max_scroll).clamp(0.0, 1.0),
                2.0,
                24.0,
            ),
            1.0,
            view.control_color(HAIRLINE),
        );
    }
    view.apply_focus(model.focus.as_ref());
    view
}

fn cover(view: &mut View, player: &Player, bounds: Rect) {
    if let Some(artwork) = &player.artwork {
        view.draws.push(Draw::Cover(bounds, artwork.clone()));
    } else {
        view.fill(bounds, 7.0, [0.15, 0.13, 0.09, 1.0]);
        view.draws.push(Draw::Icon(bounds, Icon::Note, WARM));
    }
}

fn track_time(seconds: u64) -> String {
    format!("{}:{:02}", seconds / 60, seconds % 60)
}

pub const PLAYBACK_FRAME: std::time::Duration = std::time::Duration::from_millis(40);

fn playback_mark(model: &Model, player: &Player, visible_on: Panel) -> Icon {
    let phase = (model.panel == visible_on && !model.config.appearance.reduced_motion).then(|| {
        let elapsed = model.now.saturating_duration_since(player.activity);
        ((elapsed.as_millis() / PLAYBACK_FRAME.as_millis()) % 24) as u8
    });
    Icon::PlaybackMark(phase)
}

fn media_panel(mut view: View, model: &Model, r: Rect) -> View {
    let vertical = r.h / 164.0;
    let y = |offset| r.y + offset * vertical;
    let right = r.x + r.w;
    let collapse = Rect::new(right - 35.0, y(8.0), 24.0, 24.0 * vertical);
    view.icon(collapse, Icon::Collapse, true);
    view.control(collapse, r, Action::Toggle, true);
    let systems_w = (r.w * 0.22).clamp(35.0, 70.0);
    let systems = Rect::new(
        right - systems_w - 12.0,
        y(118.0),
        systems_w,
        31.0 * vertical,
    );
    view.pill(systems, r, "Controls", Action::Open(Panel::Overview), true);

    if let Some(player) = model.panel_player() {
        let art_size = 51.0 * vertical;
        cover(
            &mut view,
            player,
            Rect::new(r.x + 18.0, y(20.0), art_size, art_size),
        );
        let label_x = r.x + 30.0 + art_size;
        let label_w = right - 45.0 - label_x;
        view.text(
            Rect::new(label_x, y(23.0), label_w, 23.0 * vertical),
            &player.title,
            15.0,
            true,
            WHITE,
        );
        view.text(
            Rect::new(label_x, y(46.0), label_w, 18.0 * vertical),
            status(model, Provider::Media).unwrap_or(&player.artist),
            12.0,
            false,
            MUTED,
        );
        if player.playback == Playback::Playing {
            view.draws.push(Draw::Icon(
                Rect::new(right - 39.0, y(40.0), 24.0, 20.0 * vertical),
                playback_mark(model, player, Panel::Media),
                WARM,
            ));
        }

        let enabled = !model.pending(Provider::Media);
        if player.length > 0 {
            let progress = player.progress(model.progress_now);
            let seconds = player.length as f64 / 1_000_000.0;
            view.center(
                Rect::new(r.x + 14.0, y(80.0), 42.0, 19.0 * vertical),
                &track_time((progress * seconds) as u64),
                10.0,
                MUTED,
            );
            view.center(
                Rect::new(right - 56.0, y(80.0), 42.0, 19.0 * vertical),
                &track_time(seconds as u64),
                10.0,
                MUTED,
            );
            let track = Rect::new(r.x + 62.0, y(80.0), (r.w - 124.0).max(0.0), 19.0 * vertical);
            let line = Rect::new(track.x, y(88.0), track.w, 4.0 * vertical);
            view.fill(line, 2.0, [1.0, 1.0, 1.0, 0.19]);
            view.fill(
                Rect {
                    w: line.w * progress as f32,
                    ..line
                },
                2.0,
                [0.91, 0.90, 0.86, 1.0],
            );
            view.control(
                track,
                r,
                Action::Seek,
                player.can_seek && player.track.is_some() && enabled,
            );
        }

        let center_x = r.x + r.w * 0.42;
        let spacing = (r.w * 0.115).min(42.0);
        let button_w = (spacing - 2.0).min(36.0);
        for (offset, icon, key, available) in [
            (
                -spacing,
                Icon::SkipBack,
                MediaKey::Previous,
                player.can_previous,
            ),
            (
                0.0,
                playback_icon(player.playback),
                MediaKey::PlayPause,
                player.can_toggle,
            ),
            (spacing, Icon::SkipForward, MediaKey::Next, player.can_next),
        ] {
            let button = Rect::new(
                center_x + offset - button_w * 0.5,
                y(111.0),
                button_w,
                43.0 * vertical,
            );
            view.icon(button, icon, enabled && available);
            view.control(button, r, Action::Media(key), enabled && available);
        }
    } else {
        view.center(
            Rect::new(r.x + 14.0, y(52.0), r.w - 28.0, 24.0 * vertical),
            "No active media",
            14.0,
            SUBTLE,
        );
    }
    view.apply_focus(model.focus.as_ref());
    view
}

fn status(model: &Model, provider: Provider) -> Option<&str> {
    if model.pending(provider) {
        Some("Working…")
    } else {
        model.errors.get(&provider).map(String::as_str)
    }
}

struct Connectivity<'a> {
    label: &'a str,
    hint: &'a str,
    icon: Icon,
    page: Panel,
    toggle: Action,
    power: Option<bool>,
    active: bool,
    colors: [[f64; 4]; 2],
}

fn connectivity(view: &mut View, clip: Rect, rect: Rect, item: Connectivity<'_>) {
    view.glass_tile(rect, 23.0, item.colors);
    let button = Rect::new(rect.x + 10.0, rect.y + 10.0, 36.0, 36.0);
    let text_x = button.x + button.w + 9.0;
    let right = rect.x + rect.w;
    let text_w = (right - text_x - 8.0).max(0.0);
    view.round_icon(button, item.icon, item.power.is_some(), item.active);
    view.text(
        Rect::new(text_x, rect.y + 8.0, text_w, 20.0),
        item.label,
        12.0,
        true,
        WHITE,
    );
    view.text(
        Rect::new(text_x, rect.y + 27.0, text_w, 17.0),
        item.hint,
        10.5,
        false,
        SUBTLE,
    );
    let detail = if item.power.is_some() {
        view.control(button, clip, item.toggle, true);
        let start = button.x + button.w + 2.0;
        Rect::new(start, rect.y, right - start, rect.h)
    } else {
        rect
    };
    view.control(detail, clip, Action::Open(item.page), true);
}

fn overview_media(view: &mut View, model: &Model, player: &Player, clip: Rect, rect: Rect) {
    view.glass_tile(rect, 23.0, MEDIA_GLASS);
    let right = rect.x + rect.w;
    cover(
        view,
        player,
        Rect::new(rect.x + 12.0, rect.y + 12.0, 40.0, 40.0),
    );
    let label = rect.x + 61.0;
    let label_width = (right - label - 12.0).max(0.0);
    view.text(
        Rect::new(label, rect.y + 11.0, label_width, 22.0),
        &player.title,
        13.0,
        true,
        WHITE,
    );
    view.text(
        Rect::new(label, rect.y + 32.0, label_width, 17.0),
        status(model, Provider::Media).unwrap_or(&player.artist),
        11.0,
        false,
        SUBTLE,
    );
    let ready = !model.pending(Provider::Media);
    if player.length > 0 {
        view.slider(
            Rect::new(rect.x + 17.0, rect.y + 58.0, rect.w - 34.0, 18.0),
            clip,
            player.progress(model.progress_now),
            Action::Seek,
            ready && player.can_seek && player.track.is_some(),
        );
    }
    let step = (rect.w / 4.0).min(46.0);
    let center = rect.x + rect.w * 0.5;
    for (offset, key, icon, available) in [
        (
            -step,
            MediaKey::Previous,
            Icon::SkipBack,
            player.can_previous,
        ),
        (
            0.0,
            MediaKey::PlayPause,
            playback_icon(player.playback),
            player.can_toggle,
        ),
        (step, MediaKey::Next, Icon::SkipForward, player.can_next),
    ] {
        let enabled = ready && available;
        let button = Rect::new(center + offset - 15.0, rect.y + 80.0, 30.0, 30.0);
        view.round_icon(button, icon, enabled, enabled && key == MediaKey::PlayPause);
        view.control(button, clip, Action::Media(key), enabled);
    }
}

fn overview_sound(view: &mut View, model: &Model, clip: Rect, rect: Rect) {
    view.glass_tile(rect, 23.0, SOUND_GLASS);
    let audio = model.audio.value();
    let available = model.audio.available().is_some();
    let ready = available && !model.pending(Provider::Audio);
    let muted = audio.is_some_and(|a| a.muted);
    let right = rect.x + rect.w;
    let y = rect.y;
    let x = rect.x;
    view.text(
        Rect::new(x + 14.0, y + 7.0, 49.0, 22.0),
        "Sound",
        13.0,
        true,
        WHITE,
    );
    view.text(
        Rect::new(x + 66.0, y + 7.0, (rect.w - 124.0).max(0.0), 22.0),
        status(model, Provider::Audio)
            .unwrap_or_else(|| audio.map_or(model.audio.label(), |a| a.sink.as_str())),
        11.0,
        false,
        SUBTLE,
    );
    let button = Rect::new(x + 12.0, y + 34.0, 32.0, 32.0);
    view.round_icon(
        button,
        if muted { Icon::Muted } else { Icon::Volume },
        ready,
        ready && muted,
    );
    view.control(button, clip, Action::Mute, ready);
    let slider = Rect::new(x + 58.0, y + 35.0, (rect.w - 78.0).max(0.0), 30.0);
    let rail = Rect::new(slider.x, y + 46.0, slider.w, 8.0);
    view.fill(rail, 4.0, view.control_color([0.69, 0.84, 1.0, 0.26]));
    if let Some(audio) = audio {
        view.text(
            Rect::new(right - 52.0, y + 7.0, 40.0, 22.0),
            &format!("{:.0}%", audio.volume * 100.0),
            11.0,
            true,
            WHITE,
        );
        let filled =
            slider.w * (audio.volume / model.config.audio.max_volume).clamp(0.0, 1.0) as f32;
        view.fill(
            Rect { w: filled, ..rail },
            4.0,
            view.control_color(if available {
                [0.75, 0.91, 1.0, 1.0]
            } else {
                MUTED
            }),
        );
        if available && slider.w > 0.0 {
            view.fill(
                Rect::new(slider.x + filled - 7.0, y + 43.0, 14.0, 14.0),
                7.0,
                WHITE,
            );
        }
        view.control(slider, clip, Action::Volume, available);
    }
}

fn overview(view: &mut View, model: &Model, clip: Rect, x: f32, mut y: f32, w: f32) -> f32 {
    let player = model.panel_player();
    let side_by_side = player.is_some() && w >= 330.0;
    let stacked = side_by_side || w < 254.0;
    let half = ((w - 8.0) * 0.5).max(0.0);
    let tile_width = if stacked && !side_by_side { w } else { half };
    let net = model.network.value();
    let bt = model.bluetooth.value();
    connectivity(
        view,
        clip,
        Rect::new(x, y, tile_width, 56.0),
        Connectivity {
            label: "Network",
            hint: status(model, Provider::Network)
                .unwrap_or_else(|| net.map_or(model.network.label(), |n| n.connection.as_str())),
            icon: Icon::Wifi,
            page: Panel::Network,
            toggle: Action::Wifi,
            active: net.is_some_and(|n| n.wifi),
            colors: NETWORK_GLASS,
            power: model
                .network
                .available()
                .filter(|n| n.hardware_enabled && !model.pending(Provider::Network))
                .map(|n| n.wifi),
        },
    );
    connectivity(
        view,
        clip,
        if stacked {
            Rect::new(x, y + 64.0, tile_width, 56.0)
        } else {
            Rect::new(x + half + 8.0, y, tile_width, 56.0)
        },
        Connectivity {
            label: "Bluetooth",
            hint: status(model, Provider::Bluetooth).unwrap_or_else(|| {
                bt.map_or(model.bluetooth.label(), |b| {
                    if !b.powered {
                        "Powered off"
                    } else {
                        b.devices
                            .iter()
                            .find(|d| d.connected)
                            .map_or("No device connected", |d| d.name.as_str())
                    }
                })
            }),
            icon: Icon::Bluetooth,
            page: Panel::Bluetooth,
            toggle: Action::Bluetooth,
            active: bt.is_some_and(|b| b.powered),
            colors: BLUETOOTH_GLASS,
            power: model
                .bluetooth
                .available()
                .filter(|_| !model.pending(Provider::Bluetooth))
                .map(|b| b.powered),
        },
    );
    let next_row = y + if stacked { 128.0 } else { 64.0 };
    if let Some(player) = player {
        let media = if side_by_side {
            Rect::new(x + half + 8.0, y, half, 120.0)
        } else {
            Rect::new(x, next_row, w, 120.0)
        };
        overview_media(view, model, player, clip, media);
        y = media.y + media.h + 8.0;
    } else {
        y = next_row;
    }
    overview_sound(view, model, clip, Rect::new(x, y, w, 76.0));
    y += 84.0;
    y = calendar(view, model, clip, x, y, w, false);
    if let Some(Some(battery)) = model.battery.value() {
        view.text(
            Rect::new(x + 9.0, y + 2.0, w - 18.0, 24.0),
            &format!(
                "Battery {:.0}%{}",
                battery.percent,
                if battery.charging { " · Charging" } else { "" }
            ),
            11.0,
            false,
            SUBTLE,
        );
        y += 28.0;
    }
    y
}

fn network(view: &mut View, model: &Model, clip: Rect, x: f32, mut y: f32, w: f32) -> f32 {
    let Some(network) = model.network.value() else {
        view.text(
            Rect::new(x, y, w, 26.0),
            model.network.label(),
            13.0,
            false,
            SUBTLE,
        );
        return y + 26.0;
    };
    let ready = model.network.available().is_some() && !model.pending(Provider::Network);
    view.text(
        Rect::new(x + 5.0, y, w - 105.0, 37.0),
        &network.connection,
        14.0,
        true,
        WHITE,
    );
    view.pill(
        Rect::new(x + w - 93.0, y + 4.0, 93.0, 29.0),
        clip,
        if network.wifi {
            "Wi-Fi on"
        } else {
            "Wi-Fi off"
        },
        Action::Wifi,
        ready && network.hardware_enabled,
    );
    y += 39.0;
    view.pill(
        Rect::new(x, y, (w * 0.49).max(0.0), 32.0),
        clip,
        "Scan nearby",
        Action::Scan,
        ready && network.wifi && network.wifi_device.is_some(),
    );
    view.pill(
        Rect::new(x + w * 0.51, y, (w * 0.49).max(0.0), 32.0),
        clip,
        "Disconnect Wi-Fi",
        Action::Disconnect,
        ready && network.active.is_some(),
    );
    y += 37.0;
    if let Some(message) = status(model, Provider::Network) {
        view.text(
            Rect::new(x + 5.0, y, w - 10.0, 25.0),
            message,
            11.0,
            false,
            SUBTLE,
        );
        y += 26.0;
    }
    view.text(
        Rect::new(x + 5.0, y, w - 10.0, 23.0),
        "Saved networks",
        12.0,
        true,
        WHITE,
    );
    y += 26.0;
    if network.profiles.is_empty() {
        view.text(
            Rect::new(x + 5.0, y, w - 10.0, 22.0),
            "No saved Wi-Fi networks",
            11.0,
            false,
            SUBTLE,
        );
        y += 24.0;
    }
    for profile in &network.profiles {
        let rect = Rect::new(x, y, w, 34.0);
        view.fill(rect, 9.0, view.control_color(TILE));
        view.text(
            Rect::new(x + 9.0, y, w - 90.0, 34.0),
            &profile.name,
            12.0,
            false,
            WHITE,
        );
        let active = network.active_profile.as_ref() == Some(&profile.path);
        view.pill(
            Rect::new(x + w - 77.0, y + 4.0, 72.0, 26.0),
            clip,
            if active { "Connected" } else { "Connect" },
            Action::Activate(profile.path.clone()),
            ready
                && !active
                && !network.connecting
                && network.wifi
                && network.wifi_device.is_some(),
        );
        y += 39.0;
    }
    if !network.access_points.is_empty() {
        view.text(
            Rect::new(x + 5.0, y, w - 10.0, 23.0),
            "Nearby networks",
            12.0,
            true,
            WHITE,
        );
        y += 24.0;
        for name in &network.access_points {
            view.text(
                Rect::new(x + 9.0, y, w - 18.0, 23.0),
                name,
                12.0,
                false,
                SUBTLE,
            );
            y += 23.0;
        }
    }
    view.text(
        Rect::new(x + 5.0, y, w - 10.0, 24.0),
        "Add new networks in your system network manager.",
        10.5,
        false,
        SUBTLE,
    );
    y + 24.0
}

fn bluetooth(view: &mut View, model: &Model, clip: Rect, x: f32, mut y: f32, w: f32) -> f32 {
    let Some(bt) = model.bluetooth.value() else {
        view.text(
            Rect::new(x, y, w, 26.0),
            model.bluetooth.label(),
            13.0,
            false,
            SUBTLE,
        );
        return y + 26.0;
    };
    let ready = model.bluetooth.available().is_some() && !model.pending(Provider::Bluetooth);
    view.text(
        Rect::new(x + 5.0, y, w - 101.0, 34.0),
        "Paired devices",
        13.0,
        true,
        WHITE,
    );
    view.pill(
        Rect::new(x + w - 90.0, y + 3.0, 90.0, 29.0),
        clip,
        if bt.powered { "Power on" } else { "Power off" },
        Action::Bluetooth,
        ready,
    );
    y += 42.0;
    if let Some(message) = status(model, Provider::Bluetooth) {
        view.text(
            Rect::new(x + 5.0, y, w - 10.0, 25.0),
            message,
            11.0,
            false,
            SUBTLE,
        );
        y += 26.0;
    }
    if bt.devices.is_empty() {
        view.text(
            Rect::new(x + 5.0, y, w - 10.0, 25.0),
            "No paired devices",
            11.0,
            false,
            SUBTLE,
        );
        y += 26.0;
    }
    for device in &bt.devices {
        view.fill(Rect::new(x, y, w, 34.0), 9.0, view.control_color(TILE));
        view.text(
            Rect::new(x + 9.0, y, w - 94.0, 34.0),
            &device.name,
            12.0,
            false,
            WHITE,
        );
        view.pill(
            Rect::new(x + w - 86.0, y + 4.0, 81.0, 26.0),
            clip,
            if device.connected {
                "Disconnect"
            } else {
                "Connect"
            },
            Action::Device(device.path.clone()),
            ready && bt.powered,
        );
        y += 39.0;
    }
    view.text(
        Rect::new(x + 5.0, y, w - 10.0, 24.0),
        "Pair new devices in your system Bluetooth manager.",
        10.5,
        false,
        SUBTLE,
    );
    y + 24.0
}

pub fn month_days(month: NaiveDate, week_start: WeekStart) -> [Option<NaiveDate>; 42] {
    let offset = match week_start {
        WeekStart::Monday => month.weekday().num_days_from_monday(),
        WeekStart::Sunday => month.weekday().num_days_from_sunday(),
    };
    std::array::from_fn(|i| {
        (i as u32)
            .checked_sub(offset)
            .and_then(|day| month.with_day(day + 1))
    })
}

fn calendar(
    view: &mut View,
    model: &Model,
    clip: Rect,
    x: f32,
    mut y: f32,
    w: f32,
    detail: bool,
) -> f32 {
    let day_height = if detail { 30.0 } else { 22.0 };
    let dates = month_days(model.month, model.config.clock.week_start);
    let weeks = dates.iter().rposition(Option::is_some).unwrap_or(34) / 7 + 1;
    let height = 50.0 + weeks as f32 * day_height;
    let tile = Rect::new(x, y, w, height);
    if detail {
        view.fill(tile, 14.0, view.control_color(TILE));
    } else {
        view.glass_tile(tile, 23.0, CALENDAR_GLASS);
    }
    let title = model
        .month
        .format_localized("%B %Y", model.locale)
        .to_string();
    let title_bounds = Rect::new(x + 9.0, y + 1.0, (w - 105.0).max(0.0), 28.0);
    view.text(title_bounds, &title, 13.0, true, WHITE);
    if !detail {
        let button = Rect::new(x + w - 89.0, y + 4.0, 24.0, 23.0);
        view.glyph_button(
            button,
            clip,
            Icon::Calendar,
            Action::Open(Panel::Calendar),
            true,
        );
    }
    view.glyph_button(
        Rect::new(x + w - 60.0, y + 4.0, 24.0, 23.0),
        clip,
        Icon::Back,
        Action::Month(-1),
        true,
    );
    view.glyph_button(
        Rect::new(x + w - 32.0, y + 4.0, 24.0, 23.0),
        clip,
        Icon::Next,
        Action::Month(1),
        true,
    );
    let weekday_reference = match model.config.clock.week_start {
        WeekStart::Monday => NaiveDate::from_ymd_opt(2024, 1, 1).unwrap(),
        WeekStart::Sunday => NaiveDate::from_ymd_opt(2023, 12, 31).unwrap(),
    };
    let column = ((w - 12.0) / 7.0).max(1.0);
    for i in 0..7 {
        let day = (weekday_reference + chrono::Days::new(i))
            .format_localized("%a", model.locale)
            .to_string();
        view.center(
            Rect::new(x + 6.0 + i as f32 * column, y + 29.0, column, 17.0),
            &day,
            10.0,
            MUTED,
        );
    }
    for (i, date) in dates.into_iter().enumerate() {
        if let Some(date) = date {
            let px = x + 6.0 + (i % 7) as f32 * column;
            let py = y + 46.0 + (i / 7) as f32 * day_height;
            let rect = Rect::new(px, py, column, day_height);
            let today = date == model.wall.date_naive();
            if today {
                let badge = (day_height - 2.0).min(column);
                view.fill(
                    Rect::new(px + (column - badge) * 0.5, py + 1.0, badge, badge),
                    f64::from(badge) * 0.5,
                    view.control_color(ACCENT),
                );
            }
            view.center(
                rect,
                &date.day().to_string(),
                11.0,
                if today {
                    view.control_color([0.025, 0.09, 0.12, 1.0])
                } else {
                    WHITE
                },
            );
        }
    }
    y += height + 5.0;
    if detail
        || model
            .agenda
            .value()
            .is_some_and(|events| !events.is_empty())
    {
        for event in model
            .agenda
            .value()
            .into_iter()
            .flatten()
            .filter(|e| detail || e.date >= model.wall.date_naive())
            .take(if detail { 64 } else { 2 })
        {
            let text = format!(
                "{} · {}{}",
                event.date.format("%b %d"),
                event
                    .time
                    .as_ref()
                    .map(|t| format!("{t}  "))
                    .unwrap_or_default(),
                event.title
            );
            view.text(
                Rect::new(x + 6.0, y, (w - 12.0).max(0.0), 24.0),
                &text,
                11.0,
                false,
                SUBTLE,
            );
            y += 24.0;
        }
        if detail && !model.config.calendar.files.is_empty() && !model.agenda.label().is_empty() {
            view.text(
                Rect::new(x + 6.0, y, (w - 12.0).max(0.0), 24.0),
                model.agenda.label(),
                11.0,
                false,
                SUBTLE,
            );
            y += 24.0;
        }
    }
    y
}

#[link(name = "pangocairo-1.0")]
unsafe extern "C" {
    fn pango_cairo_create_layout(context: *mut cairo::ffi::cairo_t)
    -> *mut pango::ffi::PangoLayout;
    fn pango_cairo_show_layout(
        context: *mut cairo::ffi::cairo_t,
        layout: *mut pango::ffi::PangoLayout,
    );
    fn pango_cairo_layout_path(
        context: *mut cairo::ffi::cairo_t,
        layout: *mut pango::ffi::PangoLayout,
    );
}

pub fn rasterize(
    view: &View,
    logical: [f32; 2],
    size: [u32; 2],
    appearance: &Appearance,
) -> Result<Vec<u8>> {
    let mut image = ImageSurface::create(Format::ARgb32, size[0] as i32, size[1] as i32)?;
    let stride = image.stride() as usize;
    {
        let context = Cairo::new(&image)?;
        context.scale(
            f64::from(size[0]) / f64::from(logical[0]),
            f64::from(size[1]) / f64::from(logical[1]),
        );
        // PangoCairo returns an owned GObject and takes a borrowed, live cairo context.
        let layout: pango::Layout =
            unsafe { from_glib_full(pango_cairo_create_layout(context.to_raw_none())) };
        layout.set_single_paragraph_mode(true);
        layout.set_ellipsize(pango::EllipsizeMode::End);
        let mut font = pango::FontDescription::new();
        font.set_family(&appearance.font_family);
        for draw in &view.draws {
            match draw {
                Draw::Text {
                    bounds,
                    text,
                    size,
                    strong,
                    centered,
                    color,
                } if bounds.w > 2.0 && bounds.h > 2.0 => {
                    let Rect { x, y, w, h } = *bounds;
                    context.save()?;
                    rectangle(&context, *bounds);
                    context.clip();
                    font.set_absolute_size(*size * f64::from(pango::SCALE));
                    font.set_weight(if *strong {
                        pango::Weight::Semibold
                    } else {
                        pango::Weight::Normal
                    });
                    layout.set_font_description(Some(&font));
                    layout.set_alignment(if *centered {
                        pango::Alignment::Center
                    } else {
                        pango::Alignment::Left
                    });
                    layout.set_width((f64::from(w) * f64::from(pango::SCALE)) as i32);
                    layout.set_text(&text.replace('\0', ""));
                    let (_, text_h) = layout.pixel_size();
                    let baseline = f64::from(y) + (f64::from(h) - f64::from(text_h)) / 2.0;
                    context.move_to(f64::from(x), baseline);
                    let glow = appearance.neon_text && color[1] > 0.6;
                    if color[1] > 0.6 {
                        // Keep fine text readable when the compositor composites over white.
                        // Both handles are live and borrowed for the synchronous Pango call.
                        unsafe {
                            pango_cairo_layout_path(context.to_raw_none(), layout.to_glib_none().0)
                        };
                        context.set_line_join(cairo::LineJoin::Round);
                        if glow {
                            let intensity = color[3] * if *strong { 1.0 } else { 0.7 };
                            for (width, opacity) in [(7.0, 0.09), (4.5, 0.19), (2.5, 0.35)] {
                                source(&context, [0.12, 0.82, 1.0, opacity * intensity]);
                                context.set_line_width(width);
                                context.stroke_preserve()?;
                            }
                        }
                        source(
                            &context,
                            [0.012, 0.024, 0.042, if glow { 0.44 } else { 0.66 }],
                        );
                        context.set_line_width(1.6);
                        context.stroke()?;
                        context.move_to(f64::from(x), baseline);
                    }
                    source(
                        &context,
                        if glow {
                            [
                                color[0] * 0.81,
                                (color[1] + 0.08).min(1.0),
                                color[2],
                                color[3],
                            ]
                        } else {
                            *color
                        },
                    );
                    // Both pointers remain valid for the duration of this synchronous draw call.
                    unsafe {
                        pango_cairo_show_layout(context.to_raw_none(), layout.to_glib_none().0)
                    };
                    context.restore()?;
                }
                Draw::Text { .. } => {}
                Draw::Fill(bounds, radius, color) => {
                    rounded(&context, *bounds, *radius);
                    source(&context, *color);
                    context.fill()?;
                }
                Draw::GlassTile(bounds, radius, colors) => {
                    draw_glass_tile(&context, *bounds, *radius, *colors, true)?;
                }
                Draw::LauncherGlass(bounds, radius) => {
                    if bounds.w > 1.0 && bounds.h > 1.0 {
                        let colors = [[0.15, 0.155, 0.17, 0.97], [0.095, 0.10, 0.115, 0.96]];
                        draw_glass_tile(&context, *bounds, *radius, colors, false)?;
                    }
                }
                Draw::Stroke(bounds, radius, color) => {
                    rounded(
                        &context,
                        Rect::new(
                            bounds.x + 1.0,
                            bounds.y + 1.0,
                            bounds.w - 2.0,
                            bounds.h - 2.0,
                        ),
                        *radius,
                    );
                    source(&context, *color);
                    context.set_line_width(1.5);
                    context.stroke()?;
                }
                Draw::Icon(bounds, icon, color) => draw_icon(&context, *bounds, *icon, *color)?,
                Draw::Cover(bounds, artwork) => draw_cover(&context, *bounds, artwork)?,
                Draw::Clip(bounds) => {
                    context.save()?;
                    rectangle(&context, *bounds);
                    context.clip();
                }
                Draw::Restore => context.restore()?,
            }
        }
        context.status()?;
    }
    let buffer = image.data().context("reading shaped content plane")?;
    let width = size[0] as usize;
    let mut rgba = Vec::with_capacity(width * size[1] as usize * 4);
    for row in buffer.chunks_exact(stride) {
        for bytes in row[..width * 4].as_chunks::<4>().0 {
            let argb = u32::from_ne_bytes(*bytes);
            rgba.extend([
                (argb >> 16) as u8,
                (argb >> 8) as u8,
                argb as u8,
                (argb >> 24) as u8,
            ]);
        }
    }
    Ok(rgba)
}

fn draw_glass_tile(
    context: &Cairo,
    bounds: Rect,
    radius: f64,
    colors: [[f64; 4]; 2],
    polished: bool,
) -> Result<()> {
    let gradient = LinearGradient::new(
        bounds.x.into(),
        bounds.y.into(),
        f64::from(bounds.x + bounds.w * 0.72),
        f64::from(bounds.y + bounds.h),
    );
    for (offset, [r, g, b, a]) in [0.0, 1.0].into_iter().zip(colors) {
        gradient.add_color_stop_rgba(offset, r, g, b, a);
    }
    let rim_gradient = || {
        LinearGradient::new(
            bounds.x.into(),
            bounds.y.into(),
            f64::from(bounds.x + bounds.w),
            f64::from(bounds.y + bounds.h),
        )
    };
    let edges = rim_gradient();
    let rim = if polished { 1.0 } else { 0.45 };
    edges.add_color_stop_rgba(0.0, 0.98, 0.99, 1.0, 0.82 * rim);
    edges.add_color_stop_rgba(0.20, 0.94, 0.96, 1.0, 0.52 * rim);
    edges.add_color_stop_rgba(0.51, 0.94, 0.96, 1.0, 0.10);
    edges.add_color_stop_rgba(0.78, 0.91, 0.94, 1.0, 0.29);
    edges.add_color_stop_rgba(1.0, 0.98, 0.99, 1.0, 0.72 * rim);
    rounded(
        context,
        Rect::new(
            bounds.x + 0.5,
            bounds.y + 0.5,
            bounds.w - 1.0,
            bounds.h - 1.0,
        ),
        radius,
    );
    context.set_source(&gradient)?;
    context.fill_preserve()?;
    context.set_source(&edges)?;
    context.set_line_width(1.0);
    context.stroke()?;
    if polished && bounds.w > 8.0 && bounds.h > 8.0 {
        let bevel = rim_gradient();
        bevel.add_color_stop_rgba(0.0, 0.91, 0.94, 1.0, 0.30);
        bevel.add_color_stop_rgba(0.24, 0.83, 0.88, 1.0, 0.08);
        bevel.add_color_stop_rgba(0.52, 0.83, 0.88, 1.0, 0.0);
        bevel.add_color_stop_rgba(0.82, 0.83, 0.88, 1.0, 0.07);
        bevel.add_color_stop_rgba(1.0, 0.91, 0.94, 1.0, 0.23);
        rounded(
            context,
            Rect::new(
                bounds.x + 2.5,
                bounds.y + 2.5,
                bounds.w - 5.0,
                bounds.h - 5.0,
            ),
            radius - 2.0,
        );
        context.set_source(&bevel)?;
        context.set_line_width(3.0);
        context.stroke()?;
    }
    Ok(())
}

fn draw_cover(context: &Cairo, bounds: Rect, artwork: &Artwork) -> Result<()> {
    let image = ImageSurface::create_for_data(
        artwork.argb.clone(),
        Format::ARgb32,
        artwork.width as i32,
        artwork.height as i32,
        (artwork.width * 4) as i32,
    )?;
    let scale = (f64::from(bounds.w) / f64::from(artwork.width))
        .max(f64::from(bounds.h) / f64::from(artwork.height));
    context.save()?;
    rounded(context, bounds, 8.0);
    context.clip();
    context.translate(
        f64::from(bounds.x + bounds.w * 0.5) - f64::from(artwork.width) * scale * 0.5,
        f64::from(bounds.y + bounds.h * 0.5) - f64::from(artwork.height) * scale * 0.5,
    );
    context.scale(scale, scale);
    context.set_source_surface(&image, 0.0, 0.0)?;
    context.paint()?;
    context.restore()?;
    Ok(())
}

fn source(context: &Cairo, [r, g, b, a]: [f64; 4]) {
    context.set_source_rgba(r, g, b, a);
}

fn rectangle(context: &Cairo, r: Rect) {
    context.rectangle(r.x.into(), r.y.into(), r.w.into(), r.h.into());
}

fn rounded(context: &Cairo, r: Rect, radius: f64) {
    let (x, y, w, h) = (
        f64::from(r.x),
        f64::from(r.y),
        f64::from(r.w),
        f64::from(r.h),
    );
    let p = std::f64::consts::FRAC_PI_2;
    let d = radius.min(w.min(h) / 2.0).max(0.0);
    context.new_sub_path();
    if d == 0.0 {
        rectangle(context, r);
        return;
    }
    context.arc(x + w - d, y + d, d, -p, 0.0);
    context.arc(x + w - d, y + h - d, d, 0.0, p);
    context.arc(x + d, y + h - d, d, p, 2.0 * p);
    context.arc(x + d, y + d, d, 2.0 * p, 3.0 * p);
    context.close_path();
}

fn draw_icon(c: &Cairo, r: Rect, icon: Icon, color: [f64; 4]) -> Result<()> {
    c.save()?;
    c.translate(f64::from(r.x + r.w * 0.5), f64::from(r.y + r.h * 0.5));
    if matches!(
        icon,
        Icon::Document | Icon::Globe | Icon::Terminal | Icon::Gamepad | Icon::LauncherNote
    ) || icon == Icon::AppGrid && r.w > 28.0 && r.w == r.h
    {
        let scale = f64::from(r.w.min(r.h) / 30.0);
        c.scale(scale, scale);
    } else if matches!(icon, Icon::SkipBack | Icon::SkipForward)
        || matches!(icon, Icon::Play | Icon::Pause) && r.h > 35.0
    {
        c.scale(1.45, 1.45);
    }
    let line = |points: &[(f64, f64)]| {
        if let Some((&(x, y), tail)) = points.split_first() {
            c.move_to(x, y);
            for &(x, y) in tail {
                c.line_to(x, y);
            }
        }
    };
    c.set_line_width(1.45);
    c.set_line_cap(cairo::LineCap::Round);
    c.set_line_join(cairo::LineJoin::Round);
    source(c, color);
    match icon {
        Icon::AppGrid => {
            for x in [-6.0, 1.5] {
                for y in [-6.0, 1.5] {
                    c.rectangle(x, y, 4.5, 4.5);
                }
            }
        }
        Icon::Document => {
            line(&[
                (-5.0, 7.0),
                (-5.0, -7.0),
                (1.0, -7.0),
                (5.0, -3.0),
                (5.0, 7.0),
                (-5.0, 7.0),
            ]);
            line(&[(1.0, -7.0), (1.0, -3.0), (5.0, -3.0)]);
            line(&[(-2.0, 1.0), (2.0, 1.0)]);
            line(&[(-2.0, 4.0), (2.0, 4.0)]);
        }
        Icon::Globe => {
            let tau = std::f64::consts::TAU;
            c.arc(0.0, 0.0, 7.0, 0.0, tau);
            c.new_sub_path();
            c.save()?;
            c.scale(0.47, 1.0);
            c.arc(0.0, 0.0, 7.0, 0.0, tau);
            c.restore()?;
            line(&[(-7.0, 0.0), (7.0, 0.0)]);
        }
        Icon::Terminal => {
            c.rectangle(-8.0, -6.0, 16.0, 12.0);
            line(&[(-5.0, -2.0), (-2.0, 0.0), (-5.0, 2.0)]);
            line(&[(0.0, 2.0), (4.0, 2.0)]);
        }
        Icon::Gamepad => {
            line(&[
                (-5.0, -5.0),
                (5.0, -5.0),
                (8.0, 2.0),
                (7.0, 5.0),
                (4.0, 2.0),
                (-4.0, 2.0),
                (-7.0, 5.0),
                (-8.0, 2.0),
                (-5.0, -5.0),
            ]);
            line(&[(-5.0, -1.5), (-1.0, -1.5)]);
            line(&[(-3.0, -3.5), (-3.0, 0.5)]);
            line(&[(2.0, -1.5), (2.4, -1.5)]);
            line(&[(4.6, -1.5), (5.0, -1.5)]);
        }
        Icon::Search => {
            c.arc(-2.0, -2.0, 5.5, 0.0, std::f64::consts::TAU);
            c.new_sub_path();
            line(&[(2.0, 2.0), (7.0, 7.0)]);
        }
        Icon::Close => {
            line(&[(-4.0, -4.0), (4.0, 4.0)]);
            line(&[(4.0, -4.0), (-4.0, 4.0)]);
        }
        Icon::Back => line(&[(2.0, -5.0), (-3.0, 0.0), (2.0, 5.0)]),
        Icon::Collapse => line(&[(-5.0, 2.0), (0.0, -3.0), (5.0, 2.0)]),
        Icon::Next => line(&[(-3.0, -5.0), (2.0, 0.0), (-3.0, 5.0)]),
        Icon::Previous => {
            line(&[(3.0, -4.0), (-1.0, 0.0), (3.0, 4.0), (3.0, -4.0)]);
            line(&[(-4.0, -4.0), (-4.0, 4.0)]);
        }
        Icon::SkipBack | Icon::SkipForward => {
            let direction = if icon == Icon::SkipBack { -1.0 } else { 1.0 };
            for offset in [-5.0, 0.0] {
                line(&[
                    (offset * direction, -4.5),
                    ((offset + 5.5) * direction, 0.0),
                    (offset * direction, 4.5),
                ]);
                c.close_path();
            }
            c.fill()?;
        }
        Icon::PlaybackMark(phase) => {
            for (index, (x, resting)) in
                [(-7.0, 2.0), (-3.5, 5.2), (0.0, 3.2), (3.5, 4.5), (7.0, 2.5)]
                    .into_iter()
                    .enumerate()
            {
                let height = phase.map_or(resting, |step| {
                    let angle = f64::from(step) * std::f64::consts::TAU / 24.0;
                    let wave = (angle * (1 + index % 2) as f64 + index as f64 * 1.7).sin();
                    1.5 + (resting * 0.6 + 0.8) * (1.0 + wave) * 0.5
                });
                line(&[(x, -height), (x, height)]);
            }
        }
        Icon::Play => {
            line(&[(-3.0, -5.0), (5.0, 0.0), (-3.0, 5.0)]);
            c.close_path();
            c.fill()?;
        }
        Icon::Pause => {
            line(&[(-2.2, -4.3), (-2.2, 4.3)]);
            line(&[(2.2, -4.3), (2.2, 4.3)]);
        }
        Icon::Wifi => {
            for radius in [10.0, 7.0, 4.0] {
                c.new_sub_path();
                c.arc(0.0, 6.0, radius, 3.95, 5.47);
            }
            c.new_sub_path();
            c.arc(0.0, 5.0, 0.65, 0.0, std::f64::consts::TAU);
        }
        Icon::Bluetooth => line(&[
            (-4.0, -3.5),
            (4.5, 3.8),
            (0.0, 7.0),
            (0.0, -7.0),
            (4.5, -3.6),
            (-4.0, 3.8),
        ]),
        Icon::Volume | Icon::Muted => {
            line(&[
                (-6.0, -2.5),
                (-3.0, -2.5),
                (0.0, -5.0),
                (0.0, 5.0),
                (-3.0, 2.5),
                (-6.0, 2.5),
                (-6.0, -2.5),
            ]);
            if icon == Icon::Muted {
                line(&[(3.0, -2.0), (6.0, 2.0)]);
                line(&[(6.0, -2.0), (3.0, 2.0)]);
            } else {
                for radius in [3.3, 6.1] {
                    c.new_sub_path();
                    c.arc(0.0, 0.0, radius, -0.75, 0.75);
                }
            }
        }
        Icon::Calendar => {
            rounded(c, Rect::new(-6.0, -5.0, 12.0, 11.0), 2.0);
            line(&[(-5.5, -1.0), (5.5, -1.0)]);
            line(&[(-2.5, -6.0), (-2.5, -3.5)]);
            line(&[(2.5, -6.0), (2.5, -3.5)]);
        }
        Icon::Note | Icon::LauncherNote => {
            line(&[(-2.0, 4.0), (-2.0, -5.0), (5.0, -7.0), (5.0, 2.0)]);
            c.new_sub_path();
            c.arc(-4.0, 4.0, 2.0, 0.0, std::f64::consts::TAU);
            c.new_sub_path();
            c.arc(3.0, 2.0, 2.0, 0.0, std::f64::consts::TAU);
        }
    }
    c.stroke()?;
    c.restore()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        config::Config,
        demo::{self, State},
        geometry::{Motion, pixels},
    };
    use chrono::{Local, TimeZone};

    #[test]
    fn playback_bars_animate_only_in_the_visible_playing_view() {
        let mut config = Config::default();
        config.appearance.theme = Theme::Black;
        let mut model = demo::fixture(
            config,
            State::Media,
            Local.with_ymd_and_hms(2026, 3, 20, 9, 41, 0).unwrap(),
        );
        let size = [468.0, 572.0];
        let compact = build(&model, size).compact;
        assert!(compact.animates_playback());
        model.now += PLAYBACK_FRAME;
        assert_ne!(compact, build(&model, size).compact);

        model.act(Action::Toggle, 0.0);
        let views = build(&model, size);
        assert!(!views.compact.animates_playback());
        assert!(views.panel.animates_playback());
        model.now += PLAYBACK_FRAME;
        assert_ne!(views.panel, build(&model, size).panel);

        model.config.appearance.reduced_motion = true;
        let panel = build(&model, size).panel;
        assert!(!panel.animates_playback());
        model.now += PLAYBACK_FRAME;
        assert_eq!(panel, build(&model, size).panel);

        model.config.appearance.reduced_motion = false;
        let mut player = model.panel_player().unwrap().clone();
        player.playback = Playback::Paused;
        model.notify(crate::model::Event::Players(
            crate::model::Status::Available(vec![player]),
        ));
        assert!(!build(&model, size).panel.animates_playback());
        model.act(Action::Toggle, 0.0);
        assert!(!build(&model, size).compact.animates_playback());
    }

    #[test]
    fn control_center_uses_charcoal_tiles_in_dark_themes() {
        for theme in [Theme::Default, Theme::Dark, Theme::Black] {
            let mut config = Config::default();
            config.appearance.theme = theme;
            let model = demo::fixture(
                config,
                State::Overview,
                Local.with_ymd_and_hms(2026, 3, 20, 9, 41, 0).unwrap(),
            );
            let panel = build(&model, [468.0, 572.0]).panel;
            let colors: Vec<_> = panel
                .draws
                .iter()
                .filter_map(|draw| match draw {
                    Draw::GlassTile(_, _, colors) => Some(*colors),
                    _ => None,
                })
                .collect();
            assert_eq!(colors.len(), 6);
            if theme == Theme::Default {
                assert_eq!(colors[1], NETWORK_GLASS);
                assert_eq!(colors[4], SOUND_GLASS);
            } else {
                assert!(colors.iter().all(|colors| *colors == CHARCOAL_GLASS));
                let [r, g, b, _] = panel.control_color(ACCENT);
                assert_eq!([r, g, b], [r; 3]);
            }
        }
    }

    #[test]
    fn overview_header_keeps_clock_and_date_in_one_toggle() {
        let model = demo::fixture(
            Config::default(),
            State::Overview,
            Local.with_ymd_and_hms(2026, 3, 20, 9, 41, 0).unwrap(),
        );
        for (size, date) in [
            ([468.0, 572.0], &model.full_date),
            ([296.0, 310.0], &model.date),
        ] {
            let panel = build(&model, size).panel;
            let toggles: Vec<_> = panel
                .controls
                .iter()
                .filter(|c| c.action == Action::Toggle)
                .collect();
            assert_eq!(toggles.len(), 1);
            let pill = toggles[0].rect;
            assert!(
                matches!(panel.draws.first(), Some(Draw::GlassTile(bounds, _, _)) if *bounds == pill)
            );
            for label in [&model.time, date] {
                assert!(panel.draws.iter().any(|draw| matches!(draw,
                    Draw::Text { bounds, text, .. }
                    if text == label && bounds.y == pill.y && bounds.h == pill.h
                        && bounds.x >= pill.x && bounds.x + bounds.w <= pill.x + pill.w
                )));
            }
        }
    }

    #[test]
    fn black_theme_opens_a_short_player_with_access_to_system_controls() {
        let mut config = Config::default();
        config.appearance.theme = Theme::Black;
        let mut model = demo::fixture(
            config,
            State::Media,
            Local.with_ymd_and_hms(2026, 3, 20, 9, 41, 0).unwrap(),
        );
        let size = [468.0, 572.0];
        model.act(Action::Toggle, 0.0);
        assert_eq!(model.panel, Panel::Media);
        assert_eq!(model.body_size(true, size), [320.0, 164.0]);
        let panel = build(&model, size).panel;
        assert!(
            panel
                .controls
                .iter()
                .any(|c| c.action == Action::Seek && c.enabled)
        );
        assert!(
            panel
                .controls
                .iter()
                .any(|c| c.action == Action::Open(Panel::Overview))
        );
        model.act(Action::Open(Panel::Overview), 0.0);
        assert_eq!(model.body_size(true, size), [440.0, 544.0]);
    }

    #[test]
    fn a14_calendar_grid_and_month_navigation() {
        let leap = NaiveDate::from_ymd_opt(2024, 2, 1).unwrap();
        let monday = month_days(leap, WeekStart::Monday);
        let sunday = month_days(leap, WeekStart::Sunday);
        assert_eq!(monday[3], Some(leap));
        assert_eq!(sunday[4], Some(leap));
        assert_eq!(monday.iter().flatten().count(), 29);
        assert_eq!(monday[31], leap.with_day(29));
        let mut model = demo::fixture(
            Config::default(),
            State::Calendar,
            Local.with_ymd_and_hms(2024, 12, 31, 23, 58, 0).unwrap(),
        );
        assert_eq!(
            model.act(Action::Month(1), 0.0).unwrap().command,
            crate::model::Command::Agenda(NaiveDate::from_ymd_opt(2025, 1, 1).unwrap())
        );
        model.act(Action::Month(-1), 0.0);
        assert_eq!(model.month, NaiveDate::from_ymd_opt(2024, 12, 1).unwrap());
    }

    #[test]
    fn a03_a05_children_clip_and_recorded_control_wins() {
        let model = demo::fixture(
            Config::default(),
            State::Media,
            Local.with_ymd_and_hms(2026, 3, 20, 9, 41, 0).unwrap(),
        );
        let size = [468.0, 572.0];
        let [w, h] = model.body_size(false, size);
        let compact = build(&model, size).compact;
        let shape = Motion::new(w, h).shape(size, false);
        let key = compact
            .controls
            .iter()
            .find(|control| control.action == Action::Media(MediaKey::PlayPause))
            .unwrap();
        let middle = [key.rect.x + key.rect.w * 0.5, key.rect.y + key.rect.h * 0.5];
        assert_eq!(
            compact.hit(shape, middle).unwrap().action,
            Action::Media(MediaKey::PlayPause)
        );
        assert!(compact.hit(shape, [0.0, 0.0]).is_none());
        let panel = build(&model, size).panel;
        for control in panel.controls.iter().filter(|c| {
            matches!(
                c.action,
                Action::Open(Panel::Network | Panel::Bluetooth) | Action::Volume
            )
        }) {
            assert!(!control.visible(shape));
        }
    }

    #[test]
    fn a08_rasterizes_multilingual_narrow_and_fractional_content() {
        let mut model = demo::fixture(
            Config::default(),
            State::Overview,
            Local.with_ymd_and_hms(2026, 3, 20, 9, 41, 0).unwrap(),
        );
        let mut players = model.players.value().unwrap().clone();
        players[0].title = "Студия 文 Cafe\u{301} 🎧 ".repeat(20);
        model.notify(crate::model::Event::Players(
            crate::model::Status::Available(players),
        ));
        let logical_size = [296, 310];
        let logical = logical_size.map(|size| size as f32);
        let views = build(&model, logical);
        assert!(views.panel.max_scroll > 75.0);
        for scale in [120, 150, 180, 240] {
            let buffer = pixels(logical_size, scale);
            let appearance = Appearance {
                font_family: "monospace".into(),
                ..Appearance::default()
            };
            let image = rasterize(&views.panel, logical, buffer, &appearance).unwrap();
            assert_eq!(image.len(), (buffer[0] * buffer[1] * 4) as usize);
            assert!(image.as_chunks::<4>().0.iter().any(|p| p[3] > 220));
            assert!(
                image
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .all(|p| p[0].max(p[1]).max(p[2]) <= p[3])
            );
        }
        for (i, a) in views.panel.controls.iter().enumerate() {
            for b in &views.panel.controls[i + 1..] {
                assert!(
                    a.rect.x + a.rect.w <= b.rect.x
                        || b.rect.x + b.rect.w <= a.rect.x
                        || a.rect.y + a.rect.h <= b.rect.y
                        || b.rect.y + b.rect.h <= a.rect.y,
                    "overlapping controls {:?} and {:?}",
                    a.action,
                    b.action
                );
            }
        }
    }

    #[test]
    fn a03_keyboard_order_uses_each_visible_action_once() {
        let model = demo::fixture(
            Config::default(),
            State::Overview,
            Local.with_ymd_and_hms(2026, 3, 20, 9, 41, 0).unwrap(),
        );
        let size = [468.0, 572.0];
        let [w, h] = model.body_size(true, size);
        let mut motion = Motion::new(w, h);
        motion.target(w, h, true, true);
        let shape = motion.shape(size, false);
        let panel = build(&model, size).panel;
        let actions: Vec<_> = panel
            .tab_order(shape)
            .into_iter()
            .map(|index| &panel.controls[index].action)
            .collect();
        assert_eq!(
            actions
                .iter()
                .filter(|&&action| action == &Action::Toggle)
                .count(),
            1
        );
        assert!(actions.contains(&&Action::Volume));
        assert!(actions.contains(&&Action::Seek));
        for action in [
            Action::Wifi,
            Action::Open(Panel::Network),
            Action::Bluetooth,
            Action::Open(Panel::Bluetooth),
            Action::Mute,
            Action::Media(MediaKey::Previous),
            Action::Media(MediaKey::PlayPause),
            Action::Media(MediaKey::Next),
        ] {
            assert!(actions.contains(&&action), "missing {action:?}");
            let control = panel.controls.iter().find(|c| c.action == action).unwrap();
            let point = [
                control.rect.x + control.rect.w * 0.5,
                control.rect.y + control.rect.h * 0.5,
            ];
            assert_eq!(panel.hit(shape, point).unwrap().action, action);
        }
    }
}
