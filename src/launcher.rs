use std::{ffi::CStr, path::Path};

use anyhow::{Context, Result};
use gio::{
    AppInfo, Icon,
    glib::{
        Type,
        translate::{ToGlibPtr, from_glib},
    },
    prelude::*,
};

mod icons;
mod ui;
pub use ui::{Hit, Launcher, frame, surface_size};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Category {
    #[default]
    All,
    Work,
    Internet,
    Media,
    System,
    Games,
    Other,
}

impl Category {
    pub const FILTERS: [Self; 7] = [
        Self::All,
        Self::Work,
        Self::Internet,
        Self::Media,
        Self::System,
        Self::Games,
        Self::Other,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::All => "All apps",
            Self::Work => "Work",
            Self::Internet => "Internet",
            Self::Media => "Media",
            Self::System => "System",
            Self::Games => "Games",
            Self::Other => "Other",
        }
    }

    fn from_desktop(categories: &str) -> Self {
        categories
            .split(';')
            .find_map(|category| match category {
                "Development" | "Education" | "Office" | "Science" => Some(Self::Work),
                "Network" => Some(Self::Internet),
                "AudioVideo" | "Audio" | "Video" | "Graphics" => Some(Self::Media),
                "Settings" | "System" | "Utility" => Some(Self::System),
                "Game" => Some(Self::Games),
                _ => None,
            })
            .unwrap_or(Self::Other)
    }
}

pub struct Application {
    pub name: String,
    pub description: String,
    pub category: Category,
    pub icon: Option<Icon>,
    info: Option<AppInfo>,
    id: String,
    name_key: String,
    search_key: String,
}

impl Application {
    fn from_info(info: AppInfo) -> Option<Self> {
        let id = info.id()?.to_string();
        if !info.should_show() || !id.ends_with(".desktop") {
            return None;
        }
        let (categories, keywords) = desktop_metadata(&info);
        let mut app = Self::new(
            id,
            info.display_name().into(),
            info.description().map_or_else(String::new, Into::into),
            Category::from_desktop(&categories),
            &keywords,
        );
        if let Some(executable) = info.executable().as_deref().and_then(Path::file_name) {
            app.search_key.push(' ');
            app.search_key
                .push_str(&executable.to_string_lossy().to_lowercase());
        }
        app.icon = info.icon();
        app.info = Some(info);
        Some(app)
    }

    fn new(
        id: String,
        name: String,
        description: String,
        category: Category,
        keywords: &str,
    ) -> Self {
        let name_key = name.to_lowercase();
        let search_key =
            format!("{name} {id} {description} {} {keywords}", category.label()).to_lowercase();
        Self {
            name,
            description,
            category,
            icon: None,
            info: None,
            id,
            name_key,
            search_key,
        }
    }

    pub fn launch(&self) -> Result<()> {
        if let Some(info) = &self.info {
            info.launch(&[], None::<&gio::AppLaunchContext>)
                .with_context(|| format!("Could not open {}", self.name))?;
        }
        Ok(())
    }
}

// GIO 0.22 exposes GAppInfo. The desktop-specific accessors are in libgio's Unix API.
#[link(name = "gio-2.0")]
unsafe extern "C" {
    fn g_desktop_app_info_get_type() -> gio::glib::ffi::GType;
    fn g_desktop_app_info_get_categories(info: *mut gio::ffi::GAppInfo) -> *const libc::c_char;
    fn g_desktop_app_info_get_keywords(info: *mut gio::ffi::GAppInfo)
    -> *const *const libc::c_char;
}

fn desktop_metadata(info: &AppInfo) -> (String, String) {
    // The returned strings belong to the desktop object and are copied before it is released.
    unsafe {
        let desktop_type: Type = from_glib(g_desktop_app_info_get_type());
        if !info.type_().is_a(desktop_type) {
            return (String::new(), String::new());
        }
        let ptr = info.to_glib_none().0;
        let categories = g_desktop_app_info_get_categories(ptr);
        let categories = if categories.is_null() {
            String::new()
        } else {
            CStr::from_ptr(categories).to_string_lossy().into_owned()
        };
        let mut keywords = String::new();
        let mut word = g_desktop_app_info_get_keywords(ptr);
        if !word.is_null() {
            while !(*word).is_null() {
                keywords.push_str(&CStr::from_ptr(*word).to_string_lossy());
                keywords.push(' ');
                word = word.add(1);
            }
        }
        (categories, keywords)
    }
}

pub struct Catalogue {
    apps: Vec<Application>,
}

impl Catalogue {
    pub fn discover() -> Self {
        Self::new(
            AppInfo::all()
                .into_iter()
                .filter_map(Application::from_info)
                .collect(),
        )
    }

    fn new(mut apps: Vec<Application>) -> Self {
        apps.sort_by(|a, b| (&a.name_key, &a.id).cmp(&(&b.name_key, &b.id)));
        Self { apps }
    }

    pub fn app(&self, index: usize) -> &Application {
        &self.apps[index]
    }

    pub fn categories(&self) -> impl Iterator<Item = Category> + '_ {
        Category::FILTERS.into_iter().filter(|category| {
            *category == Category::All || self.apps.iter().any(|app| app.category == *category)
        })
    }

    pub fn search(&self, query: &str, category: Category) -> Vec<usize> {
        let query = query.trim().to_lowercase();
        let terms: Vec<_> = query.split_whitespace().collect();
        let mut matches: Vec<_> = self
            .apps
            .iter()
            .enumerate()
            .filter(|(_, app)| category == Category::All || app.category == category)
            .filter(|(_, app)| terms.iter().all(|term| app.search_key.contains(*term)))
            .map(|(index, app)| {
                let score = if query.is_empty() || app.name_key == query {
                    0
                } else if app.name_key.starts_with(&query) {
                    1
                } else if terms.iter().all(|term| app.name_key.contains(*term)) {
                    2
                } else {
                    3
                };
                (score, index)
            })
            .collect();
        matches.sort_unstable();
        matches.into_iter().map(|(_, index)| index).collect()
    }

    pub fn fixture() -> Self {
        Self::new(
            [
                (
                    "Amber Browser",
                    "Browse the web",
                    Category::Internet,
                    "browser net",
                ),
                (
                    "Aurora Player",
                    "Play music and podcasts",
                    Category::Media,
                    "music audio",
                ),
                (
                    "Blueprint",
                    "Sketch and organize designs",
                    Category::Media,
                    "graphics canvas",
                ),
                (
                    "Circuit",
                    "Explore logic puzzles",
                    Category::Games,
                    "puzzle",
                ),
                (
                    "Field Notes",
                    "Write and organize notes",
                    Category::Work,
                    "text editor",
                ),
                (
                    "Inkstone",
                    "Read books and PDFs",
                    Category::Work,
                    "documents",
                ),
                (
                    "Northstar",
                    "Manage downloads",
                    Category::Internet,
                    "files transfers",
                ),
                (
                    "Parcel Files",
                    "Browse folders and files",
                    Category::System,
                    "manager",
                ),
                (
                    "Relay Terminal",
                    "Use the command line",
                    Category::System,
                    "shell",
                ),
                ("Stillframe", "Edit photographs", Category::Media, "images"),
                (
                    "Beacon Mail",
                    "Read and send email",
                    Category::Internet,
                    "mail",
                ),
                (
                    "Daybook",
                    "Arrange meetings and tasks",
                    Category::Work,
                    "schedule",
                ),
                (
                    "Draftpad",
                    "Plan and write documents",
                    Category::Work,
                    "documents",
                ),
                (
                    "Foundry Code",
                    "Create software projects",
                    Category::Work,
                    "code",
                ),
                (
                    "Harbor",
                    "Organize conversations",
                    Category::Internet,
                    "chat",
                ),
                (
                    "Loom Studio",
                    "Sketch new ideas",
                    Category::Media,
                    "drawing",
                ),
                (
                    "Orbit",
                    "Explore a tabletop galaxy",
                    Category::Games,
                    "board game",
                ),
                (
                    "Paper Trail",
                    "Keep a reading list",
                    Category::Work,
                    "books",
                ),
                (
                    "Signal Map",
                    "Explore network connections",
                    Category::Internet,
                    "monitor",
                ),
                (
                    "Tempo Studio",
                    "Arrange sound clips",
                    Category::Media,
                    "sound",
                ),
                (
                    "Trail Quest",
                    "Solve outdoor puzzles",
                    Category::Games,
                    "adventure",
                ),
            ]
            .into_iter()
            .map(|(name, description, category, keywords)| {
                let id = format!("fixture.{}.desktop", name.replace(' ', "-").to_lowercase());
                Application::new(id, name.into(), description.into(), category, keywords)
            })
            .collect(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gio::glib::translate::from_glib_full;
    use std::{ffi::CString, fs, time::Duration};

    unsafe extern "C" {
        fn g_desktop_app_info_new_from_filename(
            filename: *const libc::c_char,
        ) -> *mut gio::ffi::GAppInfo;
    }

    fn desktop(path: &Path) -> AppInfo {
        let path = CString::new(path.as_os_str().as_encoded_bytes()).unwrap();
        // GIO returns a new desktop application object that implements GAppInfo.
        unsafe {
            let ptr = g_desktop_app_info_new_from_filename(path.as_ptr());
            assert!(!ptr.is_null());
            from_glib_full(ptr)
        }
    }

    #[test]
    fn searches_names_categories_and_keywords() {
        let catalogue = Catalogue::fixture();
        let results = |query, category| {
            catalogue
                .search(query, category)
                .into_iter()
                .map(|index| catalogue.app(index).name.as_str())
                .collect::<Vec<_>>()
        };
        assert_eq!(results("  AMBER ", Category::All), ["Amber Browser"]);
        assert_eq!(results("audio podcast", Category::Media), ["Aurora Player"]);
        assert!(results("audio", Category::Work).is_empty());
        assert_eq!(
            results("", Category::System),
            ["Parcel Files", "Relay Terminal"]
        );
        let ranked = Catalogue::new(
            [
                ("Other", "Terminal"),
                ("Terminal Tool", ""),
                ("Terminal", ""),
            ]
            .into_iter()
            .map(|(name, keyword)| {
                Application::new(
                    name.to_owned(),
                    name.to_owned(),
                    String::new(),
                    Category::System,
                    keyword,
                )
            })
            .collect(),
        );
        let names: Vec<_> = ranked
            .search("terminal", Category::All)
            .into_iter()
            .map(|index| ranked.app(index).name.as_str())
            .collect();
        assert_eq!(names, ["Terminal", "Terminal Tool", "Other"]);
    }

    #[test]
    fn respects_desktop_visibility_and_launches_fixture() {
        let dir = tempfile::tempdir().unwrap();
        let marker = dir.path().join("marker with spaces");
        let file = dir.path().join("visible.desktop");
        let entry = format!(
            "[Desktop Entry]\nType=Application\nName=Wayland Fixture\nCategories=Utility;\nKeywords=purple;\nExec=/usr/bin/touch \"{}\"\n",
            marker.display(),
        );
        fs::write(&file, &entry).unwrap();
        let hidden = dir.path().join("hidden.desktop");
        fs::write(&hidden, format!("{entry}NoDisplay=true\n")).unwrap();
        assert!(Application::from_info(desktop(&hidden)).is_none());
        let catalogue = Catalogue::new(vec![Application::from_info(desktop(&file)).unwrap()]);
        let matches = catalogue.search("purple", Category::System);
        assert_eq!(matches, [0]);
        catalogue.app(matches[0]).launch().unwrap();
        for _ in 0..100 {
            if marker.exists() {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("desktop launch did not create its fixture marker");
    }
}
