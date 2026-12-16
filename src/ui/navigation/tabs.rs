//! Reorder existing tab identities. Moving a tab must never open a second
//! terminal stream, reset a draft, or invalidate a pending editor save.
use super::*;

#[derive(Clone)]
struct DragTab {
    owner: gpui::EntityId,
    workspace: String,
    tab: Tab,
    symbol: &'static str,
    name: String,
    index: usize,
}

impl Render for DragTab {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::new(cx);
        row()
            .bg(p.bg)
            .border_1()
            .border_color(p.edge)
            .rounded(px(7.))
            .shadow_md()
            .px(px(9.))
            .gap(px(7.))
            .h(px(30.))
            .max_w(px(208.))
            .text_size(px(12.5))
            .text_color(p.ink)
            .child(icon(self.symbol, 13.))
            .child(line(self.name.clone()))
    }
}

impl Desktop {
    fn tab_label(&self, tab: &Tab) -> (&'static str, String) {
        match tab {
            Tab::New | Tab::Draft(_) => {
                let key = tab.draft_key(&self.workspace).unwrap();
                let mut name = self
                    .drafts
                    .get(&key)
                    .map(|d| label(d.text.trim(), 32))
                    .unwrap_or_default();
                if name.is_empty()
                    && !self.modified_drafts.contains(&key)
                    && let Some(text) = self
                        .services
                        .prefs
                        .borrow()
                        .host_layouts
                        .get(self.host_id())
                        .and_then(|h| h.drafts.get(&key))
                {
                    name = label(text.trim(), 32);
                }
                if name.is_empty() {
                    name = tr("New agent").into();
                }
                ("square-pen", name)
            }
            Tab::Agent(id) => (
                "message-square",
                self.dir
                    .agents
                    .rows
                    .get(id)
                    .map_or_else(|| tr("Agent").into(), Agent::name),
            ),
            Tab::Terminal(id) => (
                "terminal",
                self.view()
                    .and_then(|v| v.terminals.iter().find(|t| t.id == *id))
                    .map_or(tr("Terminal"), Terminal::name)
                    .to_owned(),
            ),
            Tab::Note => ("notebook-pen", tr("Notepad").into()),
            Tab::Bot => ("bot", tr("Workspace bot").into()),
            Tab::WorkspaceSettings => ("settings", tr("Workspace settings").into()),
            Tab::File(path) => ("file-code", filename(path).to_owned()),
            Tab::Changes(path) => ("git-compare", filename(path).to_owned()),
            Tab::Browser(id) => (
                "globe",
                self.view()
                    .and_then(|v| v.browsers.get(id))
                    .map(|b| label(&b.title, 33))
                    .unwrap_or_else(|| tr("Browser").into()),
            ),
            Tab::Script(name) => ("play", name.clone()),
        }
    }

    fn list_open_tabs(&mut self, w: &mut Window, cx: &mut Cx) {
        let Some(view) = self.view() else { return };
        let options = view
            .tabs
            .iter()
            .map(|tab| {
                let (icon, name) = self.tab_label(tab);
                let hint = match tab {
                    Tab::File(path) | Tab::Changes(path) => path.to_owned(),
                    Tab::Agent(id) => self
                        .dir
                        .agents
                        .rows
                        .get(id)
                        .map(|a| format!("{} · {}", provider_label(&a.provider), a.model()))
                        .unwrap_or_default(),
                    Tab::Script(_) => "Script".into(),
                    Tab::Terminal(_) => tr("Terminal").into(),
                    Tab::Browser(_) => self.browser_hint().into(),
                    _ => String::new(),
                };
                let pick = tab.clone();
                Choice::new(icon, name, hint, move |s, w, cx| {
                    s.open_tab(pick.clone(), w, cx)
                })
                .selected(tab == self.tab())
            })
            .collect();
        self.picker(tr("Workspace tabs"), options, w, cx);
    }

    fn reorder_tab(&mut self, source: &Tab, target: &Tab, cx: &mut Cx) {
        if self.page != Page::Workspace || source == target || self.workspace().is_none() {
            return;
        }
        let view = self.view_mut();
        let Some(from) = view.tabs.iter().position(|tab| tab == source) else {
            return;
        };
        let Some(to) = view.tabs.iter().position(|tab| tab == target) else {
            return;
        };
        let old = view.tabs.remove(from);
        view.tabs.insert(to, old);
        if let Some(index) = view.tabs.iter().position(|tab| tab == &view.active) {
            view.tab_scroll.scroll_to_item(index);
        }
        self.remember_workspace(cx);
        cx.notify();
    }

    pub(in crate::ui) fn move_tab(&mut self, tab: Tab, shift: isize, cx: &mut Cx) {
        let Some(view) = self.view() else { return };
        let Some(index) = view.tabs.iter().position(|t| t == &tab) else {
            return;
        };
        let Some(other) = index
            .checked_add_signed(shift)
            .and_then(|i| view.tabs.get(i))
            .cloned()
        else {
            return;
        };
        self.reorder_tab(&tab, &other, cx);
    }

    pub(super) fn tab_view(&self, p: Palette, cx: &mut Cx) -> impl IntoElement {
        let tabs = self
            .view()
            .map(|view| view.tabs.as_slice())
            .unwrap_or_default();
        row()
            .h(px(38.))
            .flex_shrink_0()
            .border_b_1()
            .border_color(p.edge)
            .child(
                row()
                    .id("tab-bar")
                    .when_some(self.view(), |s, v| s.track_scroll(&v.tab_scroll))
                    .overflow_x_scroll()
                    .flex_1()
                    .gap(px(4.))
                    .px(px(7.))
                    .h_full()
                    .children(tabs.iter().enumerate().map(|(i, tab)| {
                        let active = tab == self.tab();
                        let agent = if let Tab::Agent(id) = tab {
                            self.dir.agents.rows.get(id)
                        } else {
                            None
                        };
                        let (symbol, name) = self.tab_label(tab);
                        let drag = DragTab {
                            owner: cx.entity_id(),
                            workspace: self.workspace.clone(),
                            tab: tab.clone(),
                            symbol,
                            name: name.clone(),
                            index: i,
                        };
                        let target = tab.clone();
                        let middle = tab.clone();
                        let dirty = self
                            .view()
                            .and_then(|v| v.editors.get(tab))
                            .is_some_and(|d| d.dirty);
                        let pick = tab.clone();
                        let close = tab.clone();
                        let context = tab.clone();
                        row()
                            .id(("tab-slot", i))
                            .drag_over::<DragTab>(move |bar, drag, _, _| {
                                if drag.index < i {
                                    bar.border_r_2().border_color(p.accent)
                                } else if drag.index > i {
                                    bar.border_l_2().border_color(p.accent)
                                } else {
                                    bar
                                }
                            })
                            .on_drop(cx.listener(move |s, drag: &DragTab, w, cx| {
                                if drag.owner == cx.entity_id() && drag.workspace == s.workspace {
                                    s.reorder_tab(&drag.tab, &target, cx);
                                    s.focus_active_tab(w, cx);
                                }
                            }))
                            .on_mouse_down(
                                MouseButton::Middle,
                                cx.listener(move |s, _, w, cx| {
                                    cx.stop_propagation();
                                    s.close_tab(middle.clone(), w, cx)
                                }),
                            )
                            .max_w(px(208.))
                            .h(px(28.))
                            .gap(px(2.))
                            .rounded(px(6.))
                            .flex_shrink_0()
                            .text_color(if active { p.ink } else { p.sub })
                            .when(active, |s| s.bg(p.sidebar))
                            .hover(move |s| s.bg(p.hover))
                            .on_mouse_down(
                                MouseButton::Right,
                                cx.listener(move |s, _, w, cx| s.tab_menu(context.clone(), w, cx)),
                            )
                            .child(
                                clickable(("tab", i), name.clone(), cx, move |s, w, cx| {
                                    s.open_tab(pick.clone(), w, cx)
                                })
                                .aria_selected(active)
                                .on_drag(drag, |drag, _, _, cx| {
                                    cx.stop_propagation();
                                    cx.new(|_| drag.clone())
                                })
                                .gap(px(6.))
                                .h_full()
                                .pl(px(8.))
                                .child(icon(symbol, 13.))
                                .child(
                                    line(name)
                                        .text_size(px(12.5))
                                        .when(active, |s| s.font_weight(FontWeight::MEDIUM)),
                                )
                                .when_some(agent.filter(|a| a.status() != "idle"), |s, a| {
                                    s.child(dot(p.state(a.status())))
                                })
                                .when(
                                    matches!(tab,Tab::Terminal(id) if self.retained.unread(id)),
                                    |s| s.child(dot(p.accent)),
                                )
                                .when(dirty, |s| s.child(dot(p.orange))),
                            )
                            .child(
                                tool(
                                    ("close-tab", i),
                                    "x",
                                    tr("Close tab"),
                                    cx,
                                    move |s, w, cx| s.close_tab(close.clone(), w, cx),
                                )
                                .size(px(21.))
                                .text_color(p.faint),
                            )
                    })),
            )
            .child(tool("add-tab", "plus", tr("New tab"), cx, Self::tab_picker))
            .child(
                tool(
                    "tab-list",
                    "chevron-down",
                    tr("Workspace tabs"),
                    cx,
                    Self::list_open_tabs,
                )
                .mr(px(6.)),
            )
    }
}
