use super::Selection;
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::Write,
    path::PathBuf,
};

#[derive(Clone, Copy, Default, Serialize, Deserialize, PartialEq)]
pub enum Appearance {
    #[default]
    System,
    Light,
    Dark,
}

#[derive(Clone, Copy, Serialize, Deserialize, PartialEq, Default, Debug)]
#[serde(rename_all = "lowercase")]
pub enum ActiveTurn {
    #[default]
    Queue,
    Steer,
    Interrupt,
}
impl ActiveTurn {
    pub fn key(self) -> &'static str {
        match self {
            Self::Queue => "queue",
            Self::Steer => "steer",
            Self::Interrupt => "interrupt",
        }
    }
}

#[derive(Clone, Default, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Tab {
    #[default]
    New,
    Draft(String),
    Agent(String),
    Terminal(String),
    File(String),
    Changes(String),
    Note,
    Bot,
    WorkspaceSettings,
    Script(String),
    Browser(String),
}
impl Tab {
    pub fn is_draft(&self) -> bool {
        matches!(self, Self::New | Self::Draft(_))
    }
    pub fn draft_key(&self, workspace: &str) -> Option<String> {
        match self {
            Self::New => Some(format!("new:{workspace}")),
            Self::Draft(id) => Some(format!("new:{workspace}:{id}")),
            _ => None,
        }
    }
    pub fn saved_draft(key: &str, workspace: &str) -> Option<Self> {
        let id = key.strip_prefix(&format!("new:{workspace}:"))?;
        uuid::Uuid::parse_str(id)
            .ok()
            .map(|_| Self::Draft(id.to_owned()))
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum Panel {
    #[default]
    Changes,
    Files,
    Scripts,
}

#[derive(Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, Debug)]
#[serde(rename_all = "snake_case")]
pub enum FileSort {
    #[default]
    Name,
    Modified,
    Size,
}
#[derive(Default, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct WorkspaceLayout {
    pub tabs: Vec<Tab>,
    pub split_terminal: Option<String>,
    pub split_right: bool,
    pub active: Tab,
    pub hidden: BTreeSet<Tab>,
    pub folders: BTreeSet<String>,
    pub selection: Selection,
    pub draft_selections: BTreeMap<String, Selection>,
    pub panel: Panel,
    pub panel_open: bool,
}

fn relative_path(path: &str) -> bool {
    !path.contains(['\0', ':'])
        && path
            .split(['/', '\\'])
            .all(|s| !matches!(s, "" | ".." | "."))
}
impl WorkspaceLayout {
    /// Only workspace-relative tabs may generate file reads on startup.
    /// Agent/terminal identities are reconciled with the live directory.
    pub fn validated(mut self) -> Self {
        let mut seen = BTreeSet::new();
        self.tabs.retain(|t| {
            let valid = match t {
                Tab::Draft(id) => uuid::Uuid::parse_str(id).is_ok(),
                Tab::File(path) | Tab::Changes(path) => relative_path(path),
                Tab::Agent(id) | Tab::Terminal(id) | Tab::Script(id) => !id.is_empty(),
                Tab::Browser(_) => false,
                Tab::New | Tab::Note | Tab::Bot | Tab::WorkspaceSettings => true,
            };
            valid && seen.insert(t.clone())
        });
        if self
            .split_terminal
            .as_ref()
            .is_some_and(|id| id.is_empty() || self.active == Tab::Terminal(id.clone()))
        {
            self.split_terminal = None;
        }
        self.hidden
            .retain(|t| matches!(t, Tab::Agent(_) | Tab::Terminal(_)) && !seen.contains(t));
        self.folders.retain(|path| relative_path(path));
        if !self.tabs.contains(&self.active) {
            self.active = self.tabs.first().cloned().unwrap_or_default();
        }
        self
    }
}

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
pub struct HostLayout {
    pub workspaces: BTreeMap<String, WorkspaceLayout>,
    pub workspace: String,
    pub selection: Selection,
    pub collapsed: BTreeSet<String>,
    pub drafts: BTreeMap<String, String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Placement {
    pub display: Option<String>,
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub maximized: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct EditorOptions {
    pub wrap_code: bool,
    pub line_numbers: bool,
    pub whitespace: bool,
    pub indent_guides: bool,
    pub tab_size: u8,
    pub hard_tabs: bool,
}

impl Default for EditorOptions {
    fn default() -> Self {
        Self {
            wrap_code: false,
            line_numbers: true,
            whitespace: false,
            indent_guides: true,
            tab_size: 2,
            hard_tabs: false,
        }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(default)]
pub struct Preferences {
    pub placement: Option<Placement>,
    pub appearance: Appearance,
    pub language: super::Language,
    pub installation: String,
    pub sidebar: f32,
    pub workspace_list: super::WorkspaceList,
    pub panel: f32,
    pub split_height: f32,
    pub split_width: f32,
    pub show_sidebar: bool,
    pub show_panel: bool,
    pub file_sort: FileSort,
    pub show_hidden: bool,
    pub font_size: f32,
    pub code_size: f32,
    pub code_font: String,
    pub content_width: f32,
    pub scrollback: usize,
    pub editor: EditorOptions,
    pub submit_on_enter: bool,
    pub desktop_alerts: bool,
    pub menu_bar: bool,
    pub workspace_bots: bool,
    pub keybindings: BTreeMap<String, String>,
    pub active_turn: ActiveTurn,
    pub listen: std::net::SocketAddr,
    pub keep_daemon: bool,
    pub saved_hosts: Vec<crate::host::SavedHost>,
    pub host_layouts: BTreeMap<String, HostLayout>,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            placement: None,
            appearance: Appearance::System,
            language: super::Language::System,
            installation: uuid::Uuid::new_v4().to_string(),
            sidebar: 264.,
            workspace_list: Default::default(),
            panel: 305.,
            split_height: 265.,
            split_width: 410.,
            show_sidebar: true,
            show_panel: true,
            file_sort: FileSort::Name,
            show_hidden: true,
            font_size: 14.,
            code_size: 14.,
            code_font: String::new(),
            content_width: 860.,
            scrollback: 10_000,
            editor: Default::default(),
            submit_on_enter: true,
            desktop_alerts: false,
            menu_bar: false,
            workspace_bots: false,
            keybindings: Default::default(),
            active_turn: ActiveTurn::Queue,
            listen: std::net::SocketAddr::from(([127, 0, 0, 1], 0)),
            keep_daemon: false,
            saved_hosts: Default::default(),
            host_layouts: Default::default(),
        }
    }
}

fn path() -> Result<PathBuf> {
    if let Some(dir) = std::env::var_os("AIT_GPUI_HOME").filter(|d| !d.is_empty()) {
        return Ok(PathBuf::from(dir).join("preferences.json"));
    }
    let home = std::env::home_dir().context("Cannot locate the preferences directory")?;
    let root = if cfg!(target_os = "macos") {
        home.join("Library/Application Support/Ait GPUI")
    } else if cfg!(windows) {
        std::env::var_os("APPDATA")
            .map(PathBuf::from)
            .unwrap_or(home)
            .join("Ait GPUI")
    } else {
        std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".config"))
            .join("ait-gpui")
    };
    Ok(root.join("preferences.json"))
}

impl Preferences {
    pub fn load() -> Self {
        let mut prefs = path()
            .ok()
            .and_then(|file| fs::read(file).ok())
            .and_then(|data| serde_json::from_slice::<Self>(&data).ok())
            .unwrap_or_default();
        prefs.sidebar = prefs.sidebar.clamp(195., 480.);
        prefs.panel = prefs.panel.clamp(230., 620.);
        prefs.split_height = prefs.split_height.clamp(130., 1600.);
        prefs.split_width = prefs.split_width.clamp(310., 2400.);
        prefs.font_size = prefs.font_size.clamp(12., 20.);
        prefs.editor.tab_size = prefs.editor.tab_size.clamp(1, 8);
        prefs.code_size = prefs.code_size.clamp(10., 24.);
        prefs.content_width = prefs.content_width.clamp(560., 1800.);
        prefs.scrollback = prefs.scrollback.min(50_000);
        prefs
    }

    pub fn save(&self) -> Result<()> {
        let file = path()?;
        let parent = file.parent().context("No preference directory")?;
        fs::create_dir_all(parent)?;
        let mut temp = tempfile::NamedTempFile::new_in(parent)?;
        serde_json::to_writer(&mut temp, self)?;
        temp.flush()?;
        temp.persist(file)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn layout_filters_untrusted_paths_and_duplicates() {
        let note = Tab::Note;
        let safe = Tab::File("src/lib.rs".into());
        let unsafe_path = Tab::File("/tmp/secret".into());
        let layout = WorkspaceLayout {
            tabs: vec![
                note.clone(),
                safe.clone(),
                unsafe_path.clone(),
                Tab::File("C:\\local.txt".into()),
                Tab::Changes("x/../x".into()),
                note.clone(),
            ],
            active: unsafe_path,
            folders: BTreeSet::from(["src".into(), "..".into()]),
            ..Default::default()
        };
        let valid: WorkspaceLayout =
            serde_json::from_value(serde_json::to_value(layout).unwrap()).unwrap();
        let valid = valid.validated();
        assert_eq!(valid.active, note);
        assert_eq!(valid.tabs, vec![note, safe]);
        assert_eq!(valid.folders, BTreeSet::from(["src".into()]));
    }
}
