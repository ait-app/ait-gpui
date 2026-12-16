//! Only translate static interface labels. Text from the host, paths,
//! protocol identifiers and keyboard bindings must retain their exact value.
use super::*;
use std::sync::LazyLock;

const LABELS: &str = include_str!("../../assets/interface.tsv");
static CATALOG: LazyLock<HashMap<&'static str, [&'static str; 9]>> = LazyLock::new(|| {
    LABELS
        .lines()
        .skip(1)
        .map(|row| {
            let row: [&str; 9] = row
                .split('\t')
                .collect::<Vec<_>>()
                .try_into()
                .expect("label and eight translations");
            (row[0], row)
        })
        .collect()
});

struct LanguageChanged;
impl gpui::Global for LanguageChanged {}

// All GPUI windows and native menus use the same UI thread. Reading the
// selected column this way also lets plain label helpers work without a Cx.
thread_local! {
    static COLUMN: Cell<usize> = const { Cell::new(0) };
}

fn column(language: Language) -> usize {
    LABELS
        .lines()
        .next()
        .unwrap()
        .split('\t')
        .position(|tag| tag == language.tag())
        .unwrap_or(0)
}

pub(super) fn rtl() -> bool {
    COLUMN.get() == column(Language::Arabic)
}

pub(super) fn tr(english: &'static str) -> &'static str {
    let index = COLUMN.get();
    if index == 0 {
        return english;
    }
    CATALOG.get(english).map_or(english, |row| row[index])
}

pub(super) fn apply(language: Language, cx: &mut App) {
    let language = language.resolve();
    COLUMN.set(column(language));
    gpui::component::set_locale(language.tag());
    gpui::base::LayoutDirection::from_locale(language.tag()).set_global(cx);
    cx.set_global(LanguageChanged);
}

fn display_name(language: Language) -> &'static str {
    if language == Language::System {
        tr("System")
    } else {
        language.native_name()
    }
}

impl ActiveTurn {
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Queue => tr("Queue"),
            Self::Steer => tr("Steer"),
            Self::Interrupt => tr("Interrupt"),
        }
    }
}

impl Desktop {
    pub(super) fn observe_language(window: &Window, cx: &mut Cx) {
        cx.observe_global_in::<LanguageChanged>(window, |s, w, cx| {
            for (input, label) in [
                (&s.filter, "Filter workspaces"),
                (&s.search, "Search conversations"),
                (&s.board_filter, "Filter tasks or workspaces"),
            ] {
                input.update(cx, |state, cx| state.set_placeholder(tr(label), w, cx));
            }
            s.composer.update(cx, |state, cx| {
                state.set_placeholder(tr("Ask anything, or describe a task…"), w, cx);
            });
            cx.notify();
        })
        .detach();
    }

    pub(super) fn language_setting(&self, selected: Language, cx: &mut Cx) -> Control {
        button("language", display_name(selected), cx, Self::pick_language)
            .child(icon("chevron-down", 12.))
    }

    pub(super) fn set_language(&mut self, language: Language, cx: &mut Cx) {
        self.services.prefs.borrow_mut().language = language;
        apply(language, cx);
        commands::menus(cx);
        #[cfg(target_os = "macos")]
        if let Some(tray) = self.services.tray.borrow_mut().as_mut() {
            tray.relabel();
        }
        self.persist(cx);
        cx.refresh_windows();
    }

    fn pick_language(&mut self, w: &mut Window, cx: &mut Cx) {
        let selected = self.services.prefs.borrow().language;
        let system = Language::System.resolve();
        let choices = Language::ALL
            .into_iter()
            .map(|language| {
                let info = if language == Language::System {
                    system.native_name()
                } else {
                    language.tag()
                };
                Choice::new(
                    "languages",
                    display_name(language),
                    info,
                    move |s, _, cx| {
                        s.set_language(language, cx);
                    },
                )
                .selected(selected == language)
            })
            .collect();
        self.picker(tr("Language"), choices, w, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_interface_label_has_all_translations() {
        assert_eq!(CATALOG.len() + 1, LABELS.lines().count(), "duplicated key");
        assert!(CATALOG.len() > 300);
        for (label, row) in CATALOG.iter() {
            assert!(
                row.iter().all(|s| !s.trim().is_empty() && s.trim() == *s),
                "{label}"
            );
        }
        for locale in Language::ALL {
            if locale != Language::System && locale != Language::English {
                assert_ne!(column(locale), 0);
            }
        }
    }

    #[test]
    fn language_changes_are_immediate_and_unknown_labels_fall_back() {
        let original = COLUMN.replace(column(Language::Japanese));
        assert_eq!(tr("Settings"), "設定");
        assert_eq!(tr("A new action"), "A new action");
        COLUMN.set(column(Language::Chinese));
        assert_eq!(tr("Settings"), "设置");
        COLUMN.set(column(Language::English));
        assert_eq!(tr("Settings"), "Settings");
        COLUMN.set(original);
    }
}
