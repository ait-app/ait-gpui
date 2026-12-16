use super::*;
use gpui::{Image, component::input::TabSize, img};
use std::sync::Arc;

pub(in crate::ui) struct Document {
    pub dirty: bool,
    editor: Entity<EditorState>,
    options: EditorOptions,
    saved: String,
    modified: String,
    revision: String,
    size: usize,
    binary: bool,
    image: Option<Arc<Image>>,
    decoding: bool,
    preview: bool,
    saving: bool,
    changed: bool,
    crlf: bool,
}

fn selection_lines(body: &str, range: std::ops::Range<usize>) -> Option<(u32, u32)> {
    if range.is_empty() {
        return None;
    }
    let value = body.get(range.clone())?;
    let start = body[..range.start].matches('\n').count() as u32 + 1;
    let count = value
        .strip_suffix('\n')
        .unwrap_or(value)
        .matches('\n')
        .count() as u32;
    Some((start, start + count))
}

fn source_range(body: &str, location: SourceLocation) -> std::ops::Range<usize> {
    let start_of = |line: u32| {
        if line <= 1 {
            return 0;
        }
        body.match_indices('\n')
            .nth((line - 2) as usize)
            .map_or(body.len(), |(pos, _)| pos + 1)
    };
    let line = start_of(location.line);
    let text = body[line..].split('\n').next().unwrap_or("");
    let start = line
        + text
            .char_indices()
            .nth(location.column.saturating_sub(1) as usize)
            .map_or(text.len(), |(pos, _)| pos);
    let end = location
        .end_line
        .map(|last| {
            let offset = start_of(last);
            offset + body[offset..].find('\n').unwrap_or(body.len() - offset)
        })
        .unwrap_or(start);
    start..end.max(start)
}

fn tab_size(options: EditorOptions) -> TabSize {
    TabSize {
        tab_size: usize::from(options.tab_size),
        hard_tabs: options.hard_tabs,
    }
}

fn language(path: &str) -> &'static str {
    match path
        .rsplit('.')
        .next()
        .unwrap_or(path)
        .to_ascii_lowercase()
        .as_str()
    {
        "rs" => "rust",
        "js" | "jsx" | "mjs" | "cjs" => "javascript",
        "ts" => "typescript",
        "tsx" => "tsx",
        "md" | "markdown" => "markdown",
        "toml" => "toml",
        "html" | "htm" => "html",
        "css" => "css",
        "json" | "jsonl" => "json",
        "yaml" | "yml" => "yaml",
        "sh" | "bash" | "zsh" => "bash",
        "py" => "python",
        "go" => "go",
        "java" => "java",
        "c" | "h" => "c",
        "cpp" | "cc" | "hpp" => "cpp",
        "sql" => "sql",
        "php" => "php",
        "swift" => "swift",
        "cs" => "c_sharp",
        "lua" => "lua",
        "xml" | "svg" => "xml",
        "kt" => "kotlin",
        "rb" => "ruby",
        "dockerfile" => "dockerfile",
        _ => "plaintext",
    }
}

fn is_picture(path: &str) -> bool {
    path.rsplit_once('.').is_some_and(|(_, ext)| {
        matches!(
            ext.to_ascii_lowercase().as_str(),
            "png" | "jpg" | "jpeg" | "webp" | "gif" | "bmp" | "ico" | "tiff" | "tif"
        )
    })
}

fn normalize(text: &str) -> (String, bool) {
    let crlf = text.contains("\r\n") && text.matches('\n').count() == text.matches("\r\n").count();
    (
        if crlf {
            text.replace("\r\n", "\n")
        } else {
            text.into()
        },
        crlf,
    )
}

impl Desktop {
    pub(in crate::ui) fn watch_file(&mut self, tab: &Tab) {
        if let Tab::File(path) = tab
            && self.supports("fs.file.subscribe")
        {
            self.subscribe(
                Stream::File,
                "fs.file.subscribe",
                json!({"cwd":self.cwd(),"path":path}),
                |s, data, _, _| s.file_changed(&data["initial"]),
            );
        }
    }
    pub(in crate::ui) fn file_changed(&mut self, version: &Value) {
        let tab = self.tab().clone();
        if !matches!(&tab,Tab::File(path) if version["path"]==*path) {
            return;
        }
        let Some(doc) = self.view_mut().editors.get_mut(&tab) else {
            return;
        };
        if doc.saving {
            return;
        }
        if version["status"] != "ready" {
            doc.changed = true;
            return;
        }
        let different = if !doc.revision.is_empty() && version["revision"].is_string() {
            version["revision"] != doc.revision
        } else {
            version["modifiedAt"] != doc.modified
        };
        if different {
            if doc.dirty {
                doc.changed = true;
            } else {
                self.fetch_document(tab);
            }
        }
    }

    pub(in crate::ui) fn go_to_line(&mut self, w: &mut Window, cx: &mut Cx) {
        let Some((line, column)) = self.document_location(cx) else {
            return;
        };
        let tab = self.tab().clone();
        let workspace = self.workspace.clone();
        self.form(
            tr("Go to line"),
            "Enter a line number or a line and column, such as 12:4.",
            "Go",
            vec![Field::new("Line and column", "1:1").value(format!("{line}:{column}"))],
            w,
            cx,
            move |s, values, w, cx| {
                if s.workspace != workspace || s.tab() != &tab {
                    return Err("The active document changed.".into());
                }
                let raw = values[0].trim();
                let (first, second) = raw.split_once(':').unwrap_or((raw, "1"));
                let positive = |number: &str| number.trim().parse::<u32>().ok().filter(|&n| n > 0);
                let (Some(line), Some(column)) = (positive(first), positive(second)) else {
                    return Err("Line and column must both be positive numbers.".into());
                };
                let doc = s
                    .view()
                    .and_then(|v| v.editors.get(&tab))
                    .filter(|doc| !doc.binary)
                    .ok_or("The file is no longer open.")?;
                let total = doc.editor.read(cx).value().matches('\n').count() + 1;
                if line as usize > total {
                    return Err(format!("Enter a line between 1 and {total}."));
                }
                s.view_mut().source_location = Some((
                    tab.clone(),
                    SourceLocation {
                        line,
                        column,
                        end_line: None,
                    },
                ));
                s.focus_document(w, cx);
                Ok(())
            },
        );
    }

    pub(in crate::ui) fn document_location(&self, cx: &Cx) -> Option<(u32, u32)> {
        if self.page != Page::Workspace {
            return None;
        }
        let doc = self.view()?.editors.get(self.tab())?;
        if doc.binary || doc.preview {
            return None;
        }
        let pos = doc.editor.read(cx).cursor_position();
        Some((pos.line + 1, pos.character + 1))
    }
    #[cfg(all(unix, feature = "ui-smoke"))]
    pub(in crate::ui) fn search_open(&self, cx: &Cx, query: &str) -> bool {
        let Some(doc) = self.view().and_then(|v| v.editors.get(self.tab())) else {
            return false;
        };
        let search = doc.editor.read(cx).search_session();
        search.open && search.query == query
    }
    pub(in crate::ui) fn update_document_options(&mut self, window: &mut Window, cx: &mut Cx) {
        let options = self.services.prefs.borrow().editor;
        for view in self.views.values_mut() {
            for (tab, doc) in &mut view.editors {
                if doc.options == options || doc.binary {
                    continue;
                }
                let note = tab == &Tab::Note;
                let markdown = note || matches!(tab,Tab::File(p) if language(p)=="markdown");
                doc.editor.update(cx, |editor, cx| {
                    editor.set_line_number(options.line_numbers && !note, window, cx);
                    editor.set_indent_guides(options.indent_guides && !note, window, cx);
                    editor.set_show_whitespaces(options.whitespace, window, cx);
                    editor.set_tab_size(tab_size(options), cx);
                    editor.set_soft_wrap(markdown || options.wrap_code, window, cx);
                });
                doc.options = options;
            }
        }
    }

    pub(in crate::ui) fn focus_document(&mut self, window: &mut Window, cx: &mut Cx) {
        self.update_document_options(window, cx);
        let active = self.tab().clone();
        let workspace = self.view_mut();
        if let Some(doc) = workspace.editors.get_mut(&active)
            && let Some((tab, location)) = workspace.source_location.take()
            && tab == active
            && !doc.binary
        {
            doc.preview = false;
            doc.editor.update(cx, |editor, cx| {
                let range = source_range(editor.value().as_ref(), location);
                editor.set_selected_range_with_direction(range, true, cx);
            });
        }
        if let Some(doc) = self.view().and_then(|v| v.editors.get(self.tab()))
            && !doc.binary
            && !doc.preview
        {
            doc.editor.update(cx, |e, cx| e.focus(window, cx));
        } else {
            self.focus.focus(window, cx);
        }
    }

    pub(in crate::ui) fn fetch_document(&mut self, tab: Tab) {
        let workspace = self.workspace.clone();
        let nonce = uuid::Uuid::new_v4();
        let (method, params) = match &tab {
            Tab::Note => ("workspace.notepad.get", json!({"workspaceId":workspace})),
            Tab::File(path) => (
                "fs.explorer",
                json!({"cwd":self.cwd(),"path":path,"mode":"file","acceptBinary":true,"maxBytes":PREVIEW_LIMIT}),
            ),
            _ => return,
        };
        self.view_mut().loads.insert(tab.clone(), nonce);
        self.view_mut().file_errors.remove(&tab);
        let backup = tab.clone();
        if !self.request(method, params, move |s, reply, w, cx| {
            let Some(view) = s.views.get_mut(&workspace) else {
                return;
            };
            if view.loads.get(&tab) != Some(&nonce) || !view.tabs.contains(&tab) {
                return;
            }
            view.loads.remove(&tab);
            let data = match checked(reply) {
                Ok(data) => data,
                Err(e) => {
                    view.file_errors.insert(tab, e.clone());
                    s.fail(e);
                    return;
                }
            };
            let note = tab == Tab::Note;
            let path = match &tab {
                Tab::File(path) => path.as_str(),
                _ => "Notepad.md",
            };
            let file = if note { &data } else { &data["file"] };
            let binary = file["kind"] == "binary";
            let body = file[if note { "text" } else { "content" }].as_str();
            if !binary && body.is_none() {
                view.file_errors
                    .insert(tab, "No file content was returned.".to_string());
                return;
            }
            let (saved, crlf) = normalize(if binary { "" } else { body.unwrap_or_default() });
            let syntax = language(path);
            let options = s.services.prefs.borrow().editor;
            let editor = cx.new(|cx| {
                EditorState::new(w, cx)
                    .language(syntax)
                    .line_number(!note && options.line_numbers)
                    .indent_guides(!note && options.indent_guides)
                    .show_whitespaces(options.whitespace)
                    .tab_size(tab_size(options))
                    .searchable(true)
                    .soft_wrap(note || syntax == "markdown" || options.wrap_code)
                    .default_value(saved.clone())
            });
            let wid = workspace.clone();
            let item = tab.clone();
            cx.subscribe_in(&editor, w, move |s, editor, event: &InputEvent, _, cx| {
                if matches!(event, InputEvent::Change)
                    && let Some(view) = s.views.get_mut(&wid)
                    && let Some(doc) = view.editors.get_mut(&item)
                    && doc.editor == *editor
                {
                    // A reload response may never replace keystrokes typed since the request.
                    view.loads.remove(&item);
                    doc.dirty = editor.read(cx).value().as_ref() != doc.saved;
                    cx.notify();
                }
            })
            .detach();
            let decoding = binary && is_picture(path) && body.is_some();
            let editor_id = editor.entity_id();
            let doc = Document {
                dirty: false,
                saving: false,
                changed: false,
                crlf,
                saved,
                editor,
                options,
                modified: text(file, if note { "updatedAt" } else { "modifiedAt" }),
                revision: text(file, "revision"),
                size: file["size"]
                    .as_u64()
                    .map_or_else(|| body.unwrap_or_default().len(), |n| n as usize),
                binary,
                image: None,
                decoding,
                preview: view.editors.get(&tab).is_some_and(|doc| doc.preview),
            };
            view.editors.insert(tab.clone(), doc);
            if decoding {
                let wid = workspace.clone();
                let item = tab.clone();
                let mut data = data;
                if let Value::String(bytes) = data["file"]["content"].take() {
                    cx.spawn(async move |view, cx| {
                        let image = cx
                            .background_executor()
                            .spawn(async move { images::decode(&bytes).ok() })
                            .await;
                        let _ = view.update(cx, |s, cx| {
                            if let Some(view) = s.views.get_mut(&wid)
                                && let Some(doc) = view.editors.get_mut(&item)
                                && doc.editor.entity_id() == editor_id
                            {
                                doc.image = image;
                                doc.decoding = false;
                                cx.notify();
                            }
                        });
                    })
                    .detach();
                }
            }
            if s.workspace == workspace
                && s.tab() == &tab
                && s.page == Page::Workspace
                && s.modal.is_none()
            {
                s.focus_document(w, cx);
            }
        }) {
            self.view_mut().loads.remove(&backup);
            self.view_mut()
                .file_errors
                .insert(backup, "File unavailable while disconnected.".to_owned());
        }
    }
    pub(in crate::ui) fn reload_document(&mut self, window: &mut Window, cx: &mut Cx) {
        let tab = self.tab().clone();
        if self
            .view()
            .and_then(|v| v.editors.get(&tab))
            .is_some_and(|d| d.dirty)
        {
            self.confirm(
                "Reload from host?",
                "Your unsaved edits will be replaced after the file is fetched.",
                tr("Reload"),
                window,
                cx,
                move |s, _, _| s.fetch_document(tab.clone()),
            );
        } else {
            self.fetch_document(tab);
        }
    }

    pub(in crate::ui) fn save_document(&mut self, _: &mut Window, cx: &mut Cx) {
        if self.page != Page::Workspace {
            return;
        }
        let workspace = self.workspace.clone();
        let tab = self.tab().clone();
        let Some(doc) = self.view().and_then(|v| v.editors.get(&tab)) else {
            return;
        };
        if doc.saving || doc.binary || !doc.dirty {
            return;
        }
        let note = tab == Tab::Note;
        let value = doc.editor.read(cx).value().to_string();
        let contents = if doc.crlf {
            value.replace('\n', "\r\n")
        } else {
            value.clone()
        };
        let bytes = contents.len();
        let limit = if note { 262_144 } else { 1_048_576 };
        if bytes > limit {
            self.fail(format!(
                "The host accepts edits up to {}.",
                pretty_size(limit)
            ));
            return;
        }
        let (method, params) = if note {
            (
                "workspace.notepad.write",
                json!({"workspaceId":workspace,"expected":doc.revision,"text":contents}),
            )
        } else if let Tab::File(path) = &tab {
            let mut body = json!({"cwd":self.cwd(),"path":path,"content":contents,"expectedModifiedAt":doc.modified});
            if !doc.revision.is_empty() {
                body["expectedRevision"] = json!(doc.revision);
            }
            ("fs.file.write", body)
        } else {
            return;
        };
        let editor = doc.editor.clone();
        let key = tab.clone();
        if self.request(method, params, move |s, reply, _, cx| {
            let Some(doc) = s
                .views
                .get_mut(&workspace)
                .and_then(|view| view.editors.get_mut(&tab))
                .filter(|d| d.editor == editor)
            else {
                return;
            };
            doc.saving = false;
            let data = match reply {
                Err(e) => {
                    s.fail(e);
                    return;
                }
                Ok(data) => data,
            };
            let result = if note { &data } else { &data["result"] };
            if result["status"] == "conflict"
                || (note && result["accepted"] == false && result["revision"] != doc.revision)
            {
                doc.changed = true;
                s.fail("The host version changed. Your edits are still here.");
                return;
            }
            if !(if note {
                result["accepted"] == true
            } else {
                result["status"] == "written"
            }) {
                s.fail(
                    result["error"]
                        .as_str()
                        .or(data["error"].as_str())
                        .unwrap_or("Save failed. Your edits are still here."),
                );
                return;
            }
            doc.revision = text(result, "revision");
            doc.modified = text(result, if note { "updatedAt" } else { "modifiedAt" });
            doc.size = bytes;
            doc.saved = value;
            doc.changed = false;
            doc.dirty = doc.editor.read(cx).value().as_ref() != doc.saved;
            s.success(if note { "Notepad saved" } else { "File saved" });
            if s.workspace == workspace && s.panel_open && !note {
                s.load_panel();
            }
        }) && let Some(doc) = self.view_mut().editors.get_mut(&key)
        {
            doc.saving = true;
        }
        cx.notify();
    }

    fn compare_document(&mut self, _: &mut Window, cx: &mut Cx) {
        let tab = self.tab().clone();
        let Some(doc) = self.view().and_then(|v| v.editors.get(&tab)) else {
            return;
        };
        let editor = doc.editor.clone();
        let (method, params) = match &tab {
            Tab::Note => (
                "workspace.notepad.get",
                json!({"workspaceId":self.workspace}),
            ),
            Tab::File(path) => (
                "fs.explorer",
                json!({"cwd":self.cwd(),"path":path,"mode":"file","acceptBinary":true,"maxBytes":1_048_576}),
            ),
            _ => return,
        };
        self.rpc(method, params, move |s, d, w, cx| {
            if !s
                .view()
                .and_then(|v| v.editors.get(&tab))
                .is_some_and(|doc| doc.editor == editor)
            {
                return;
            }
            let file = if tab == Tab::Note { &d } else { &d["file"] };
            let Some(body) = file[if tab == Tab::Note { "text" } else { "content" }]
                .as_str()
                .filter(|_| file["kind"] != "binary")
            else {
                return;
            };
            let remote = body.to_owned();
            let actions = vec![
                Choice::new("copy", "Copy host version", "", move |s, _, cx| {
                    s.copy(remote.clone(), cx)
                }),
                Choice::new(
                    "refresh-cw",
                    tr("Reload from host"),
                    "",
                    Self::reload_document,
                )
                .danger(),
            ];
            s.reader(
                "Current host version",
                format!("~~~~\n{body}\n~~~~"),
                actions,
                w,
                cx,
            );
        });
        cx.notify();
    }

    fn attach_document(&mut self, w: &mut Window, cx: &mut Cx) {
        let Tab::File(path) = self.tab().clone() else {
            return;
        };
        let Some(doc) = self.view().and_then(|v| v.editors.get(self.tab())) else {
            return;
        };
        let lines = if doc.preview || doc.binary {
            None
        } else {
            let editor = doc.editor.read(cx);
            let range = editor.selected_range();
            if range.is_empty() {
                None
            } else if doc.dirty || doc.changed {
                self.fail("Save or reload this file before referencing selected lines.");
                return;
            } else {
                selection_lines(editor.value().as_ref(), range)
            }
        };
        self.add_reference(&path, lines, w, cx);
    }

    pub(in crate::ui) fn document_view(&self, cx: &mut Cx) -> AnyElement {
        let p = Palette::new(cx);
        let Some(view) = self.view() else {
            return div().into_any_element();
        };
        let tab = self.tab();
        let path = if let Tab::File(path) = tab {
            path.as_str()
        } else {
            tr("Workspace notepad")
        };
        let download = matches!(tab, Tab::File(_)) && self.supports("fs.file.download_token");
        let save = |s: &mut Self, w: &mut Window, cx: &mut Cx| {
            if let Tab::File(path) = s.tab().clone() {
                s.save_copy(&path, w, cx);
            }
        };
        let Some(doc) = view.editors.get(tab) else {
            if let Some(reason) = view.file_errors.get(tab) {
                return col()
                    .flex_1()
                    .items_center()
                    .pb(px(40.))
                    .child(empty(
                        p,
                        "file-exclamation-point",
                        "Couldn’t open file",
                        reason.clone(),
                    ))
                    .child(button("retry-read", tr("Retry"), cx, Self::reload_document))
                    .when(self.local() && tab != &Tab::Note, |s| {
                        s.child(tool(
                            "open-editor",
                            "external-link",
                            tr("Open in editor"),
                            cx,
                            Self::open_external,
                        ))
                    })
                    .when(download, |s| {
                        s.child(button("get-copy", tr("Save a copy…"), cx, save))
                    })
                    .into_any_element();
            }
            return empty(p, "file-text", "Opening…", path.to_owned()).into_any_element();
        };
        let markdown = tab == &Tab::Note || language(path) == "markdown";
        let writable = !doc.binary && doc.size <= 1_048_576;
        let content = if let Some(image) = &doc.image {
            col()
                .flex_1()
                .w_full()
                .p(px(14.))
                .child(
                    img(image.clone())
                        .size_full()
                        .object_fit(gpui::ObjectFit::Contain),
                )
                .into_any_element()
        } else if doc.decoding {
            empty(p, "image", "Preparing preview…", path.to_owned()).into_any_element()
        } else if doc.binary {
            empty(
                p,
                "binary",
                tr("Binary file"),
                format!("{} · {}", path, pretty_size(doc.size)),
            )
            .into_any_element()
        } else if doc.preview && markdown {
            col()
                .id("markdown-preview")
                .overflow_y_scroll()
                .w_full()
                .flex_1()
                .p(px(22.))
                .items_center()
                .text_size(px(self.services.prefs.borrow().font_size))
                .line_height(px(self.services.prefs.borrow().font_size * 1.55))
                .child(
                    div()
                        .w_full()
                        .flex_shrink_0()
                        .max_w(px(self.services.prefs.borrow().content_width))
                        .child(rich_text("file-md", &doc.editor.read(cx).value())),
                )
                .into_any_element()
        } else {
            col()
                .w_full()
                .flex_1()
                .font_family(Theme::global(cx).mono_font_family.clone())
                .text_size(Theme::global(cx).mono_font_size)
                .overflow_hidden()
                .child(
                    Editor::new(&doc.editor)
                        .appearance(false)
                        .bordered(false)
                        .readonly(!writable)
                        .size_full(),
                )
                .into_any_element()
        };
        let editor = doc.editor.clone();
        col()
            .flex_1()
            .w_full()
            .overflow_hidden()
            .child(
                row()
                    .h(px(43.))
                    .px(px(13.))
                    .flex_shrink_0()
                    .gap(px(6.))
                    .border_b_1()
                    .border_color(p.edge)
                    .child(
                        icon(
                            if tab == &Tab::Note {
                                "notebook-pen"
                            } else {
                                "file-text"
                            },
                            14.,
                        )
                        .text_color(p.faint),
                    )
                    .child(line(path.to_owned()).flex_1().text_size(px(12.)))
                    .when(doc.dirty, |s| s.child(dot(p.orange)))
                    .child(muted(p, pretty_size(doc.size)))
                    .when(matches!(tab, Tab::File(_)), |s| {
                        s.child(tool(
                            "reference-file",
                            "message-square-plus",
                            if doc.dirty {
                                tr("Add saved file to chat · excludes unsaved edits")
                            } else {
                                tr("Add file or selected lines to chat")
                            },
                            cx,
                            Self::attach_document,
                        ))
                    })
                    .when(download, |s| {
                        s.child(tool(
                            "get-copy",
                            "download",
                            tr("Download saved file"),
                            cx,
                            save,
                        ))
                    })
                    .when(markdown, |s| {
                        s.child(tool(
                            "preview",
                            if doc.preview { "pencil" } else { "eye" },
                            tr("Toggle Markdown preview"),
                            cx,
                            |s, w, cx| {
                                let tab = s.tab().clone();
                                if let Some(doc) = s.view_mut().editors.get_mut(&tab) {
                                    doc.preview = !doc.preview;
                                }
                                s.focus_document(w, cx);
                            },
                        ))
                    })
                    .when(!doc.binary && !doc.preview, |s| {
                        let editor = editor.clone();
                        s.child(tool(
                            "find-text",
                            "search",
                            shortcut(tr("Find in file (Mod+F)")),
                            cx,
                            move |_, _, cx| {
                                editor.update(cx, |state, cx| state.open_search(false, cx));
                            },
                        ))
                    })
                    .when(!doc.binary, |s| {
                        s.child(tool(
                            "copy-file",
                            "copy",
                            tr("Copy contents"),
                            cx,
                            move |s, _, cx| s.copy(editor.read(cx).value().to_string(), cx),
                        ))
                    })
                    .child(tool(
                        "reload-file",
                        "refresh-cw",
                        tr("Reload from host"),
                        cx,
                        Self::reload_document,
                    ))
                    .when(writable, |s| {
                        s.child(
                            button(
                                "save-file",
                                if doc.saving {
                                    tr("Saving…")
                                } else {
                                    tr("Save")
                                },
                                cx,
                                Self::save_document,
                            )
                            .h(px(27.))
                            .when(doc.dirty, |s| {
                                s.bg(p.tinted)
                                    .text_color(p.accent)
                                    .border_color(p.accent.opacity(0.3))
                            })
                            .when(!doc.dirty, |s| s.text_color(p.faint)),
                        )
                    }),
            )
            .when(doc.changed, |s| {
                s.child(
                    row()
                        .w_full()
                        .p(px(8.))
                        .gap(px(9.))
                        .flex_shrink_0()
                        .bg(p.orange.opacity(0.1))
                        .child(icon("triangle-alert", 15.).text_color(p.orange))
                        .child(line("The host version changed.").flex_1())
                        .child(button(
                            "check-host",
                            "View host version",
                            cx,
                            Self::compare_document,
                        )),
                )
            })
            .when(!writable && !doc.binary, |s| {
                s.child(muted(p, "Read only · This file exceeds the 1 MiB edit limit.").p(px(7.)))
            })
            .child(content)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn selected_lines_exclude_a_trailing_newline_and_follow_utf8_boundaries() {
        let body = "1\n日本\n3\n";
        assert_eq!(selection_lines(body, 2..9), Some((2, 2)));
        assert_eq!(selection_lines(body, 0..10), Some((1, 3)));
        assert_eq!(selection_lines(body, 2..2), None);
        assert_eq!(selection_lines(body, 3..9), None);
    }
    #[test]
    fn workspace_link_coordinates_count_characters_and_clamp_stale_ranges() {
        let source = "first\n界xyz\nnext\n";
        let mut target = SourceLocation {
            line: 2,
            column: 2,
            end_line: Some(3),
        };
        assert_eq!(&source[source_range(source, target)], "xyz\nnext");
        target.line = u32::MAX;
        assert_eq!(source_range(source, target), source.len()..source.len());
    }

    #[test]
    fn editor_normalizes_only_uniform_windows_line_endings() {
        assert_eq!(normalize("a\r\nb\r\n"), ("a\nb\n".into(), true));
        assert_eq!(normalize("a\r\nb\n"), ("a\r\nb\n".into(), false));
    }
}
