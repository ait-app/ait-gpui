use super::*;
use gpui::{HighlightStyle, ListHorizontalSizingBehavior, StyledText, uniform_list};
mod actions;
mod navigation;
mod pull_requests;
pub(in crate::ui) use navigation::DiffNavigation;
mod review;

fn token_color(kind: &str, p: Palette) -> Option<Hsla> {
    match kind {
        "comment" | "punctuation" => Some(p.faint),
        "heading" | "keyword" | "tag" | "operator" => {
            Some(if p.dark { rgb(0xcba6f7) } else { rgb(0x8a43ad) }.into())
        }
        "number" | "boolean" | "constant" => Some(p.orange),
        "function" | "property" | "type" => Some(p.blue),
        "string" | "url" | "inserted" => Some(p.accent),
        _ => None,
    }
}
fn summary(added: u64, removed: u64, p: Palette, cx: &App) -> Div {
    row()
        .gap(px(5.))
        .flex_shrink_0()
        .text_size(px(11.5))
        .font_family(Theme::global(cx).mono_font_family.clone())
        .when(added > 0, |s| {
            s.child(line(format!("+{added}")).text_color(p.accent))
        })
        .when(removed > 0, |s| {
            s.child(line(format!("−{removed}")).text_color(p.danger))
        })
}

fn diff_row(
    diff: &DiffRow,
    i: usize,
    selected: bool,
    comment: Option<&ReviewComment>,
    p: Palette,
    cx: &mut Cx,
) -> gpui::Stateful<Div> {
    let (fg, bg) = match diff.kind {
        Edit::Add => (p.accent, p.added),
        Edit::Remove => (p.danger, p.removed),
        Edit::Header => (p.blue, p.raised),
        Edit::Context => (p.faint, p.bg),
    };
    let font = Theme::global(cx).mono_font_family.clone();
    let size = Theme::global(cx).mono_font_size;
    let height = (size * 1.55).max(px(22.));
    let number = |n: Option<u64>| {
        div()
            .w((size * 3.8).max(px(47.)))
            .pr(px(7.))
            .text_color(p.faint)
            .text_right()
            .flex_shrink_0()
            .child(n.map(|n| n.to_string()).unwrap_or_default())
    };
    let highlighted = StyledText::new(diff.content.clone()).with_highlights(
        diff.tokens.iter().filter_map(|(range, style)| {
            token_color(style, p).map(|color| {
                (
                    range.clone(),
                    HighlightStyle {
                        color: Some(color),
                        ..Default::default()
                    },
                )
            })
        }),
    );
    let body = diff.source().to_owned();
    row()
        .id(("diff-row", i))
        .h(height)
        .min_w_full()
        .bg(if selected { p.orange.opacity(0.22) } else { bg })
        .font_family(font)
        .text_size(size)
        .line_height(height)
        .whitespace_nowrap()
        .on_mouse_down(
            MouseButton::Right,
            cx.listener(move |s, _, _, cx| s.copy(body.clone(), cx)),
        )
        .child(
            div()
                .w(px(24.))
                .flex_shrink_0()
                .when(diff.kind != Edit::Header, |s| {
                    let (symbol, hint) = comment.map_or_else(
                        || ("message-square-plus", tr("Add review comment").to_owned()),
                        |note| ("message-square", label(&note.body, 160)),
                    );
                    s.child(
                        tool(("comment", i), symbol, hint, cx, move |s, w, cx| {
                            s.comment_on_line(i, w, cx)
                        })
                        .size(px(21.))
                        .text_color(if comment.is_some() { p.accent } else { p.faint })
                        .when(comment.is_some(), |b| b.bg(p.tinted)),
                    )
                }),
        )
        .child(number(diff.before))
        .child(number(diff.after))
        .child(
            div()
                .w(px(22.))
                .text_center()
                .text_color(fg)
                .flex_shrink_0()
                .child(diff.prefix()),
        )
        .child(
            div()
                .flex_shrink_0()
                .pr(px(18.))
                .when(diff.kind == Edit::Header, |s| s.text_color(fg))
                .child(highlighted),
        )
}

impl Desktop {
    pub(in crate::ui) fn load_changes(&mut self) {
        let Some(ws) = self.workspace() else { return };
        if ws.project_kind != "git" {
            return;
        }
        let cwd = ws.cwd.clone();
        let dirty = ws.git_runtime["isDirty"].as_bool();
        let all = self.feature("checkout-diff-all-v1");
        if self.view_mut().diff_comparison.is_null() {
            self.view_mut().diff_options.observe(dirty, all);
        }
        self.subscribe(
            Stream::Checkout,
            "checkout.status.get",
            json!({"cwd":cwd}),
            |s, data, _, _| s.install_checkout(&data),
        );
        self.subscribe_changes();
    }

    pub(in crate::ui) fn install_checkout(&mut self, data: &Value) {
        if data["cwd"].as_str() != Some(self.cwd()) {
            return;
        }
        let all = self.feature("checkout-diff-all-v1");
        let view = self.view_mut();
        let options = &mut view.diff_options;
        options.base_ref = data["baseRef"].as_str().map(str::to_owned);
        options.observe(data["isDirty"].as_bool(), all);
        if !view.diff_comparison.is_null() && view.diff_comparison != options.comparison() {
            self.subscribe_changes();
        }
    }

    fn subscribe_changes(&mut self) {
        let cwd = self.cwd().to_owned();
        let all = self.feature("checkout-diff-all-v1");
        let view = self.view_mut();
        view.diff_options.observe(None, all);
        let compare = view.diff_options.comparison();
        if view.diff_comparison != compare {
            view.diff.clear();
            view.diff_comparison = compare.clone();
        }
        view.diff_loading = true;
        view.diff_error = None;
        let params = json!({"cwd":cwd,"compare":compare});
        let method = if self.supports("checkout.diff.subscribe") {
            "checkout.diff.subscribe"
        } else {
            "checkout.diff.get"
        };
        self.subscribe(Stream::Diff, method, params, |s, d, _, _| {
            s.install_diff(&d)
        });
    }
    pub(in crate::ui) fn install_diff(&mut self, data: &Value) {
        if data["cwd"].as_str() != Some(self.cwd()) {
            return;
        }
        let view = self.view_mut();
        view.diff_loading = false;
        view.diff_error = if data["diffTooLarge"] == true {
            Some("Changes are too large to preview.".into())
        } else {
            data["error"]["message"]
                .as_str()
                .or(data["error"].as_str())
                .map(str::to_owned)
        };
        view.diff = array(data, "files").iter().map(Change::from_wire).collect();
        for file in &view.diff {
            if let Some(nav) = view.diff_nav.get_mut(&file.path) {
                nav.changed(file);
            }
        }
    }
    fn choose_comparison(&mut self, w: &mut Window, cx: &mut Cx) {
        let Some(view) = self.view() else { return };
        let base = view
            .diff_options
            .base_ref
            .as_deref()
            .unwrap_or("base branch");
        let mut choices = Vec::new();
        for (mode, detail) in [
            (Comparison::Uncommitted, "HEAD to working tree".to_owned()),
            (Comparison::Base, format!("Merge base with {base} to HEAD")),
            (
                Comparison::All,
                format!("Merge base with {base} to working tree"),
            ),
        ] {
            if mode == Comparison::All && !self.feature("checkout-diff-all-v1") {
                continue;
            }
            choices.push(
                Choice::new("git-compare", tr(mode.title()), detail, move |s, _, _| {
                    s.view_mut().diff_options.mode = mode;
                    s.subscribe_changes();
                })
                .selected(mode == view.diff_options.mode),
            );
        }
        self.picker(tr("Compare changes"), choices, w, cx);
    }

    pub(super) fn changes(&self, p: Palette, cx: &mut Cx) -> AnyElement {
        let Some(view) = self.view() else {
            return div().into_any_element();
        };
        if self.workspace().is_none_or(|w| w.project_kind != "git") {
            return empty(
                p,
                "folder",
                "Local folder",
                "Changes are available in Git workspaces.",
            )
            .into_any_element();
        }
        let count = view.diff.len();
        let total_added = view.diff.iter().map(|file| file.additions).sum();
        let total_removed = view.diff.iter().map(|file| file.deletions).sum();
        let mode = view.diff_options.mode;
        let mut panel = col()
            .size_full()
            .pt(px(6.))
            .child(
                row()
                    .px(px(9.))
                    .gap(px(5.))
                    .flex_shrink_0()
                    .h(px(32.))
                    .child(
                        clickable(
                            "compare-mode",
                            tr(mode.title()),
                            cx,
                            Self::choose_comparison,
                        )
                        .gap(px(6.))
                        .px(px(6.))
                        .h(px(26.))
                        .text_size(px(12.))
                        .hover(move |s| s.bg(p.hover))
                        .child(title(tr(mode.title())))
                        .child(icon("chevrons-up-down", 12.).text_color(p.sub)),
                    )
                    .child(spacer())
                    .child(summary(total_added, total_removed, p, cx))
                    .child(tool(
                        "git-menu",
                        "ellipsis",
                        tr("Git actions"),
                        cx,
                        Self::git_menu,
                    )),
            )
            .child(
                row()
                    .px(px(14.))
                    .h(px(28.))
                    .gap(px(5.))
                    .text_color(p.faint)
                    .flex_shrink_0()
                    .child(muted(
                        p,
                        if view.diff_loading {
                            tr("Checking files…").to_owned()
                        } else {
                            format!("{} {count}", tr("Changed files"))
                        },
                    ))
                    .child(spacer())
                    .when(!view.reviews.is_empty(), |bar| {
                        bar.child(
                            button(
                                "review-menu",
                                format!("Review ({})", view.reviews.len()),
                                cx,
                                Self::review_menu,
                            )
                            .h(px(23.))
                            .text_color(p.accent),
                        )
                    })
                    .child(
                        tool(
                            "whitespace",
                            "pilcrow",
                            tr("Ignore whitespace"),
                            cx,
                            |s, _, _| {
                                let options = &mut s.view_mut().diff_options;
                                options.ignore_whitespace = !options.ignore_whitespace;
                                s.subscribe_changes();
                            },
                        )
                        .size(px(23.))
                        .when(view.diff_options.ignore_whitespace, |s| {
                            s.text_color(p.accent).bg(p.tinted)
                        }),
                    ),
            );
        if let Some(message) = &view.diff_error {
            panel = panel.child(empty(
                p,
                "circle-alert",
                "Diff unavailable",
                message.clone(),
            ));
        } else if count == 0 && view.diff_loading {
            panel = panel.child(empty(
                p,
                "git-compare",
                "Loading changes…",
                "Waiting for the host to compare files.",
            ));
        } else if count == 0 {
            panel = panel.child(empty(
                p,
                "git-branch",
                tr("No changes"),
                match mode {
                    Comparison::Base => "No commits differ from the base branch.",
                    Comparison::Uncommitted => "The working tree is clean.",
                    Comparison::All => "The working tree matches the merge base.",
                },
            ));
        } else {
            panel =
                panel.child(
                    uniform_list(
                        format!("changes-{}-{mode:?}", self.workspace),
                        count,
                        cx.processor(move |s, range: std::ops::Range<usize>, _, cx| {
                            let Some(view) = s.view() else {
                                return Vec::new();
                            };
                            range
                                .filter_map(|i| {
                                    let file = view.diff.get(i)?;
                                    let tab = Tab::Changes(file.path.clone());
                                    let active = s.tab() == &tab;
                                    let path = file.path.clone();
                                    let menu = path.clone();
                                    let directory = parent_dir(&path);
                                    let symbol = if file.added {
                                        "file-plus"
                                    } else if file.deleted {
                                        "file-minus"
                                    } else {
                                        explorer::file_icon(filename(&path))
                                    };
                                    Some(
                                        row().px(px(5.)).h(px(31.)).w_full().child(
                                            clickable(
                                                ("change", i),
                                                file.path.clone(),
                                                cx,
                                                move |s, w, cx| s.open_tab(tab.clone(), w, cx),
                                            )
                                            .h_full()
                                            .w_full()
                                            .gap(px(6.))
                                            .px(px(8.))
                                            .when(active, |s| s.bg(p.selected))
                                            .hover(move |s| s.bg(p.hover))
                                            .on_mouse_down(
                                                MouseButton::Right,
                                                cx.listener(move |s, _, w, cx| {
                                                    s.change_menu(&menu, w, cx)
                                                }),
                                            )
                                            .child(icon(symbol, 14.).text_color(if file.added {
                                                p.accent
                                            } else if file.deleted {
                                                p.danger
                                            } else {
                                                p.sub
                                            }))
                                            .child(
                                                line(filename(&path).to_string())
                                                    .text_size(px(12.5))
                                                    .max_w(gpui::relative(0.62)),
                                            )
                                            .child(
                                                muted(
                                                    p,
                                                    if directory == "." {
                                                        "".into()
                                                    } else {
                                                        directory.to_string()
                                                    },
                                                )
                                                .flex_1()
                                                .text_color(p.faint)
                                                .text_size(px(11.)),
                                            )
                                            .child(summary(file.additions, file.deletions, p, cx)),
                                        ),
                                    )
                                })
                                .collect()
                        }),
                    )
                    .w_full()
                    .flex_1(),
                );
        }
        panel
            .child(rule(p))
            .child(
                row()
                    .h(px(53.))
                    .flex_shrink_0()
                    .gap(px(6.))
                    .px(px(11.))
                    .child(button("commits", tr("Commits"), cx, |s, _, _| s.commits()).h(px(30.)))
                    .child(spacer())
                    .child(
                        primary(
                            "commit",
                            if view.git_busy {
                                tr("Working…")
                            } else {
                                tr("Commit…")
                            },
                            cx,
                            Self::commit_form,
                        )
                        .h(px(30.)),
                    ),
            )
            .into_any_element()
    }

    pub(in crate::ui) fn diff_view(&self, path: &str, cx: &mut Cx) -> AnyElement {
        let p = Palette::new(cx);
        let Some(change) = self
            .view()
            .and_then(|v| v.diff.iter().find(|f| f.path == path))
        else {
            if let Some(view) = self.view() {
                if let Some(message) = &view.diff_error {
                    return empty(p, "circle-alert", "Diff unavailable", message.clone())
                        .into_any_element();
                }
                if view.diff_loading {
                    return empty(p, "git-compare", "Loading changes…", path.to_owned())
                        .into_any_element();
                }
            }
            return empty(
                p,
                "file-check",
                tr("No changes to show"),
                "The file may be clean or outside the current comparison.",
            )
            .into_any_element();
        };
        let nav = self.view().and_then(|v| v.diff_nav.get(path));
        let scroll = nav.map(|n| n.scroll.clone()).unwrap_or_default();
        let selected = nav.and_then(|n| n.selected);
        let location = nav.and_then(|n| n.source_location(change));
        let file = change.path.clone();
        let menu = file.clone();
        let copy = file.clone();
        let path = change
            .previous
            .as_deref()
            .map(|old| format!("{old} → {path}"))
            .unwrap_or_else(|| file.clone());
        let bar = row()
            .flex_shrink_0()
            .w_full()
            .gap(px(9.))
            .px(px(14.))
            .h(px(43.))
            .border_b_1()
            .border_color(p.edge)
            .child(icon("git-compare", 15.).text_color(p.sub))
            .child(line(path).flex_1().text_size(px(12.5)))
            .child(summary(change.additions, change.deletions, p, cx))
            .when(!change.lines.is_empty(), |s| {
                s.child(self.diff_controls(&change.path, p, cx))
            })
            .child(tool(
                "copy-diff",
                "copy",
                tr("Copy patch"),
                cx,
                move |s, _, cx| {
                    if let Some(change) = s
                        .view()
                        .and_then(|v| v.diff.iter().find(|f| f.path == copy))
                    {
                        s.copy(change.patch(), cx)
                    }
                },
            ))
            .when(!change.deleted, |s| {
                s.child(
                    button("edit-file", tr("Open file"), cx, move |s, w, cx| {
                        s.open_source_file(file.clone(), location, w, cx);
                    })
                    .h(px(27.)),
                )
            })
            .child(tool(
                "file-changes",
                "ellipsis",
                tr("File actions"),
                cx,
                move |s, w, cx| s.change_menu(&menu, w, cx),
            ));
        let lines = change.lines.clone();
        let source_path = change.path.clone();
        let output = if lines.is_empty() {
            empty(
                p,
                "file",
                match change.status.as_str() {
                    "binary" => tr("Binary file"),
                    "too_large" => "Too large for preview",
                    _ => "No textual changes",
                },
                "",
            )
            .into_any_element()
        } else {
            uniform_list(
                format!("diff-{}-{}", self.workspace, change.path),
                lines.len(),
                cx.processor(move |s, range: std::ops::Range<usize>, _, cx| {
                    range
                        .map(|i| {
                            let line = &lines[i];
                            let comment = s.view().and_then(|v| {
                                v.reviews
                                    .iter()
                                    .find(|c| c.matches(&source_path, line, &v.diff_options))
                            });
                            diff_row(line, i, selected == Some(i), comment, p, cx)
                        })
                        .collect()
                }),
            )
            .track_scroll(&scroll)
            .with_width_from_item(change.widest)
            .with_horizontal_sizing_behavior(ListHorizontalSizingBehavior::Unconstrained)
            .w_full()
            .flex_1()
            .into_any_element()
        };
        col()
            .flex_1()
            .w_full()
            .overflow_hidden()
            .child(bar)
            .children(self.diff_query(&change.path, p, cx))
            .child(output)
            .into_any_element()
    }
}
