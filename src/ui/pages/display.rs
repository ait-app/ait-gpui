//! Shared editor and reading preferences. A document retains its native
//! editor, undo stack and unsaved text as the presentation changes.
use super::*;

impl Services {
    pub(in crate::ui) fn apply_typography(&self, cx: &mut App) {
        let prefs = self.prefs.borrow();
        let face = resolve_code_font(&prefs.code_font, cx);
        Theme::update(cx, |theme| {
            theme.mono_font_family = face.into();
            theme.mono_font_size = px(prefs.code_size);
        });
    }
}

// GPUI resolves family names literally on Linux. The CSS generic "monospace"
// can silently fall back to a proportional UI face, breaking terminal cells.
fn resolve_code_font(preference: &str, cx: &App) -> String {
    let names = cx.text_system().all_font_names();
    choose_family(preference, &names, |name| fixed_width(name, cx))
        .unwrap_or_else(|| code_font().to_owned())
}

fn choose_family(
    preference: &str,
    names: &[String],
    fixed: impl Fn(&str) -> bool,
) -> Option<String> {
    let candidates = [
        preference,
        code_font(),
        "DejaVu Sans Mono",
        "Liberation Mono",
        "Noto Sans Mono",
        "Ubuntu Mono",
        "Cascadia Mono",
        "Courier New",
    ];
    candidates
        .into_iter()
        .filter_map(|face| names.iter().find(|name| name.as_str() == face))
        .chain(names.iter().filter(|name| likely_monospace(name)))
        .find(|name| fixed(name))
        .cloned()
}

fn likely_monospace(name: &str) -> bool {
    let lower = name.to_lowercase();
    [
        "mono",
        "menlo",
        "monaco",
        "fixed",
        "consol",
        "code",
        "courier",
        "iosevka",
        "inconsolata",
        "hack",
        "cascadia",
    ]
    .iter()
    .any(|word| lower.contains(word))
}

#[test]
fn font_selection_respects_user_choice_and_falls_back_to_fixed_width() {
    let names = ["Test Sans", "Custom", "Code Pro", "Liberation Mono"].map(str::to_owned);
    let fixed = |name: &str| matches!(name, "Custom" | "Liberation Mono");
    assert_eq!(
        choose_family("Custom", &names, fixed).as_deref(),
        Some("Custom")
    );
    for preference in ["", "Not installed", "Code Pro", "Test Sans"] {
        assert_eq!(
            choose_family(preference, &names, fixed).as_deref(),
            Some("Liberation Mono")
        );
    }
    assert_eq!(choose_family("", &names, |_| false), None);
    assert_eq!(
        choose_family("", &names, |s| s == "Code Pro").as_deref(),
        Some("Code Pro")
    );
}

fn fixed_width(name: &str, cx: &App) -> bool {
    let system = cx.text_system();
    let id = system.resolve_font(&gpui::font(name.to_owned()));
    let advance = |ch| {
        system
            .advance(id, px(18.), ch)
            .map(|s| f32::from(s.width))
            .ok()
    };
    let Some(width) = advance('M') else {
        return false;
    };
    width > 0.
        && ['i', '0', 'W', ' ']
            .iter()
            .all(|c| advance(*c).is_some_and(|w| (width - w).abs() < 0.05))
}

fn toggle(
    name: &str,
    detail: &str,
    enabled: bool,
    edit: fn(&mut EditorOptions) -> &mut bool,
) -> Choice {
    Choice::new("check", name, detail, move |s, w, cx| {
        let mut prefs = s.services.prefs.borrow_mut();
        let selected = edit(&mut prefs.editor);
        *selected = !*selected;
        drop(prefs);
        s.preferences_changed(w, cx);
    })
    .selected(enabled)
}

impl Desktop {
    fn preferences_changed(&mut self, w: &mut Window, cx: &mut Cx) {
        self.update_document_options(w, cx);
        self.persist(cx);
        cx.refresh_windows();
        self.display_options(w, cx);
    }

    pub(super) fn display_options(&mut self, w: &mut Window, cx: &mut Cx) {
        let prefs = self.services.prefs.borrow();
        let e = prefs.editor;
        let indent = if e.hard_tabs {
            format!("Tab · {} columns", e.tab_size)
        } else {
            format!("{} spaces", e.tab_size)
        };
        let font = Theme::global(cx).mono_font_family.to_string();
        let choices = vec![
            Choice::new("type", tr("Code font"), font, Self::choose_code_font),
            Choice::new(
                "text-cursor",
                tr("Code size"),
                format!("{:.0} px", prefs.code_size),
                Self::choose_code_size,
            ),
            Choice::new(
                "align-horizontal-justify-center",
                "Reading width",
                format!("{:.0} px · Chat and Markdown", prefs.content_width),
                Self::reading_width,
            ),
            Choice::new(
                "list-indent-increase",
                "Indentation",
                indent,
                Self::indentation,
            ),
            Choice::new(
                "terminal",
                tr("Terminal scrollback"),
                format!("{} lines · Changes on next attach", prefs.scrollback),
                Self::scrollback_limit,
            ),
            toggle("Line numbers", "In files", e.line_numbers, |e| {
                &mut e.line_numbers
            }),
            toggle(
                tr("Wrap long lines"),
                "Markdown always wraps",
                e.wrap_code,
                |e| &mut e.wrap_code,
            ),
            toggle(
                "Indent guides",
                "Show nested blocks",
                e.indent_guides,
                |e| &mut e.indent_guides,
            ),
            toggle(
                tr("Show whitespace"),
                "Mark spaces and tabs",
                e.whitespace,
                |e| &mut e.whitespace,
            ),
            Choice::new(
                "rotate-ccw",
                "Restore editor and terminal defaults",
                "Includes reading width",
                |s, w, cx| {
                    let default = Preferences::default();
                    let mut prefs = s.services.prefs.borrow_mut();
                    prefs.code_size = default.code_size;
                    prefs.code_font = default.code_font;
                    prefs.editor = default.editor;
                    prefs.scrollback = default.scrollback;
                    prefs.content_width = default.content_width;
                    drop(prefs);
                    s.services.apply_typography(cx);
                    s.preferences_changed(w, cx);
                },
            ),
        ];
        drop(prefs);
        self.picker("Editor and terminal", choices, w, cx);
    }

    fn choose_code_font(&mut self, w: &mut Window, cx: &mut Cx) {
        let current = self.services.prefs.borrow().code_font.clone();
        let mut choices = vec![
            Choice::new(
                "type",
                tr("Default"),
                resolve_code_font("", cx),
                |s, w, cx| {
                    s.services.prefs.borrow_mut().code_font.clear();
                    s.services.apply_typography(cx);
                    s.preferences_changed(w, cx);
                },
            )
            .selected(current.is_empty()),
        ];
        let mut names = cx.text_system().all_font_names();
        names.sort();
        names.dedup();
        for name in names {
            if !likely_monospace(&name) || !fixed_width(&name, cx) {
                continue;
            }
            let selected = current == name;
            choices.push(
                Choice::new("type", name.clone(), "Monospace", move |s, w, cx| {
                    s.services.prefs.borrow_mut().code_font.clone_from(&name);
                    s.services.apply_typography(cx);
                    s.preferences_changed(w, cx);
                })
                .selected(selected),
            );
        }
        self.picker(tr("Code font"), choices, w, cx);
    }

    fn choose_code_size(&mut self, w: &mut Window, cx: &mut Cx) {
        let current = self.services.prefs.borrow().code_size;
        let choices = (10..=24)
            .map(|size| {
                Choice::new(
                    "type",
                    format!("{size} px"),
                    "Editor, diffs and terminals",
                    move |s, w, cx| {
                        s.services.prefs.borrow_mut().code_size = size as f32;
                        s.services.apply_typography(cx);
                        s.preferences_changed(w, cx);
                    },
                )
                .selected(current == size as f32)
            })
            .collect();
        self.picker(tr("Code size"), choices, w, cx);
    }

    fn indentation(&mut self, w: &mut Window, cx: &mut Cx) {
        let current = self.services.prefs.borrow().editor;
        let mut choices = vec![];
        for hard in [false, true] {
            for size in [2, 4, 8] {
                let name = if hard {
                    format!("Tab · {size} columns")
                } else {
                    format!("{size} spaces")
                };
                choices.push(
                    Choice::new(
                        "list-indent-increase",
                        name,
                        "For new indentation",
                        move |s, w, cx| {
                            let mut prefs = s.services.prefs.borrow_mut();
                            prefs.editor.hard_tabs = hard;
                            prefs.editor.tab_size = size;
                            drop(prefs);
                            s.preferences_changed(w, cx);
                        },
                    )
                    .selected(current.tab_size == size && current.hard_tabs == hard),
                );
            }
        }
        self.picker("Indentation", choices, w, cx);
    }

    fn reading_width(&mut self, w: &mut Window, cx: &mut Cx) {
        let current = self.services.prefs.borrow().content_width.to_string();
        self.form(
            "Reading width",
            "Set a maximum width for chat and Markdown previews. Use 560 to 1800 pixels.",
            tr("Apply"),
            vec![Field::new("Pixels", "860").value(current)],
            w,
            cx,
            |s, v, w, cx| {
                let width = v[0]
                    .trim()
                    .parse::<u16>()
                    .ok()
                    .filter(|n| (560..=1800).contains(n))
                    .ok_or("Use a whole number from 560 to 1800.")?;
                s.services.prefs.borrow_mut().content_width = f32::from(width);
                s.preferences_changed(w, cx);
                Ok(())
            },
        );
    }

    fn scrollback_limit(&mut self, w: &mut Window, cx: &mut Cx) {
        let current = self.services.prefs.borrow().scrollback.to_string();
        self.form(
            tr("Terminal scrollback"),
            "Lines to retain while a terminal is open, from 0 to 50,000. Reopening restores up to 500 lines from the host.",
            tr("Apply"),
            vec![Field::new("Lines", "10000").value(current)],
            w,
            cx,
            |s, v, w, cx| {
                let lines = v[0].trim().parse::<usize>().ok().filter(|n| *n <= 50_000).ok_or("Use a whole number from 0 to 50,000.")?;
                s.services.prefs.borrow_mut().scrollback = lines;
                s.preferences_changed(w, cx);
                Ok(())
            },
        );
    }
}
