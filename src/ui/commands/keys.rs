//! App shortcuts are local to the installation and shared across windows.
//! Keep GPUI's text editor and other component keymaps intact on every rebind.
use super::*;
use gpui::{Keystroke, OperatingSystem};

const OS: OperatingSystem = if cfg!(target_os = "macos") {
    OperatingSystem::Mac
} else if cfg!(windows) {
    OperatingSystem::Windows
} else {
    OperatingSystem::Linux
};

type Overrides = BTreeMap<String, String>;

macro_rules! bindings {
    ($($id:ident => ($action:ident, $title:literal, $key:literal)),+ $(,)?) => {
        #[derive(Copy, Clone, Eq, PartialEq, Debug)]
        pub(in crate::ui) enum Binding { $($id),+ }
        impl Binding {
            const ALL: &'static [Self] = &[$(Self::$id),+];
            fn id(self) -> &'static str {
                match self { $(Self::$id => stringify!($id)),+ }
            }
            pub(in crate::ui) fn label(self) -> &'static str {
                match self { $(Self::$id => tr($title)),+ }
            }
            fn default_key(self) -> Keystroke {
                let raw = match self { $(Self::$id => $key),+ };
                Keystroke::parse_with_os(raw, OS).expect("valid default shortcut")
            }
            fn action(self) -> Box<dyn gpui::Action> {
                match self { $(Self::$id => Box::new($action)),+ }
            }
        }
    }
}

bindings! {
    CommandPalette => (CommandPalette, "Command palette", "secondary-k"),
    PinWorkspace => (PinWorkspace, "Pin or unpin workspace", "secondary-shift-p"),
    ArchiveWorkspace => (ArchiveWorkspace, "Archive workspace", "secondary-shift-backspace"),
    PreviousWorkspace => (PreviousWorkspace, "Previous workspace", "secondary-["),
    NextWorkspace => (NextWorkspace, "Next workspace", "secondary-]"),
    ShowShortcuts => (ShowShortcuts, "Show keyboard shortcuts", "secondary-/"),
    Settings => (Settings, "Settings", "secondary-,"),
    NewWindow => (NewWindow, "New window", "secondary-shift-n"),
    OpenFolder => (OpenFolder, "Add project", "secondary-o"),
    OpenInEditor => (OpenInEditor, "Open in editor", "secondary-shift-o"),
    FindFile => (FindFile, "Find file", "secondary-p"),
    NewWorkspace => (NewWorkspace, "New workspace", "secondary-n"),
    NewAgent => (NewAgent, "New agent", "secondary-shift-a"),
    SplitTerminal => (SplitTerminal, "Split terminal down", "secondary-shift-\\"),
    SplitRight => (SplitRight, "Split terminal right", "secondary-\\"),
    CycleTheme => (CycleTheme, "Cycle theme", "secondary-alt-t"),
    FocusMode => (FocusMode, "Toggle focus mode", "secondary-shift-f"),
    ToggleBoth => (ToggleBoth, "Toggle both sidebars", "secondary-."),
    ShowFiles => (ShowFiles, "Show workspace files", "secondary-shift-e"),
    ShowChanges => (ShowChanges, "Show changes", "secondary-shift-g"),
    NewTerminal => (NewTerminal, "New terminal", "secondary-shift-t"),
    NewTab => (NewTab, "New tab", "secondary-t"),
    ToggleSidebar => (ToggleSidebar, "Toggle sidebar", "secondary-b"),
    TogglePanel => (TogglePanel, "Toggle workspace panel", "secondary-e"),
    GoToLine => (GoToLine, "Go to line", "secondary-alt-g"),
    Save => (Save, "Save file or notepad", "secondary-s"),
    CloseTab => (CloseTab, "Close tab", "secondary-w"),
    CloseWindow => (CloseWindow, "Close window", "secondary-shift-w"),
    Find => (Find, "Search conversations", "secondary-alt-shift-f"),
    Reload => (Reload, "Refresh", "secondary-r"),
    TaskBoard => (TaskBoard, "Task board", "secondary-alt-b"),
    NewBrowser => (NewBrowser, "New browser tab", "secondary-shift-b"),
    NextTab => (NextTab, "Next tab", "ctrl-tab"),
    PreviousTab => (PreviousTab, "Previous tab", "ctrl-shift-tab"),
    MoveTabLeft => (MoveTabLeft, "Move tab left", "ctrl-shift-pageup"),
    MoveTabRight => (MoveTabRight, "Move tab right", "ctrl-shift-pagedown"),
}

/// These are two families of fixed bindings. Command / Control with a
/// digit selects a workspace. The tab family uses Command-Option on macOS
/// and Alt elsewhere. Leave ordinary digits and IME input alone.
pub(super) fn jump(key: &Keystroke) -> Option<(bool, usize)> {
    let [digit @ b'1'..=b'9'] = key.key.as_bytes() else {
        return None;
    };
    let m = key.modifiers;
    if m.shift || m.function {
        return None;
    }
    let valid = if cfg!(target_os = "macos") {
        m.platform && !m.control
    } else {
        !m.platform && (m.alt ^ m.control)
    };
    valid.then_some((m.alt, usize::from(*digit - b'1')))
}

fn parse_key(raw: &str) -> Option<Keystroke> {
    if raw.len() > 64 || raw.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return None;
    }
    let key = Keystroke::parse_with_os(raw, OS).ok()?;
    let m = key.modifiers;
    let function_key = key
        .key
        .strip_prefix('f')
        .and_then(|n| n.parse::<u8>().ok())
        .is_some_and(|n| (1..=24).contains(&n));
    // Shift or Option alone can produce ordinary text, especially with an IME.
    if !(m.platform || m.control || function_key)
        || matches!(
            key.key.as_str(),
            "" | "platform" | "shift" | "control" | "alt" | "function" | "escape"
        )
        || key.unparse(OS) != raw
    {
        return None;
    }
    Some(key)
}

impl Binding {
    fn key(self, overrides: &Overrides) -> Option<Keystroke> {
        match overrides.get(self.id()) {
            None => Some(self.default_key()),
            Some(raw) => parse_key(raw),
        }
    }

    fn check(
        self,
        key: &Keystroke,
        overrides: &Overrides,
        defaults: &[KeyBinding],
    ) -> Result<(), String> {
        let raw = key.unparse(OS);
        let key = parse_key(&raw).ok_or_else(|| {
            "Use Command or Control with a key, or press a function key.".to_string()
        })?;
        for &other in Binding::ALL {
            if self != other && other.key(overrides).as_ref() == Some(&key) {
                return Err(format!(
                    "{} already uses {}.",
                    other.label(),
                    key.display(OS)
                ));
            }
        }
        if key != self.default_key()
            && (jump(&key).is_some()
                || defaults.iter().any(|binding| {
                    binding
                        .match_keystrokes(std::slice::from_ref(&key))
                        .is_some()
                })
                || [
                    "secondary-l",
                    "ctrl-shift-v",
                    "ctrl-shift-c",
                    "ctrl-shift-a",
                ]
                .iter()
                .any(|raw| Keystroke::parse_with_os(raw, OS).ok().as_ref() == Some(&key)))
        {
            return Err(format!(
                "{} is reserved for editing or navigation.",
                key.display(OS)
            ));
        }
        Ok(())
    }
    fn set(self, overrides: &mut Overrides, key: Option<Keystroke>) {
        if key.as_ref() == Some(&self.default_key()) {
            overrides.remove(self.id());
        } else {
            overrides.insert(
                self.id().to_string(),
                key.map(|k| k.unparse(OS)).unwrap_or_default(),
            );
        }
    }
}

struct Base(Vec<KeyBinding>);
impl gpui::Global for Base {}

pub(super) fn install(cx: &mut App, prefs: &Preferences) {
    let original = cx.key_bindings().borrow().bindings().cloned().collect();
    cx.set_global(Base(original));
    apply(cx, &prefs.keybindings);
}

fn apply(cx: &mut App, overrides: &Overrides) {
    let mut bindings = cx.global::<Base>().0.clone();
    for &command in Binding::ALL {
        if let Some(key) = command.key(overrides)
            && let Ok(binding) =
                KeyBinding::load(&key.unparse(OS), command.action(), None, false, None, cx)
        {
            bindings.push(binding);
        }
    }
    cx.clear_key_bindings();
    cx.bind_keys(bindings);
    super::menus(cx);
}

impl Desktop {
    pub(in crate::ui) fn key_hint(&self, command: Binding) -> String {
        command
            .key(&self.services.prefs.borrow().keybindings)
            .map(|k| k.display(OS).to_string())
            .unwrap_or_default()
    }

    pub(in crate::ui) fn show_shortcuts(&mut self, w: &mut Window, cx: &mut Cx) {
        let mut rows = Vec::new();
        for &command in Binding::ALL {
            let hint = self.key_hint(command);
            rows.push(Choice::new(
                "keyboard",
                command.label(),
                if hint.is_empty() {
                    tr("Not set").to_string()
                } else {
                    hint
                },
                move |s, w, cx| s.edit_shortcut(command, w, cx),
            ));
        }
        if !self.services.prefs.borrow().keybindings.is_empty() {
            rows.push(Choice::new(
                "rotate-ccw",
                tr("Reset all shortcuts"),
                tr("Restore defaults"),
                |s, w, cx| {
                    s.confirm(
                        "Reset all shortcuts?",
                        "This removes custom shortcuts for every window.",
                        tr("Reset"),
                        w,
                        cx,
                        |s, w, cx| {
                            s.services.prefs.borrow_mut().keybindings.clear();
                            s.apply_shortcuts(w, cx);
                        },
                    );
                },
            ));
        }
        self.picker(tr("Keyboard shortcuts"), rows, w, cx);
    }

    fn apply_shortcuts(&mut self, w: &mut Window, cx: &mut Cx) {
        apply(cx, &self.services.prefs.borrow().keybindings);
        self.persist(cx);
        self.show_shortcuts(w, cx);
    }

    fn edit_shortcut(&mut self, command: Binding, w: &mut Window, cx: &mut Cx) {
        let hint = self.key_hint(command);
        let mut rows = vec![Choice::new(
            "keyboard",
            if hint.is_empty() {
                "Bind shortcut"
            } else {
                "Rebind shortcut"
            },
            hint.clone(),
            move |s, w, cx| {
                s.capture_key(command.label(), w, cx, move |s, key, w, cx| {
                    s.change_shortcut(command, Some(key), w, cx)
                });
            },
        )];
        if !hint.is_empty() {
            rows.push(Choice::new(
                "x",
                "Unassign shortcut",
                hint,
                move |s, w, cx| {
                    s.change_shortcut(command, None, w, cx)
                        .expect("clearing a shortcut never conflicts");
                },
            ));
        }
        if self
            .services
            .prefs
            .borrow()
            .keybindings
            .contains_key(command.id())
        {
            rows.push(Choice::new(
                "rotate-ccw",
                tr("Reset to default"),
                command.default_key().display(OS).to_string(),
                move |s, w, cx| {
                    if let Err(err) = s.change_shortcut(command, Some(command.default_key()), w, cx)
                    {
                        s.reader(
                            "Shortcut in use",
                            err,
                            vec![Choice::new(
                                "keyboard",
                                tr("All shortcuts"),
                                "",
                                Self::show_shortcuts,
                            )],
                            w,
                            cx,
                        );
                    }
                },
            ));
        }
        rows.push(Choice::new(
            "arrow-left",
            tr("All shortcuts"),
            "",
            Self::show_shortcuts,
        ));
        self.picker(command.label(), rows, w, cx);
    }

    fn change_shortcut(
        &mut self,
        command: Binding,
        key: Option<Keystroke>,
        w: &mut Window,
        cx: &mut Cx,
    ) -> Result<(), String> {
        {
            let mut prefs = self.services.prefs.borrow_mut();
            if let Some(k) = &key {
                command.check(k, &prefs.keybindings, &cx.global::<Base>().0)?;
            }
            command.set(&mut prefs.keybindings, key);
        }
        self.apply_shortcuts(w, cx);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn default_shortcuts_are_unique_and_round_trip() {
        let overrides = Overrides::new();
        for &cmd in Binding::ALL {
            let key = cmd.default_key();
            assert_eq!(parse_key(&key.unparse(OS)), Some(key.clone()));
            cmd.check(&key, &overrides, &[]).unwrap();
        }
    }
    #[test]
    fn indexed_navigation_rejects_unmodified_and_shifted_digits() {
        let key = |k| Keystroke::parse_with_os(k, OS).unwrap();
        assert_eq!(jump(&key("secondary-1")), Some((false, 0)));
        assert_eq!(
            jump(&key(if cfg!(target_os = "macos") {
                "cmd-alt-9"
            } else {
                "alt-9"
            })),
            Some((true, 8))
        );
        for k in ["1", "secondary-shift-1", "secondary-0", "secondary-["] {
            assert_eq!(jump(&key(k)), None);
        }
        assert!(
            Binding::ToggleSidebar
                .check(&key("secondary-3"), &Overrides::default(), &[])
                .is_err()
        );
    }
    #[test]
    fn unassigned_is_distinct_from_missing_and_persists() {
        let mut prefs = Preferences::default();
        let cmd = Binding::ShowShortcuts;
        cmd.set(&mut prefs.keybindings, None);
        let data = serde_json::to_vec(&prefs).unwrap();
        let mut saved: Preferences = serde_json::from_slice(&data).unwrap();
        assert!(cmd.key(&saved.keybindings).is_none());
        let key = Binding::NewAgent.default_key();
        assert!(cmd.check(&key, &saved.keybindings, &[]).is_err());
        assert!(
            cmd.check(
                &Keystroke::parse("shift-g").unwrap(),
                &saved.keybindings,
                &[]
            )
            .is_err()
        );
        cmd.set(&mut saved.keybindings, Some(cmd.default_key()));
        assert!(saved.keybindings.is_empty());
        assert_eq!(cmd.key(&saved.keybindings), Some(cmd.default_key()));
    }
}
