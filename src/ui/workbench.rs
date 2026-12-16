use super::*;

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Side {
    Left,
    Right,
    Bottom,
    Between,
}

#[derive(Default)]
pub(super) struct WorkspaceView {
    pub tabs: Vec<Tab>,
    pub panel_state: Option<(Panel, bool)>,
    pub selection: Option<Selection>,
    pub draft_selections: BTreeMap<String, Selection>,
    pub awaiting_terminal: bool,
    pub tab_scroll: ScrollHandle,
    pub active: Tab,
    pub terminals: Vec<Terminal>,
    pub split_terminal: Option<String>,
    pub split_right: bool,
    pub editors: BTreeMap<Tab, Document>,
    pub source_location: Option<(Tab, SourceLocation)>,
    pub browsers: BTreeMap<String, browser::Browser>,
    pub loads: BTreeMap<Tab, uuid::Uuid>,
    pub file_errors: BTreeMap<Tab, String>,
    pub diff_options: DiffOptions,
    pub diff: Vec<Change>,
    pub diff_nav: BTreeMap<String, DiffNavigation>,
    pub reviews: Vec<ReviewComment>,
    pub unsaved_bot_memory: Option<String>,
    pub diff_loading: bool,
    pub diff_comparison: Value,
    pub git_busy: bool,
    pub diff_error: Option<String>,
    pub tree: FileTree,
    pub open_folders: BTreeSet<String>,
    pub scripts: Vec<Value>,
    pub runs: BTreeMap<String, Value>,
    pub setup: Value,
    pub hidden: BTreeSet<Tab>,
}

impl Desktop {
    pub(super) fn workspace(&self) -> Option<&Workspace> {
        self.dir.workspaces.rows.get(&self.workspace)
    }
    pub(super) fn cwd(&self) -> &str {
        self.workspace().map_or("", |w| &w.cwd)
    }
    pub(super) fn view(&self) -> Option<&WorkspaceView> {
        self.views.get(&self.workspace)
    }
    pub(super) fn view_mut(&mut self) -> &mut WorkspaceView {
        self.views.entry(self.workspace.clone()).or_default()
    }
    pub(super) fn tab(&self) -> &Tab {
        self.view().map_or(&Tab::New, |v| &v.active)
    }
    pub(super) fn agent_id(&self) -> Option<&str> {
        if let Tab::Agent(id) = self.tab() {
            Some(id)
        } else {
            None
        }
    }
    pub(super) fn agent(&self) -> Option<&Agent> {
        self.dir.agents.rows.get(self.agent_id()?)
    }
    pub(super) fn has_transient_drafts(&self) -> bool {
        self.views
            .values()
            .any(|view| !view.reviews.is_empty() || view.unsaved_bot_memory.is_some())
            || !self.launches.is_empty()
            || self.drafts.values().any(Draft::has_transient_work)
    }
    pub(super) fn unsaved(&self) -> bool {
        self.has_edits()
            || self.has_transient_drafts()
            || !self.modified_drafts.is_empty()
            || self.transfer.is_some()
    }
    /// Include inactive tabs from every window connected to this host. A
    /// mutation from one window must not strand another window's editor.
    pub(super) fn on_any_window(&self, cx: &Cx, test: impl Fn(&Self) -> bool) -> bool {
        test(self)
            || (!self.host_id().is_empty()
                && self
                    .services
                    .windows
                    .borrow()
                    .iter()
                    .filter_map(|weak| weak.upgrade())
                    .filter(|other| other.entity_id() != cx.entity_id())
                    .any(|other| {
                        let view = other.read(cx);
                        view.host_id() == self.host_id() && test(view)
                    }))
    }

    pub(super) fn checkout_available(&self, cx: &Cx) -> Result<(), String> {
        if self.on_any_window(cx, |s| {
            s.views.get(&self.workspace).is_some_and(|v| v.git_busy)
        }) {
            return Err("A Git action is already running in this workspace.".into());
        }
        if self.edited_files(cx, |_| true) {
            return Err("Save or close this workspace’s edited files in all windows first.".into());
        }
        Ok(())
    }

    pub(super) fn edited_files(&self, cx: &Cx, matches: impl Fn(&str) -> bool) -> bool {
        self.on_any_window(cx, |s| {
            s.views.get(&self.workspace).is_some_and(|v| {
                v.editors
                    .iter()
                    .any(|(tab, doc)| doc.dirty && matches!(tab, Tab::File(path) if matches(path)))
            })
        })
    }

    pub(super) fn has_edits(&self) -> bool {
        self.views
            .values()
            .any(|view| view.editors.values().any(|doc| doc.dirty))
    }
    /// Merge only the current workspace. A window that loses focus must
    /// never republish an older copy of every tab it has visited.
    pub(super) fn remember_workspace(&mut self, cx: &mut Cx) {
        if self.workspace().is_none() || self.host_id().is_empty() {
            return;
        }
        let panel = self.panel;
        let open = self.panel_open;
        let selection = self.selection.clone();
        let draft = self.tab().draft_key(&self.workspace);
        let view = self.view_mut();
        if let Some(key) = draft
            && !selection.provider.is_empty()
        {
            view.draft_selections.insert(key, selection.clone());
        }
        view.selection = Some(selection.clone());
        view.panel_state = Some((panel, open));
        let layout = WorkspaceLayout {
            tabs: view.tabs.clone(),
            split_terminal: view.split_terminal.clone(),
            split_right: view.split_right,
            active: view.active.clone(),
            hidden: view.hidden.clone(),
            folders: view.open_folders.clone(),
            panel,
            panel_open: open,
            selection: selection.clone(),
            draft_selections: view.draft_selections.clone(),
        }
        .validated();
        {
            let mut prefs = self.services.prefs.borrow_mut();
            let host = prefs
                .host_layouts
                .entry(self.host_id().to_owned())
                .or_default();
            host.workspaces.insert(self.workspace.clone(), layout);
            host.workspace.clone_from(&self.workspace);
            host.collapsed.clone_from(&self.collapsed);
            if !selection.provider.is_empty() {
                host.selection = selection;
                host.selection.clear_preset();
            }
        }
        self.persist(cx);
    }
    pub(super) fn select_workspace(&mut self, id: String, window: &mut Window, cx: &mut Cx) {
        self.select_workspace_tab(id, None, window, cx);
    }
    pub(super) fn select_workspace_tab(
        &mut self,
        id: String,
        requested: Option<Tab>,
        window: &mut Window,
        cx: &mut Cx,
    ) {
        self.page = Page::Workspace;
        self.modal = None;
        self.stop_speech();
        self.focus_mode = None;
        self.workspace = id.clone();
        self.forget_terminals();
        self.release(Stream::Terminals);
        self.detach_split();
        self.release(Stream::Timeline);
        self.release(Stream::Terminal);
        self.release(Stream::Checkout);
        self.release(Stream::Diff);
        self.release(Stream::Setup);
        self.release(Stream::File);
        self.terminal.reset();
        self.overview.loading = false;
        let Some(workspace) = self.workspace().cloned() else {
            self.activate_transcript(None);
            self.workspace.clear();
            self.use_draft(String::new(), window, cx);
            window.set_window_title("Ait");
            return;
        };
        self.reveal_sidebar_workspace(&workspace);
        window.set_window_title(&format!(
            "{} — {} — Ait",
            workspace.title(),
            workspace.project_display_name
        ));
        let first = !self.views.contains_key(&id);
        let saved = if first {
            self.services
                .prefs
                .borrow()
                .host_layouts
                .get(self.host_id())
                .and_then(|h| h.workspaces.get(&id))
                .cloned()
                .map(WorkspaceLayout::validated)
        } else {
            None
        };
        let agents = self.dir.for_workspace(&id);
        let tabs = agents
            .iter()
            .map(|agent| Tab::Agent(agent.id.clone()))
            .collect::<Vec<_>>();
        let view = self.views.entry(id.clone()).or_default();
        let fresh = first && saved.is_none();
        if let Some(layout) = saved {
            view.tabs = layout.tabs;
            view.split_terminal = layout.split_terminal;
            view.split_right = layout.split_right;
            view.active = layout.active;
            view.hidden = layout.hidden;
            view.open_folders = layout.folders;
            view.panel_state = Some((layout.panel, layout.panel_open));
            view.selection = Some(layout.selection);
            view.draft_selections = layout.draft_selections;
        }
        // An inactive window can have a different set of tabs. Restore saved
        // text even if that window wrote its layout most recently.
        if first
            && let Some(layout) = self
                .services
                .prefs
                .borrow()
                .host_layouts
                .get(&self.connection.host_id)
        {
            for tab in layout.drafts.keys().filter_map(|key| {
                if key == &format!("new:{id}") {
                    Some(Tab::New)
                } else {
                    Tab::saved_draft(key, &id)
                }
            }) {
                if !view.tabs.contains(&tab) {
                    view.tabs.push(tab);
                }
            }
        }
        if let Some((panel, open)) = view.panel_state {
            self.panel = panel;
            self.panel_open = open;
        } else if first {
            self.panel = if workspace.project_kind == "git" {
                Panel::Changes
            } else {
                Panel::Files
            };
        }
        if let Some(selection) = &view.selection
            && !selection.provider.is_empty()
        {
            self.selection = selection.clone();
        }
        if self
            .selection
            .preset
            .as_ref()
            .is_some_and(|preset| preset.cwd != workspace.cwd)
        {
            self.selection.clear_preset();
        }
        view.tabs
            .retain(|t| !matches!(t, Tab::Agent(_)) || tabs.contains(t));
        view.hidden
            .retain(|t| !matches!(t, Tab::Agent(_)) || tabs.contains(t));
        for tab in tabs {
            if !view.tabs.contains(&tab) && !view.hidden.contains(&tab) {
                view.tabs.push(tab);
            }
        }
        if let Some(tab) = requested {
            view.active = tab;
        } else if fresh || !view.tabs.contains(&view.active) {
            view.active = agents
                .iter()
                .filter(|a| !view.hidden.contains(&Tab::Agent(a.id.clone())))
                .max_by_key(|a| &a.updated_at)
                .map(|a| Tab::Agent(a.id.clone()))
                .or_else(|| view.tabs.first().cloned())
                .unwrap_or_default();
        }
        // Reconcile persisted terminal IDs with the host before subscribing.
        view.terminals.clear();
        let active = view.active.clone();
        let cwd = workspace.cwd;
        self.load_providers(false);
        self.subscribe(
            Stream::Terminals,
            "terminal.list.subscribe",
            json!({"cwd":cwd,"workspaceId":id}),
            |this, data, window, cx| this.terminal_list(&data, window, cx),
        );
        self.open_tab(active, window, cx);
        if self.panel_open {
            self.load_panel();
        }
    }

    pub(super) fn open_tab(&mut self, tab: Tab, window: &mut Window, cx: &mut Cx) {
        if self.workspace().is_none() {
            return;
        }
        self.focus_mode = self.focus_mode.map(|_| Pane::Main);
        self.stop_speech();
        self.retain_terminal(cx);
        self.release(Stream::Timeline);
        self.release(Stream::Terminal);
        self.release(Stream::File);
        self.page = Page::Workspace;
        self.modal = None;
        self.terminal.reset();
        if let Tab::Terminal(id) = &tab
            && self.split_id() == Some(id.as_str())
        {
            self.unpin_split();
        }
        self.activate_transcript(match &tab {
            Tab::Agent(id) => Some(id),
            _ => None,
        });
        let view = self.view_mut();
        view.source_location = None;
        view.hidden.remove(&tab);
        if !view.tabs.contains(&tab) {
            view.tabs.push(tab.clone());
        }
        view.active = tab.clone();
        view.awaiting_terminal = false;
        if let Some(ix) = view.tabs.iter().position(|t| t == &tab) {
            view.tab_scroll.scroll_to_item(ix);
        }
        match tab {
            Tab::Bot => self.open_bot(window, cx),
            Tab::WorkspaceSettings => self.open_workspace_settings(window, cx),
            Tab::New | Tab::Draft(_) => {
                let key = tab.draft_key(&self.workspace).unwrap();
                if let Some(config) = self.view().and_then(|v| v.draft_selections.get(&key)) {
                    self.selection = config.clone();
                    if self
                        .selection
                        .preset
                        .as_ref()
                        .is_some_and(|p| p.cwd != self.cwd())
                    {
                        self.selection.clear_preset();
                    }
                }
                self.use_draft(key, window, cx);
                self.focus_composer(window, cx);
            }
            Tab::Agent(id) => {
                self.use_draft(format!("agent:{id}"), window, cx);
                self.subscribe(
                    Stream::Timeline,
                    "agent.timeline.set_subscription",
                    json!({"agentIds":[id]}),
                    |this, _, _, _| this.load_timeline(false),
                );
                self.clear_attention(window);
                self.focus_composer(window, cx);
            }
            Tab::Terminal(id) => {
                if self
                    .view()
                    .is_some_and(|view| view.terminals.iter().any(|t| t.id == id))
                {
                    self.attach_terminal(Pane::Main, id, true, window, cx);
                } else {
                    self.view_mut().awaiting_terminal = true;
                }
            }
            Tab::File(_) | Tab::Note => {
                self.watch_file(&tab);
                if !self.view_mut().editors.contains_key(&tab)
                    || (tab == Tab::Note
                        && self
                            .view()
                            .and_then(|v| v.editors.get(&tab))
                            .is_some_and(|doc| !doc.dirty))
                {
                    self.fetch_document(tab);
                } else {
                    self.focus_document(window, cx);
                }
            }
            Tab::Changes(path) => {
                self.view_mut().diff_nav.entry(path).or_default();
                if self.view_mut().diff.is_empty() {
                    self.load_changes();
                }
                self.focus.focus(window, cx);
            }
            Tab::Browser(_) => self.focus_address(window, cx),
            Tab::Script(name) => {
                self.load_script_run(name);
                self.focus.focus(window, cx);
            }
        }
        self.restore_split(window, cx);
        self.connection.activity();
        self.presence(window);
        self.remember_workspace(cx);
        cx.notify();
    }

    pub(super) fn open_agent(&mut self, id: &str, window: &mut Window, cx: &mut Cx) {
        let Some(workspace) = self
            .dir
            .agents
            .rows
            .get(id)
            .and_then(|a| a.workspace_id.clone())
        else {
            self.fail("This agent has no active workspace.");
            return;
        };
        if !self.dir.workspaces.rows.contains_key(&workspace) {
            self.fail("This workspace is archived or unavailable.");
            return;
        }
        if self.workspace != workspace
            || !self
                .connection
                .subscriptions
                .contains_key(&Stream::Terminals)
        {
            self.select_workspace_tab(workspace, Some(Tab::Agent(id.to_string())), window, cx);
        } else {
            self.open_tab(Tab::Agent(id.to_string()), window, cx);
        }
    }

    pub(super) fn remove_agent(&mut self, id: &str, window: &mut Window, cx: &mut Cx) {
        let tab = Tab::Agent(id.into());
        let active = self.tab() == &tab;
        for view in self.views.values_mut() {
            view.tabs.retain(|t| t != &tab);
        }
        // The remove event and archive reply may arrive in either order. Only
        // the first may open a replacement, and only if this tab is still active.
        self.recent.forget(id);
        let next = self.clear_after_archive.remove(id);
        if active && self.page == Page::Workspace {
            if let Some(selection) = next {
                self.new_agent(window, cx);
                self.apply_config(selection, json!({}), cx);
            } else {
                self.open_tab(Tab::New, window, cx);
            }
        }
    }

    pub(super) fn close_tab(&mut self, tab: Tab, window: &mut Window, cx: &mut Cx) {
        if let Some(key) = tab.draft_key(&self.workspace)
            && self.draft_has_content(&key)
        {
            if self.drafts.get(&key).is_some_and(|draft| draft.sending) {
                self.fail("Wait for the pending message to finish sending.");
                return;
            }
            let workspace = self.workspace.clone();
            self.confirm("Discard draft?", "This removes the unsent message, attachments and any custom instructions for this draft.", tr("Discard"), window, cx, move |s, w, cx| {
                if s.workspace == workspace {
                    s.drafts.insert(key.clone(), Draft::default());
                    s.modified_drafts.insert(key.clone());
                    if s.draft_key == key {
                        s.composer.update(cx, |input, cx| input.set_value("", w, cx));
                    }
                    s.remove_tab(tab.clone(), w, cx);
                }
            });
            return;
        }
        if self
            .view()
            .and_then(|v| v.editors.get(&tab))
            .is_some_and(|doc| doc.dirty)
        {
            let wid = self.workspace.clone();
            self.confirm(
                tr("Discard changes?"),
                "Your edits have not been saved to the host.",
                tr("Discard"),
                window,
                cx,
                move |this, window, cx| {
                    if this.workspace == wid {
                        this.remove_tab(tab.clone(), window, cx)
                    }
                },
            );
        } else {
            self.remove_tab(tab, window, cx);
        }
    }

    fn remove_tab(&mut self, tab: Tab, window: &mut Window, cx: &mut Cx) {
        if let Tab::Terminal(id) = &tab {
            self.remove_retained(id);
        }
        let key = tab.draft_key(&self.workspace);
        let view = self.view_mut();
        if let Some(key) = key {
            view.draft_selections.remove(&key);
        }
        let index = view.tabs.iter().position(|t| *t == tab).unwrap_or_default();
        view.tabs.retain(|t| *t != tab);
        view.editors.remove(&tab);
        if let Tab::Changes(path) = &tab {
            view.diff_nav.remove(path);
        }
        if let Tab::Browser(id) = &tab {
            view.browsers.remove(id);
        }
        view.loads.remove(&tab);
        view.file_errors.remove(&tab);
        if matches!(tab, Tab::Agent(_) | Tab::Terminal(_)) {
            view.hidden.insert(tab.clone());
        }
        if view.active == tab {
            let tab = view
                .tabs
                .get(index)
                .or(view.tabs.last())
                .cloned()
                .unwrap_or_default();
            self.open_tab(tab, window, cx);
        } else {
            self.remember_workspace(cx);
        }
    }

    pub(super) fn show_page(&mut self, page: Page, window: &mut Window, cx: &mut Cx) {
        if !self.scope().page(page) {
            self.host_picker(window, cx);
            return;
        }
        if page == Page::Workspace {
            self.page = Page::Workspace;
            if self.workspace().is_some()
                && !self
                    .connection
                    .subscriptions
                    .contains_key(&Stream::Terminals)
            {
                self.select_workspace(self.workspace.clone(), window, cx);
            } else {
                self.open_tab(self.tab().clone(), window, cx);
            }
            return;
        }
        self.focus_mode = None;
        self.release(Stream::Timeline);
        self.release(Stream::Terminal);
        self.release(Stream::File);
        self.stop_speech();
        self.terminal.slot = None;
        self.forget_terminals();
        self.detach_split();
        self.activate_transcript(None);
        self.page = page;
        self.modal = None;
        self.overview.error = None;
        self.overview.loading = false;
        self.focus.focus(window, cx);
        match page {
            Page::History | Page::Search => {
                self.search.update(cx, |s, cx| {
                    s.set_value("", window, cx);
                    if page == Page::Search {
                        s.focus(window, cx);
                    }
                });
                self.load_history(false, window, cx);
            }
            Page::Settings => self.load_settings(),
            Page::Online => self.load_publication(),
            Page::Host => {
                self.sample_host();
                self.load_settings();
            }
            Page::Usage => self.load_usage(),
            Page::Schedules => self.load_schedules(),
            Page::Shares => self.load_shares(),
            _ => {}
        }
        self.presence(window);
        cx.notify();
    }

    pub(super) fn toggle_panel(&mut self, panel: Panel, window: &mut Window, cx: &mut Cx) {
        if self.workspace().is_none() {
            return;
        }
        if self.page != Page::Workspace {
            self.show_page(Page::Workspace, window, cx);
            self.panel_open = false;
        }
        self.panel_open = self.layout(window).right == 0. || self.panel != panel;
        self.focus_mode = None;
        self.compact_side = Side::Right;
        self.panel = panel;
        if self.panel_open {
            self.load_panel();
        }
        self.remember_workspace(cx);
    }

    pub(super) fn load_panel(&mut self) {
        if self.workspace().is_none() {
            return;
        }
        match self.panel {
            Panel::Changes => self.load_changes(),
            Panel::Files => self.refresh_files(),
            Panel::Scripts => self.load_scripts(),
        }
    }
}
