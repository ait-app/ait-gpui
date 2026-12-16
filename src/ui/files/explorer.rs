use super::*;

mod tree;
pub(in crate::ui) use tree::FileTree;
use tree::{FileRow, hidden};
fn is_under(path: &str, root: &str) -> bool {
    path == root
        || path
            .strip_prefix(root)
            .is_some_and(|tail| tail.starts_with('/'))
}
fn valid_filename(name: &str) -> Result<(), String> {
    if name.trim().is_empty() || name.contains(['/', '\\', '\0']) || matches!(name, "." | "..") {
        Err("Use a single file or folder name.".into())
    } else {
        Ok(())
    }
}

impl Desktop {
    pub(in crate::ui) fn refresh_files(&mut self) {
        if self.workspace().is_none() {
            return;
        }
        self.list_directory(".");
    }

    fn list_directory(&mut self, path: &str) {
        let path = path.to_owned();
        let workspace = self.workspace.clone();
        let id = uuid::Uuid::new_v4();
        let pending = path.clone();
        self.view_mut().tree.loading.insert(path.clone(), id);
        if !self.request(
            "fs.explorer",
            json!({"cwd":self.cwd(),"mode":"list","path":path}),
            move |s, reply, _, cx| {
                if let Some(view) = s.views.get_mut(&workspace)
                    && view.tree.loading.get(&path) == Some(&id)
                {
                    view.tree.loading.remove(&path);
                } else {
                    return;
                }
                if s.workspace != workspace {
                    return;
                }
                let response = checked(reply).and_then(|mut data| {
                    data["directory"]["entries"]
                        .as_array_mut()
                        .map(std::mem::take)
                        .ok_or_else(|| "Folder unavailable.".to_owned())
                });
                let entries = match response {
                    Ok(entries) => entries,
                    Err(message) => {
                        if path == "." {
                            s.view_mut().tree.error = Some(message.clone());
                        }
                        s.fail(message);
                        return;
                    }
                };
                let (hidden, sort) = s.explorer_settings();
                let view = s.view_mut();
                if path == "." {
                    view.tree.error = None;
                }
                view.tree.install(path.clone(), entries);
                // Only restore children after their parent has been listed.
                // This avoids reads of stale or hidden paths on reconnect.
                let restore = view.tree.listing[&path]
                    .iter()
                    .filter(|entry| entry["kind"] == "directory")
                    .filter_map(|e| e["path"].as_str())
                    .filter(|p| {
                        view.open_folders.contains(*p)
                            && (hidden || !tree::hidden(p))
                            && !view.tree.loading.contains_key(*p)
                            && (p.split('/').count() <= 5
                                || view
                                    .tree
                                    .reveal
                                    .as_deref()
                                    .is_some_and(|target| is_under(target, p)))
                    })
                    .map(str::to_owned)
                    .collect::<Vec<_>>();
                view.tree.reveal_if_ready(&view.open_folders, hidden, sort);
                for child in restore {
                    s.list_directory(&child);
                }
                if let Some(view) = s.views.get_mut(&workspace)
                    && view.tree.loading.is_empty()
                    && view.tree.reveal.take().is_some()
                {
                    s.fail("This file is no longer in the workspace tree.");
                }
                cx.notify();
            },
        ) {
            self.view_mut().tree.loading.remove(&pending);
        }
    }

    fn explorer_settings(&self) -> (bool, FileSort) {
        let prefs = self.services.prefs.borrow();
        (prefs.show_hidden, prefs.file_sort)
    }

    fn tree_options(&mut self, w: &mut Window, cx: &mut Cx) {
        let (show, sort) = self.explorer_settings();
        let mut choices = Vec::new();
        for (order, name, description) in [
            (
                FileSort::Name,
                tr("Sort by name"),
                "Folders first, then A to Z",
            ),
            (
                FileSort::Modified,
                tr("Sort by modified date"),
                "Most recent first",
            ),
            (FileSort::Size, tr("Sort by size"), "Largest first"),
        ] {
            choices.push(
                Choice::new("list", name, description, move |s, _, cx| {
                    s.services.prefs.borrow_mut().file_sort = order;
                    s.persist(cx);
                    cx.refresh_windows();
                })
                .selected(order == sort),
            );
        }
        choices.push(Choice::new(
            if show { "eye-off" } else { "eye" },
            if show {
                tr("Hide hidden files")
            } else {
                tr("Show hidden files")
            },
            "Names starting with a dot",
            move |s, _, cx| {
                s.services.prefs.borrow_mut().show_hidden = !show;
                if !show {
                    s.refresh_files();
                }
                s.persist(cx);
                cx.refresh_windows();
            },
        ));
        if let Tab::File(path) | Tab::Changes(path) = self.tab() {
            let path = path.clone();
            choices.push(Choice::new(
                "file-search",
                "Reveal active file",
                path.clone(),
                move |s, w, cx| s.reveal_file(&path, w, cx),
            ));
        }
        self.picker(tr("File tree options"), choices, w, cx);
    }

    pub(in crate::ui) fn reveal_file(&mut self, path: &str, w: &mut Window, cx: &mut Cx) {
        if self.workspace().is_none() || path.split('/').any(|p| valid_filename(p).is_err()) {
            return;
        }
        if hidden(path) {
            self.services.prefs.borrow_mut().show_hidden = true;
        }
        let view = self.view_mut();
        view.tree.reveal = Some(path.to_owned());
        let mut parent = parent_dir(path);
        while parent != "." {
            view.open_folders.insert(parent.to_owned());
            parent = parent_dir(parent);
        }
        if self.panel != Panel::Files || self.layout(w).right == 0. {
            self.toggle_panel(Panel::Files, w, cx);
        } else {
            self.refresh_files();
            self.remember_workspace(cx);
        }
    }

    fn open_entry(&mut self, path: &str, directory: bool, w: &mut Window, cx: &mut Cx) {
        if directory {
            if !self.view_mut().open_folders.remove(path) {
                self.view_mut().open_folders.insert(path.to_owned());
                self.list_directory(path);
            }
            self.remember_workspace(cx);
        } else {
            self.open_tab(Tab::File(path.into()), w, cx);
        }
    }

    fn create_entry(&mut self, parent: &str, directory: bool, w: &mut Window, cx: &mut Cx) {
        let parent = parent.to_owned();
        let label = if directory {
            tr("New folder")
        } else {
            tr("New file")
        };
        self.form(
            label,
            format!("Create in {parent}"),
            tr("Create"),
            vec![Field::new(
                tr("Name"),
                if directory { "folder" } else { "file.txt" },
            )],
            w,
            cx,
            move |s, values, _, _| {
                let name = values[0].trim();
                valid_filename(name)?;
                let parent = parent.clone();
                let workspace = s.workspace.clone();
                let params = json!({
                    "cwd":s.cwd(), "parentPath":parent, "name":name,
                    "kind":if directory {"directory"} else {"file"}
                });
                s.rpc("fs.entry.create", params, move |s, data, w, cx| {
                    if workspace != s.workspace {
                        return;
                    }
                    if parent != "." {
                        s.view_mut().open_folders.insert(parent.clone());
                    }
                    s.list_directory(&parent);
                    if let Some(path) = data["path"].as_str() {
                        s.open_entry(path, directory, w, cx);
                    }
                });
                Ok(())
            },
        );
    }
    fn invalidate_path(
        &mut self,
        workspace: &str,
        path: &str,
        next: Option<&str>,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        let Some(view) = self.views.get_mut(workspace) else {
            return;
        };
        view.tree.invalidate(path);
        view.open_folders.retain(|key| !is_under(key, path));
        let removed = |tab: &Tab| matches!(tab,Tab::File(p) if is_under(p,path));
        let active = removed(&view.active);
        let new_path = if let Tab::File(p) = &view.active {
            next.and_then(|new| p.strip_prefix(path).map(|tail| format!("{new}{tail}")))
        } else {
            None
        };
        // An edit can arrive while the host is processing a rename or delete.
        view.tabs
            .retain(|t| !removed(t) || view.editors.get(t).is_some_and(|doc| doc.dirty));
        view.editors.retain(|t, doc| !removed(t) || doc.dirty);
        view.loads.retain(|t, _| !removed(t));
        let reopen = active && !view.tabs.contains(&view.active);
        if reopen {
            view.active = new_path
                .map(Tab::File)
                .or_else(|| view.tabs.last().cloned())
                .unwrap_or_default();
        }
        let current = view.active.clone();
        if self.workspace == workspace {
            self.list_directory(parent_dir(path));
            if reopen && self.page == Page::Workspace {
                self.open_tab(current, w, cx);
            }
        }
    }
    fn entry_menu(&mut self, path: &str, directory: bool, w: &mut Window, cx: &mut Cx) {
        let mut options = vec![];
        let value = path.to_owned();
        if directory {
            for (kind, name, icon) in [
                (false, tr("New file"), "file-plus"),
                (true, tr("New folder"), "folder-plus"),
            ] {
                let parent = value.clone();
                options.push(Choice::new(icon, name, path, move |s, w, cx| {
                    s.create_entry(&parent, kind, w, cx)
                }));
            }
        } else {
            options.push(self.reference_choice(path));
            if self.supports("fs.file.download_token") {
                let path = value.clone();
                options.push(Choice::new(
                    "download",
                    tr("Save a copy…"),
                    "Download the saved file to this computer",
                    move |s, w, cx| s.save_copy(&path, w, cx),
                ));
            }
            let path = value.clone();
            options.push(Choice::new(
                "file-code",
                tr("Open file"),
                "",
                move |s, w, cx| s.open_tab(Tab::File(path.clone()), w, cx),
            ));
        }
        options.extend(self.editor_choice(self.cwd(), Some(path)));
        let copied = value.clone();
        options.push(Choice::new(
            "copy",
            tr("Copy relative path"),
            path,
            move |s, _, cx| s.copy(copied.clone(), cx),
        ));
        let copied = format!("{}/{}", self.cwd().trim_end_matches('/'), value);
        options.push(Choice::new(
            "link",
            tr("Copy full path"),
            "",
            move |s, _, cx| s.copy(copied.clone(), cx),
        ));
        let rename = value.clone();
        options.push(Choice::new("pencil", tr("Rename"), "", move |s, w, cx| {
            let path = rename.clone();
            s.form(
                tr("Rename"),
                path.clone(),
                tr("Rename"),
                vec![Field::new(tr("Name"), "New name").value(filename(&path))],
                w,
                cx,
                move |s, v, _, cx| {
                    if s.edited_files(cx, |p| is_under(p, &path)) {
                        return Err("Save or close edits at this path in all windows first.".into());
                    }
                    let name = v[0].trim();
                    valid_filename(name)?;
                    let workspace = s.workspace.clone();
                    let path = path.clone();
                    s.rpc(
                        "fs.entry.rename",
                        json!({"cwd":s.cwd(),"path":path,"name":name}),
                        move |s, d, w, cx| {
                            s.invalidate_path(&workspace, &path, d["renamedPath"].as_str(), w, cx)
                        },
                    );
                    Ok(())
                },
            );
        }));
        let duplicate = value.clone();
        options.push(Choice::new("files", tr("Duplicate"), "", move |s, _, _| {
            let parent = parent_dir(&duplicate).to_string();
            let workspace = s.workspace.clone();
            s.rpc(
                "fs.entry.duplicate",
                json!({"cwd":s.cwd(),"path":duplicate}),
                move |s, _, _, _| {
                    if s.workspace == workspace {
                        s.list_directory(&parent);
                    }
                },
            );
        }));
        options.push(
            Choice::new("trash", tr("Delete"), "", move |s, w, cx| {
                let path = value.clone();
                s.confirm(
                    "Delete permanently?",
                    format!(
                        "This removes “{path}”{} from the host.",
                        if directory { " and its contents" } else { "" }
                    ),
                    tr("Delete"),
                    w,
                    cx,
                    move |s, _, cx| {
                        if s.edited_files(cx, |p| is_under(p, &path)) {
                            s.fail("Save or close edits at this path in all windows first.");
                            return;
                        }
                        let workspace = s.workspace.clone();
                        let path = path.clone();
                        s.rpc(
                            "fs.entry.delete",
                            json!({"cwd":s.cwd(),"path":path}),
                            move |s, _, w, cx| s.invalidate_path(&workspace, &path, None, w, cx),
                        );
                    },
                );
            })
            .danger(),
        );
        self.picker(filename(path), options, w, cx);
    }

    #[cfg(all(unix, feature = "ui-smoke"))]
    pub(in crate::ui) fn explorer_contains(&self, path: &str) -> bool {
        let (show, sort) = self.explorer_settings();
        self.view().is_some_and(|v| {
            v.tree
                .rows(&v.open_folders, show, sort)
                .iter()
                .any(|row| row.path == path)
        })
    }

    pub(super) fn explorer(&self, p: Palette, cx: &mut Cx) -> AnyElement {
        let Some(view) = self.view() else {
            return div().into_any_element();
        };
        let (hidden, sort) = self.explorer_settings();
        let rows = view.tree.rows(&view.open_folders, hidden, sort);
        let scroll = view.tree.scroll.clone();
        let toolbar = row()
            .w_full()
            .flex_shrink_0()
            .h(px(40.))
            .px(px(8.))
            .child(title(tr("Files")).text_size(px(12.5)))
            .child(spacer())
            .child(tool(
                "find-file",
                "search",
                {
                    let hint = self.key_hint(Binding::FindFile);
                    if hint.is_empty() {
                        tr("Open file").into()
                    } else {
                        format!("Open file · {hint}")
                    }
                },
                cx,
                Self::find_file,
            ))
            .child(tool(
                "add-file",
                "file-plus",
                tr("New file"),
                cx,
                |s, w, cx| s.create_entry(".", false, w, cx),
            ))
            .child(tool(
                "add-dir",
                "folder-plus",
                tr("New folder"),
                cx,
                |s, w, cx| s.create_entry(".", true, w, cx),
            ))
            .child(tool(
                "collapse-tree",
                "fold-vertical",
                tr("Collapse folders"),
                cx,
                |s, _, cx| {
                    s.view_mut().open_folders.clear();
                    s.remember_workspace(cx);
                },
            ))
            .child(tool(
                "tree-options",
                "ellipsis",
                tr("File tree options"),
                cx,
                Self::tree_options,
            ));
        let mut panel = col().size_full().child(toolbar);
        if let Some(err) = &view.tree.error {
            panel = panel.child(empty(p, "folder", "Could not open folder", err));
        } else if rows.is_empty() && view.tree.loading.contains_key(".") {
            panel = panel.child(empty(p, "folder", "Opening folder…", ""));
        } else if rows.is_empty() {
            panel = panel.child(empty(
                p,
                "folder",
                tr("No files"),
                "Use the file or folder button to create one.",
            ));
        } else {
            panel = panel.child(
                gpui::uniform_list(
                    format!("tree-{}", self.workspace),
                    rows.len(),
                    cx.processor(move |s, range: std::ops::Range<usize>, _, cx| {
                        range
                            .map(|i| {
                                let FileRow {
                                    path,
                                    directory,
                                    expanded,
                                    depth,
                                    detail,
                                } = &rows[i];
                                let active =
                                    matches!(s.tab(),Tab::File(selected) if selected==path);
                                let file = path.clone();
                                let menu = file.clone();
                                let context = file.clone();
                                let folder = *directory;
                                let symbol = if folder {
                                    if *expanded { "folder-open" } else { "folder" }
                                } else {
                                    file_icon(filename(path))
                                };
                                row().w_full().h(px(28.)).px(px(6.)).child(
                                    row()
                                        .w_full()
                                        .h_full()
                                        .rounded(px(5.))
                                        .when(active, |s| s.bg(p.selected))
                                        .hover(move |s| s.bg(p.hover))
                                        .on_mouse_down(
                                            MouseButton::Right,
                                            cx.listener(move |s, _, w, cx| {
                                                s.entry_menu(&context, folder, w, cx)
                                            }),
                                        )
                                        .child(
                                            clickable(
                                                ("file", i),
                                                file.clone(),
                                                cx,
                                                move |s, w, cx| s.open_entry(&file, folder, w, cx),
                                            )
                                            .aria_selected(active)
                                            .when(folder, |s| s.aria_expanded(*expanded))
                                            .pl(px(6. + (*depth as f32 * 13.).min(125.)))
                                            .gap(px(6.))
                                            .h_full()
                                            .flex_1()
                                            .when(folder, |s| {
                                                s.child(
                                                    icon(
                                                        if *expanded {
                                                            "chevron-down"
                                                        } else {
                                                            "chevron-right"
                                                        },
                                                        11.,
                                                    )
                                                    .text_color(p.faint),
                                                )
                                            })
                                            .when(!folder, |s| s.child(div().w(px(11.))))
                                            .child(icon(symbol, 14.).text_color(if folder {
                                                p.blue
                                            } else {
                                                p.sub
                                            }))
                                            .child(
                                                line(filename(path).to_owned())
                                                    .flex_1()
                                                    .text_size(px(12.5)),
                                            )
                                            .when(
                                                !detail.is_empty(),
                                                |item| {
                                                    item.child(
                                                        muted(p, detail.clone())
                                                            .text_size(px(10.5)),
                                                    )
                                                },
                                            ),
                                        )
                                        .child(
                                            tool(
                                                ("file-menu", i),
                                                "ellipsis",
                                                tr("File actions"),
                                                cx,
                                                move |s, w, cx| s.entry_menu(&menu, folder, w, cx),
                                            )
                                            .size(px(22.))
                                            .text_color(p.faint),
                                        ),
                                )
                            })
                            .collect()
                    }),
                )
                .track_scroll(&scroll)
                .flex_1()
                .w_full(),
            );
        }
        panel
            .child(rule(p))
            .child(
                clickable("files-notes", tr("Workspace notepad"), cx, |s, w, cx| {
                    s.open_tab(Tab::Note, w, cx)
                })
                .gap(px(7.))
                .h(px(32.))
                .m(px(6.))
                .px(px(9.))
                .flex_shrink_0()
                .text_color(p.sub)
                .hover(move |s| s.bg(p.hover))
                .child(icon("notebook-pen", 15.))
                .child(line(tr("Workspace notepad"))),
            )
            .into_any_element()
    }
}
pub(super) fn file_icon(name: &str) -> &'static str {
    match name.rsplit('.').next().unwrap_or_default() {
        "md" | "txt" => "file-text",
        "toml" | "yml" | "yaml" => "file-cog",
        "json" | "jsonl" | "jsonc" => "file-braces",
        "svg" | "png" | "jpg" | "webp" | "jpeg" | "gif" => "file-image",
        "ts" | "js" | "jsx" | "tsx" | "rs" | "py" | "go" | "css" | "html" | "cpp" | "java" => {
            "file-code"
        }
        _ => "file",
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn path_operations_treat_a_folder_as_a_whole_component() {
        assert!(is_under("src/lib.rs", "src"));
        assert!(!is_under("src-old/lib.rs", "src"));
        assert!(valid_filename("../project").is_err());
        assert_eq!(parent_dir("README.md"), ".");
        assert_eq!(filename("src/ui/mod.rs"), "mod.rs");
    }
}
