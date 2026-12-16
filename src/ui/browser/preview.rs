//! Static workspace reader. Only a deliberate navigation starts a request.
//! Responses, addresses and the back stack live for the lifetime of the tab.
use super::content::{Body, Document};
use super::*;
use crate::transport::preview::fetch;

struct Load(uuid::Uuid, tokio::task::AbortHandle);
impl Drop for Load {
    fn drop(&mut self) {
        self.1.abort()
    }
}

#[derive(Default)]
pub(super) struct Reader {
    history: Vec<String>,
    index: usize,
    load: Option<Load>,
    error: Option<String>,
    current: Option<Loaded>,
}

impl Reader {
    fn visit(&mut self, url: &str) {
        if self.history.get(self.index).is_some_and(|s| s == url) {
            return;
        }
        self.history.truncate(self.index + 1);
        self.history.push(url.into());
        if self.history.len() > 50 {
            self.history.remove(0);
        }
        self.index = self.history.len() - 1;
    }
    fn go(&mut self, by: isize) -> Option<String> {
        let new_index = self.index.checked_add_signed(by)?;
        let value = self.history.get(new_index)?.clone();
        self.index = new_index;
        Some(value)
    }
}

struct Loaded {
    document: Document,
    editor: Option<Entity<EditorState>>,
    source: bool,
    plain: bool,
}
impl Loaded {
    fn setup(&mut self, w: &mut Window, cx: &mut Cx) {
        if let Body::Text {
            view,
            source,
            syntax,
        } = &self.document.body
        {
            let raw = self.source.then_some(source.as_ref()).flatten();
            let value = raw.unwrap_or(view).clone();
            let text = *syntax == "plain" || (*syntax == "html" && raw.is_none());
            let highlight = !text && value.len() < 128 * 1024;
            self.editor = Some(cx.new(|cx| {
                EditorState::new(w, cx)
                    .language(if highlight { *syntax } else { "plain" })
                    .line_number(!text)
                    .indent_guides(false)
                    .searchable(true)
                    .soft_wrap(true)
                    .default_value(value)
            }));
        }
    }
}

impl Desktop {
    pub(super) fn preview_url(
        &mut self,
        id: String,
        url: String,
        add: bool,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        if !self.browser_available() || self.native_browser() || !allowed(&url) {
            return;
        }
        let Ok(address) = Url::parse(&url) else {
            return;
        };
        let host = self.host_id().to_owned();
        let workspace = self.workspace.clone();
        let daemon = self.services.daemon.clone();
        let target = self.connection.target.clone();
        let job = uuid::Uuid::new_v4();
        let runtime = self.services.runtime.clone();
        let Some(page) = self.view_mut().browsers.get_mut(&id) else {
            return;
        };
        let Some(reader) = page.reader.as_mut() else {
            return;
        };
        if add {
            reader.visit(&url)
        }
        reader.load = None;
        reader.current = None;
        reader.error = None;
        page.title = label(address.host_str().unwrap_or_default(), 80);
        page.address
            .update(cx, |state, cx| state.set_value(url.clone(), w, cx));
        page.current = url;
        page.loading = true;
        let expected = host.clone();
        let task = runtime.spawn(async move {
            let response = fetch(daemon, target, &expected, &address).await?;
            tokio::task::spawn_blocking(move || content::parse(&address, response)).await?
        });
        reader.load = Some(Load(job, task.abort_handle()));
        self.focus.focus(w, cx);
        cx.spawn_in(w, async move |view, cx| {
            let result = task.await.map_err(anyhow::Error::from).and_then(|r| r);
            let _ = view.update_in(cx, |s, w, cx| {
                if s.host_id() != host {
                    return;
                }
                let Some(page) = s
                    .views
                    .get_mut(&workspace)
                    .and_then(|v| v.browsers.get_mut(&id))
                else {
                    return;
                };
                let Some(reader) = page.reader.as_mut() else {
                    return;
                };
                if !reader.load.as_ref().is_some_and(|l| l.0 == job) {
                    return;
                }
                page.loading = false;
                reader.load = None;
                match result {
                    Err(e) => reader.error = Some(label(&format!("{e:#}"), 250)),
                    Ok(document) => {
                        if !document.title.is_empty() {
                            page.title = document.title.clone()
                        }
                        let mut loaded = Loaded {
                            document,
                            editor: None,
                            source: false,
                            plain: false,
                        };
                        loaded.setup(w, cx);
                        reader.current = Some(loaded);
                    }
                }
                cx.notify()
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn preview_action(&mut self, action: Action, w: &mut Window, cx: &mut Cx) {
        let Tab::Browser(id) = self.tab().clone() else {
            return;
        };
        let Some(reader) = self
            .view_mut()
            .browsers
            .get_mut(&id)
            .and_then(|b| b.reader.as_mut())
        else {
            return;
        };
        let by = match action {
            Action::Back => -1,
            Action::Forward => 1,
            Action::Reload => 0,
            _ => return,
        };
        if let Some(url) = reader.go(by) {
            self.preview_url(id, url, false, w, cx)
        }
    }

    fn stop_preview(&mut self) {
        let Tab::Browser(id) = self.tab().clone() else {
            return;
        };
        if let Some(page) = self.view_mut().browsers.get_mut(&id)
            && let Some(reader) = page.reader.as_mut()
            && reader.load.take().is_some()
        {
            reader.error = Some("Request canceled.".into());
            page.loading = false;
        }
    }
    pub(in crate::ui) fn find_in_preview(&mut self, cx: &mut Cx) -> bool {
        let Tab::Browser(id) = self.tab().clone() else {
            return false;
        };
        let Some(loaded) = self
            .view_mut()
            .browsers
            .get_mut(&id)
            .and_then(|b| b.reader.as_mut())
            .and_then(|r| r.current.as_mut())
        else {
            return false;
        };
        let Some(editor) = loaded.editor.clone() else {
            return false;
        };
        if let Body::Text {
            syntax: "html",
            view,
            ..
        } = &loaded.document.body
            && !loaded.source
            && reading::readable(view)
        {
            loaded.plain = true;
        }
        editor.update(cx, |e, cx| e.open_search(false, cx));
        cx.notify();
        true
    }
    fn toggle_source(&mut self, w: &mut Window, cx: &mut Cx) {
        let Tab::Browser(id) = self.tab().clone() else {
            return;
        };
        if let Some(loaded) = self
            .view_mut()
            .browsers
            .get_mut(&id)
            .and_then(|b| b.reader.as_mut())
            .and_then(|r| r.current.as_mut())
        {
            loaded.source = !loaded.source && !loaded.plain;
            loaded.plain = false;
            loaded.setup(w, cx);
        }
    }
    fn preview_links(&mut self, w: &mut Window, cx: &mut Cx) {
        let Some(loaded) = self
            .browser()
            .and_then(|b| b.reader.as_ref())
            .and_then(|r| r.current.as_ref())
        else {
            return;
        };
        let current = self.tab().clone();
        let links = loaded
            .document
            .links
            .iter()
            .map(|(name, url)| {
                let url = url.clone();
                let tab = current.clone();
                Choice::new("link", name.clone(), url.clone(), move |s, w, cx| {
                    if s.tab() == &tab {
                        s.navigate(&url, w, cx)
                    }
                })
            })
            .collect();
        self.picker(tr("Page links"), links, w, cx);
    }
    pub(super) fn preview_view(&self, r: &Reader, p: Palette, cx: &mut Cx) -> AnyElement {
        let host = self.connection.host();
        let mut bar = row()
            .h(px(40.))
            .px(px(10.))
            .gap(px(6.))
            .text_size(px(12.))
            .flex_shrink_0()
            .border_b_1()
            .border_color(p.edge)
            .text_color(p.sub)
            .child(icon("server", 13.))
            .child(line(host.clone()).flex_1().min_w_0());
        let content = if r.load.is_some() {
            bar = bar.child(button("cancel-preview", tr("Cancel"), cx, |s, _, _| {
                s.stop_preview()
            }));
            empty(
                p,
                "globe",
                tr("Loading…"),
                "Requesting this address through the workspace host.",
            )
            .into_any_element()
        } else if let Some(error) = &r.error {
            empty(
                p,
                "cloud-alert",
                "Could not load the preview",
                error.clone(),
            )
            .into_any_element()
        } else if let Some(loaded) = &r.current {
            let doc = &loaded.document;
            bar = bar
                .child(
                    line(format!("HTTP {}", doc.status)).text_color(if doc.status >= 400 {
                        p.danger
                    } else {
                        p.accent
                    }),
                )
                .when(self.previous_width > 710., |b| {
                    b.child(line(format!("{} · {} B", doc.mime, doc.size)).max_w(px(210.)))
                })
                .when(!doc.links.is_empty(), |b| {
                    b.child(button(
                        "page-links",
                        format!("{} ({})", tr("Links"), doc.links.len()),
                        cx,
                        Self::preview_links,
                    ))
                })
                .when(
                    matches!(
                        &doc.body,
                        Body::Text {
                            source: Some(_),
                            ..
                        }
                    ),
                    |b| {
                        b.child(button(
                            "preview-source",
                            if loaded.source || loaded.plain {
                                tr("Preview")
                            } else {
                                tr("View source")
                            },
                            cx,
                            Self::toggle_source,
                        ))
                    },
                );
            if let Some(editor) = &loaded.editor {
                let editor = editor.clone();

                bar = bar
                    .child(tool(
                        "preview-find",
                        "search",
                        tr("Find"),
                        cx,
                        |s, _, cx| {
                            s.find_in_preview(cx);
                        },
                    ))
                    .child(tool(
                        "copy-preview",
                        "copy",
                        tr("Copy"),
                        cx,
                        move |s, _, cx| s.copy(editor.read(cx).value().to_string(), cx),
                    ));
            }
            match &doc.body {
                Body::Image(image) => div()
                    .flex()
                    .size_full()
                    .min_h_0()
                    .items_center()
                    .justify_center()
                    .overflow_hidden()
                    .p(px(16.))
                    .child(
                        gpui::img(image.clone())
                            .size_full()
                            .object_fit(gpui::ObjectFit::Contain),
                    )
                    .into_any_element(),
                Body::Text {
                    syntax: "html",
                    view,
                    ..
                } if !loaded.source && !loaded.plain && reading::readable(view) => self
                    .reading_view(
                        loaded.editor.as_ref().unwrap().entity_id(),
                        doc,
                        view,
                        p,
                        cx,
                    ),
                Body::Text { syntax, .. } => {
                    let plain = !loaded.source && matches!(*syntax, "html" | "plain");
                    col()
                        .size_full()
                        .p(px(if plain { 18. } else { 6. }))
                        .overflow_hidden()
                        .when(plain, |v| {
                            v.text_size(px(self.services.prefs.borrow().font_size))
                        })
                        .when(!plain, |v| {
                            v.font_family(Theme::global(cx).mono_font_family.clone())
                                .text_size(Theme::global(cx).mono_font_size)
                        })
                        .child(
                            Editor::new(loaded.editor.as_ref().unwrap())
                                .appearance(false)
                                .bordered(false)
                                .readonly(true)
                                .size_full(),
                        )
                        .into_any_element()
                }
            }
        } else {
            empty(p,"globe",tr("Workspace preview"),
                format!("Enter an HTTP or HTTPS address to request it from {host}. Localhost refers to that computer. Preview shows static content without scripts or cookies.")).into_any_element()
        };
        col()
            .flex_1()
            .w_full()
            .overflow_hidden()
            .child(bar)
            .child(content)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn history_stays_in_tab_and_new_visits_replace_forward_entries() {
        let mut r = Reader::default();
        assert!(r.go(-1).is_none());
        r.visit("a");
        r.visit("b");
        r.visit("c");
        assert_eq!(r.go(-1).as_deref(), Some("b"));
        r.visit("d");
        r.visit("d");
        assert!(r.go(1).is_none());
        assert_eq!(r.go(-1).as_deref(), Some("b"));
        for item in 0..80 {
            r.visit(&item.to_string())
        }
        assert_eq!(r.history.len(), 50);
        assert_eq!(r.go(-49).as_deref(), Some("30"));
    }
}
