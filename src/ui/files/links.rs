use super::*;

impl Desktop {
    pub(in crate::ui) fn workspace_markdown(&self, id: String, body: &str, cx: &Cx) -> TextView {
        let view = cx.weak_entity();
        rich_text(id, body).on_link_click(move |href, event, w, cx| {
            if matches!(event,gpui::ClickEvent::Mouse(click) if click.up.button==MouseButton::Right)
            {
                return;
            }
            if let Some(url) = web_address(href) {
                cx.open_url(&url);
            } else {
                let _ = view.update(cx, |s, cx| s.follow_file_link(href, w, cx));
            }
        })
    }

    pub(in crate::ui) fn follow_file_link(&mut self, href: &str, w: &mut Window, cx: &mut Cx) {
        let Some(link) = FileLink::parse(href, self.cwd()) else {
            self.fail("This link does not identify a file in the current workspace.");
            cx.notify();
            return;
        };
        let tab = self.tab().clone();
        let workspace = self.workspace.clone();
        let location = link.location;
        if !link.lookup || !self.supports("directory.suggestions") {
            self.open_source_file(link.path, location, w, cx);
            return;
        }
        let mut params = file_query(self.cwd(), &link.path, false, 30);
        params["matchMode"] = json!("suffix");
        self.rpc("directory.suggestions", params, move |s, data, w, cx| {
            if s.page != Page::Workspace
                || s.tab() != &tab
                || s.workspace != workspace
                || s.modal.is_some()
            {
                return;
            }
            let mut paths = suggested_paths(&data, s.cwd())
                .filter(|(path, dir)| {
                    !dir && filename(path) == link.path && !path.contains(['\\', ':'])
                })
                .map(|(path, _)| path)
                .collect::<Vec<_>>();
            paths.sort();
            paths.dedup();
            if paths.is_empty() || paths.contains(&link.path) {
                s.open_source_file(link.path, location, w, cx);
            } else if paths.len() == 1 {
                s.open_source_file(paths.remove(0), location, w, cx);
            } else {
                let choices = paths
                    .into_iter()
                    .map(|path| {
                        Choice::new("file", path.clone(), "", move |s, w, cx| {
                            s.open_source_file(path.clone(), location, w, cx)
                        })
                    })
                    .collect();
                s.picker("Choose a workspace file", choices, w, cx);
            }
        });
    }
    pub(super) fn open_source_file(
        &mut self,
        path: String,
        location: Option<SourceLocation>,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        let tab = Tab::File(path);
        self.open_tab(tab.clone(), w, cx);
        if let Some(location) = location {
            self.view_mut().source_location = Some((tab, location));
            self.focus_document(w, cx);
        }
        cx.notify();
    }
}
