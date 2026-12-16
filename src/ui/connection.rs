use super::*;
mod scope;
pub(super) use scope::Scope;

pub(super) fn protected(target: &Target) -> bool {
    match target {
        Target::Direct(endpoint) => !endpoint.cleartext_remote(),
        Target::Local => true,
        Target::InvalidConfiguration(_) => false,
        Target::Online(remote) => remote.share().is_none(),
    }
}

#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub(super) enum Stream {
    Session,
    Workspaces,
    Labels,
    Agents,
    Timeline,
    Terminals,
    Terminal,
    LowerTerminal,
    Checkout,
    Diff,
    Setup,
    File,
}

pub(super) struct Connection {
    pub target: Target,
    pub host_id: String,
    pub server: Option<Server>,
    pub latency: Option<u128>,
    pub error: Option<String>,
    pub connecting: bool,
    pub ready: bool,
    pub client: Option<Client>,
    pub guest_terminals: BTreeSet<String>,
    pub subscriptions: HashMap<Stream, String>,
    pending: HashMap<u64, Callback>,
    revisions: HashMap<Stream, u64>,
    worker: Option<Task<()>>,
    retry: Instant,
    failures: u32,
    loaded: u8,
    loading_shared: bool,
    last_activity: String,
}

impl Connection {
    pub fn new(target: Target) -> Self {
        Self {
            target,
            host_id: String::new(),
            server: None,
            latency: None,
            error: None,
            connecting: false,
            ready: false,
            client: None,
            guest_terminals: BTreeSet::new(),
            subscriptions: HashMap::new(),
            pending: HashMap::new(),
            revisions: HashMap::new(),
            worker: None,
            retry: Instant::now(),
            failures: 0,
            loaded: 0,
            loading_shared: false,
            last_activity: chrono::Utc::now().to_rfc3339(),
        }
    }
    pub fn upload(&mut self, file: LocalFile, callback: Callback) -> anyhow::Result<()> {
        let client = self
            .client
            .as_mut()
            .ok_or_else(|| anyhow::anyhow!("Connect to Ait first."))?;
        let id = client.upload(file)?;
        self.pending.insert(id, callback);
        Ok(())
    }
    #[cfg(all(unix, feature = "ui-smoke"))]
    pub(super) fn drop_latest_reply(&mut self) {
        let id = *self.pending.keys().max().expect("request in flight");
        let callback = self.pending.remove(&id).unwrap();
        self.pending.insert(
            id,
            Box::new(move |s, reply, w, cx| {
                assert!(reply.is_ok(), "expected a successful response");
                callback(s, Err("Lost reply in UI test".into()), w, cx)
            }),
        );
    }
    pub fn activity(&mut self) {
        self.last_activity = chrono::Utc::now().to_rfc3339();
    }
    pub fn online(&self) -> bool {
        self.server.is_some()
    }
    pub fn matches(&self, stream: Stream, data: &Value) -> bool {
        let Some(id) = data["subscriptionId"].as_str() else {
            return true;
        };
        self.subscriptions.get(&stream).is_some_and(|v| v == id)
    }
    pub fn host(&self) -> String {
        match &self.target {
            Target::Direct(endpoint) => endpoint.address(),
            Target::Online(remote) => remote.name(),
            Target::InvalidConfiguration(_) => tr("Configured host").into(),
            Target::Local => tr("Local host").into(),
        }
    }
}

pub(super) fn checked(payload: Reply) -> Reply {
    let data = payload?;
    if let Some(error) = data["error"].as_str().filter(|s| !s.is_empty()) {
        return Err(error.to_owned());
    }
    if let Some(error) = data["error"]["message"].as_str() {
        return Err(error.to_owned());
    }
    if data["accepted"] == false || data["success"] == false || data["ok"] == false {
        return Err(data["message"]
            .as_str()
            .unwrap_or("The host declined this request.")
            .into());
    }
    Ok(data)
}

impl Desktop {
    pub(super) fn missing_local_host(&self) -> bool {
        self.local()
            && matches!(
                self.connection.error.as_deref(),
                Some(crate::host::NO_DAEMON | crate::host::NO_TOKEN)
            )
    }

    pub(super) fn connect(&mut self, window: &mut Window, cx: &mut Cx) {
        if self.connection.connecting {
            return;
        }
        self.disconnect("Reconnecting to Ait", window, cx);
        let state = &mut self.connection;
        state.connecting = true;
        let (client, events) = Client::start(
            &self.services.runtime,
            self.services.daemon.clone(),
            state.target.clone(),
        );
        state.client = Some(client);
        state.worker = Some(cx.spawn_in(window, async move |view, cx| {
            while let Ok(event) = events.recv().await {
                let mut batch = vec![event];
                while batch.len() < 64
                    && let Ok(next) = events.try_recv()
                {
                    batch.push(next);
                }
                if view
                    .update_in(cx, |this, window, cx| {
                        let mut repaint = false;
                        for event in batch {
                            if let Event::Terminal {
                                slot,
                                restore,
                                data,
                            } = &event
                                && let Some(changed) = this.retained.output(
                                    *slot,
                                    *restore,
                                    data,
                                    Palette::new(cx).dark,
                                )
                            {
                                repaint |= changed;
                            } else {
                                this.incoming(event, window, cx);
                                repaint = true;
                            }
                        }
                        if repaint {
                            cx.notify();
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
        }));
        cx.notify();
    }

    pub(super) fn change_host(&mut self, target: Target, window: &mut Window, cx: &mut Cx) {
        if self.has_edits() {
            self.fail("Save or close edited files before switching hosts.");
            return;
        }
        self.save_preferences();
        if !self.modified_drafts.is_empty() {
            self.fail("Could not save drafts. Check that the preferences folder is writable.");
            return;
        }
        if self.has_transient_drafts() || self.transfer.is_some() {
            self.confirm(
                "Switch hosts?",
                "Downloads will stop. Pending workspace requests, reviews, unsaved bot memory, attachments and instructions will be cleared from this window. Sent requests may still finish on the host.",
                tr("Switch host"),
                window,
                cx,
                move |s, w, cx| s.switch_host(target.clone(), w, cx),
            );
        } else {
            self.switch_host(target, window, cx);
        }
    }

    fn switch_host(&mut self, target: Target, window: &mut Window, cx: &mut Cx) {
        self.disconnect("Host changed", window, cx);
        self.connection = Connection::new(target);
        self.workspace.clear();
        self.clear_host(window, cx);
        self.connect(window, cx);
    }

    fn clear_host(&mut self, window: &mut Window, cx: &mut Cx) {
        self.focus_mode = None;
        self.pending_destination = None;
        self.launches.clear();
        self.transfer = None;
        self.dir = Directory::default();
        self.views.clear();
        self.catalog = Catalog::default();
        self.selection = Selection::default();
        self.page = Page::Workspace;
        self.overview = Overview::default();
        self.bot = Default::default();
        self.recent = Default::default();
        self.activate_transcript(None);
        self.drafts.clear();
        self.clear_after_archive.clear();
        self.modified_drafts.clear();
        self.layout_dirty = false;
        self.draft_key.clear();
        self.collapsed.clear();
        self.sidebar_state = Default::default();
        self.modal = None;
        self.terminal.reset();
        self.lower_terminal.reset();
        self.filter.update(cx, |s, cx| s.set_value("", window, cx));
        self.composer
            .update(cx, |s, cx| s.set_value("", window, cx));
    }

    fn disconnect(&mut self, reason: &str, window: &mut Window, cx: &mut Cx) {
        self.speech = None;
        self.connection.client = None;
        self.connection.server = None;
        if self.pairing().is_some() || self.webhook().is_some() {
            self.modal = None;
            self.fail("Connection interrupted. Check the bot channel list before trying again.");
        }
        self.project_icons = Default::default();
        self.connection.connecting = false;
        self.connection.latency = None;
        self.connection.subscriptions.clear();
        self.retained = Default::default();
        self.connection.guest_terminals.clear();
        self.connection.revisions.clear();
        self.connection.loaded = 0;
        self.connection.loading_shared = false;
        self.terminal.slot = None;
        self.lower_terminal.slot = None;
        let pending = std::mem::take(&mut self.connection.pending);
        for (_, callback) in pending {
            callback(self, Err(reason.to_owned()), window, cx);
        }
    }

    pub(super) fn supports(&self, method: &str) -> bool {
        self.scope().allows(method)
            && self
                .connection
                .server
                .as_ref()
                .is_some_and(|s| s.supports(method))
    }

    pub(super) fn feature(&self, feature: &str) -> bool {
        self.connection
            .server
            .as_ref()
            .is_some_and(|s| s.features.contains(feature))
    }

    /// Run a callback on the GPUI thread. A dropped connection also resolves
    /// outstanding callbacks so editors and drafts never stay locked.
    pub(super) fn request(
        &mut self,
        method: &'static str,
        params: Value,
        callback: impl FnOnce(&mut Self, Reply, &mut Window, &mut Cx) + 'static,
    ) -> bool {
        self.request_tracked(method, params, move |s, _, result, w, cx| {
            callback(s, result, w, cx);
        })
        .is_some()
    }

    /// Keep long-running work and its progress events tied to a single wire request.
    pub(super) fn request_tracked(
        &mut self,
        method: &'static str,
        params: Value,
        callback: impl FnOnce(&mut Self, u64, Reply, &mut Window, &mut Cx) + 'static,
    ) -> Option<u64> {
        if !self.scope().allows(method) {
            self.fail("This action is unavailable for this share.");
            return None;
        }
        let result = self
            .connection
            .client
            .as_mut()
            .filter(|_| self.connection.server.is_some())
            .ok_or_else(|| anyhow::anyhow!("Connect to Ait first."))
            .and_then(|c| c.request(method, params));
        match result {
            Ok(id) => {
                self.connection.pending.insert(
                    id,
                    Box::new(move |s, result, w, cx| callback(s, id, result, w, cx)),
                );
                Some(id)
            }
            Err(e) => {
                self.fail(e.to_string());
                None
            }
        }
    }

    pub(super) fn rpc(
        &mut self,
        method: &'static str,
        params: Value,
        callback: impl FnOnce(&mut Self, Value, &mut Window, &mut Cx) + 'static,
    ) {
        self.request(
            method,
            params,
            move |this, result, window, cx| match checked(result) {
                Ok(value) => callback(this, value, window, cx),
                Err(error) => this.fail(error),
            },
        );
    }

    pub(super) fn release(&mut self, stream: Stream) {
        *self.connection.revisions.entry(stream).or_default() += 1;
        if let Some(id) = self.connection.subscriptions.remove(&stream) {
            self.release_id(id);
        }
    }
    pub(super) fn release_id(&mut self, id: String) {
        if self.connection.online() {
            self.request(
                "subscription.release",
                json!({"subscriptionId":id}),
                |_, _, _, _| {},
            );
        }
    }
    pub(super) fn subscribe(
        &mut self,
        stream: Stream,
        method: &'static str,
        params: Value,
        callback: impl FnOnce(&mut Self, Value, &mut Window, &mut Cx) + 'static,
    ) {
        self.release(stream);
        let revision = self.connection.revisions[&stream];
        self.request(method, params, move |this, reply, window, cx| {
            let active = this.connection.revisions.get(&stream) == Some(&revision);
            match checked(reply) {
                Ok(data) => {
                    let id = text(&data, "subscriptionId");
                    if !active {
                        if !id.is_empty() {
                            this.release_id(id);
                        }
                        return;
                    }
                    if !id.is_empty() {
                        this.connection.subscriptions.insert(stream, id);
                    }
                    callback(this, data, window, cx);
                }
                Err(e) if active => {
                    if stream == Stream::Diff {
                        let view = this.view_mut();
                        view.diff_loading = false;
                        view.diff_error = Some(e.clone());
                    }
                    if matches!(stream, Stream::Workspaces | Stream::Agents) {
                        this.connection.error = Some(e.clone());
                    }
                    this.fail(e);
                }
                _ => {}
            }
        });
    }

    fn incoming(&mut self, event: Event, window: &mut Window, cx: &mut Cx) {
        match event {
            Event::Connected(server) => {
                let fresh = self.connection.host_id != server.id;
                if fresh && !self.connection.host_id.is_empty() {
                    self.save_preferences();
                    if self.unsaved() {
                        self.disconnect("Host identity changed", window, cx);
                        self.connection.error = Some(
                            "Host identity changed. Copy your unsaved edits before switching."
                                .into(),
                        );
                        self.connection.retry = Instant::now() + Duration::from_secs(300);
                        return;
                    }
                    self.workspace.clear();
                    self.clear_host(window, cx);
                }
                self.connection.host_id = server.id.clone();
                self.connection.server = Some(server);
                self.connection.failures = 0;
                self.connection.connecting = false;
                self.connection.error = None;
                if fresh {
                    let mut prefs = self.services.prefs.borrow_mut();
                    let layout = prefs
                        .host_layouts
                        .entry(self.host_id().to_owned())
                        .or_default();
                    if self.workspace.is_empty() && self.pending_destination.is_none() {
                        self.workspace.clone_from(&layout.workspace);
                    }
                    self.collapsed.clone_from(&layout.collapsed);
                    self.selection.clone_from(&layout.selection);
                }
                self.bootstrap(window);
            }
            Event::Disconnected(reason) => {
                self.disconnect(&reason, window, cx);
                self.connection.error = Some(reason);
                self.connection.failures += 1;
                self.connection.retry =
                    Instant::now() + Duration::from_secs(1u64 << self.connection.failures.min(5));
            }
            Event::Response(id, reply) => {
                if let Some(callback) = self.connection.pending.remove(&id) {
                    callback(self, reply, window, cx);
                }
            }
            Event::Push(method, params) => self.push(&method, params, window, cx),
            Event::Terminal {
                slot,
                restore,
                data,
            } => {
                self.terminal_frame(slot, restore, &data, window, cx);
            }
            Event::Resize { slot, rows, cols } => {
                if let Some(view) = self.pty_slot(slot) {
                    view.resize(rows, cols);
                    self.trim_terminals();
                }
            }
            Event::Latency(ms) => self.connection.latency = Some(ms),
        }
    }

    fn pty_slot(&mut self, slot: u8) -> Option<&mut TerminalView> {
        [&mut self.terminal, &mut self.lower_terminal]
            .into_iter()
            .find(|v| v.slot == Some(slot))
            .or_else(|| self.retained.by_slot(slot))
    }

    pub(super) fn subscribe_session(&mut self) {
        if self.connection.online() && self.scope().host_access() {
            let alerts =
                self.scope() == Scope::Owner && self.services.prefs.borrow().desktop_alerts;
            let events = [
                "project.update",
                "script_status_update",
                "workspace_setup_status",
                "providers_snapshot_update",
                "agent_attention_required",
                "agent_permission_request",
                "agent_permission_resolved",
                "terminal_attention_required",
                "checkout_status_update",
                "status.daemon_config_changed",
            ];
            self.subscribe(
                Stream::Session,
                "session.events.set_subscription",
                json!({"events":events,"notifications":alerts}),
                |_, _, _, _| {},
            );
        }
    }
    fn bootstrap(&mut self, window: &Window) {
        self.connection.ready = false;
        self.connection.loaded = 0;
        self.subscribe_session();
        let scope = self.scope();
        if scope.allows("project.list") {
            let params = if scope.host_access() {
                json!({"sync":self.dir.projects.cursor()})
            } else {
                json!({})
            };
            self.request(
                "project.list",
                params,
                |this, response, window, cx| match checked(response) {
                    Ok(data) => this.directory_loaded(1, &data, window, cx),
                    Err(e) => {
                        this.connection.error = Some(e.clone());
                        this.fail(e);
                    }
                },
            );
        }
        if scope.host_access() {
            self.subscribe(
                Stream::Workspaces,
                "workspace.list",
                json!({"sync":self.dir.workspaces.cursor(),"subscribe":{}}),
                |this, data, window, cx| this.directory_loaded(2, &data, window, cx),
            );
        } else {
            self.guest_workspaces(Vec::new(), None, true);
        }
        self.subscribe(Stream::Agents, "agent.list", json!({"scope":"active","sync":self.dir.agents.cursor(),"subscribe":{},"includeObserved":true}), |this, data, window, cx| this.directory_loaded(4, &data, window, cx));
        self.sync_host_settings();
        if self.supports("workspace.label.list") {
            self.subscribe(
                Stream::Labels,
                "workspace.label.list",
                json!({"subscribe":{}}),
                |s, data, _, _| {
                    s.dir.labels = array(&data, "labels")
                        .iter()
                        .map(|l| (text(l, "name"), text(l, "color")))
                        .collect();
                },
            );
        }
        self.presence(window);
    }

    fn directory_loaded(&mut self, flag: u8, data: &Value, window: &mut Window, cx: &mut Cx) {
        let result = match flag {
            1 => self.dir.projects.sync(data),
            2 => self.dir.workspaces.sync(data),
            _ => self.dir.agents.sync(data),
        };
        if let Err(e) = result {
            let message = format!("Cannot read Ait directory. {e}");
            self.connection.error = Some(message.clone());
            self.fail(message);
            return;
        }
        self.connection.loaded |= flag;
        if self.connection.loaded != 7 {
            return;
        }
        self.connection.ready = true;
        self.sync_project_icons();
        self.connection.error = None;
        match self.pending_destination.take() {
            Some(Destination::Usage) if self.scope().page(Page::Usage) => {
                self.show_page(Page::Usage, window, cx);
                return;
            }
            Some(Destination::Project(path)) if self.local() => {
                if let Some(workspace) = self.dir.workspaces.rows.values().find(|ws| ws.cwd == path)
                {
                    self.select_workspace(workspace.id.clone(), window, cx);
                } else {
                    self.open_project(path);
                }
                return;
            }
            Some(Destination::Agent(link)) => {
                self.follow_link(&link, window, cx);
                return;
            }
            _ => {}
        }
        let id = if self.dir.workspaces.rows.contains_key(&self.workspace) {
            self.workspace.clone()
        } else {
            self.dir
                .sorted()
                .first()
                .map(|w| w.id.clone())
                .unwrap_or_default()
        };
        if self.page != Page::Workspace {
            if !self.workspace.is_empty() {
                self.workspace = id;
            }
            // A reconnect must not focus (or mark as read) a session behind an overview.
            match self.page {
                Page::History | Page::Search => self.load_history(false, window, cx),
                Page::Host | Page::Settings => self.load_settings(),
                Page::Online => self.load_publication(),
                Page::Usage => self.load_usage(),
                Page::Shares => self.load_shares(),
                Page::Schedules => self.load_schedules(),
                _ => {}
            }
            cx.notify();
            return;
        }
        if self.workspace.is_empty() && !id.is_empty() {
            self.show_page(Page::Board, window, cx);
            return;
        }
        self.select_workspace(id, window, cx);
    }

    fn push(&mut self, method: &str, data: Value, window: &mut Window, cx: &mut Cx) {
        let matches = |s| self.connection.matches(s, &data);
        match method {
            name if name.starts_with("dictation.stream.") || name.starts_with("voice.") => {
                self.speech_event(name, &data, window, cx)
            }
            "project.github.clone.progress" => self.clone_progress(&data),
            "project.update" if matches(Stream::Session) => {
                self.dir.projects.apply(&data);
                self.sync_project_icons();
            }
            "workspace.label.update" if matches(Stream::Labels) => match data["kind"].as_str() {
                Some("upsert") => {
                    if let Some(old) = data["previousName"].as_str() {
                        self.dir.labels.remove(old);
                    }
                    let label = &data["label"];
                    self.dir
                        .labels
                        .insert(text(label, "name"), text(label, "color"));
                }
                Some("remove") => {
                    self.dir.labels.remove(&text(&data, "name"));
                }
                _ => {}
            },
            "workspace.update" if matches(Stream::Workspaces) => {
                self.dir.workspaces.apply(&data);
                if let Some(id) = data["removedProjectId"].as_str() {
                    self.dir.projects.rows.remove(id);
                    self.sync_project_icons();
                }
                if data["emptyProject"].is_object() {
                    self.dir.projects.put(&data["emptyProject"]);
                    self.sync_project_icons();
                }
                if self.connection.ready
                    && !self.workspace.is_empty()
                    && !self.dir.workspaces.rows.contains_key(&self.workspace)
                {
                    let id = self
                        .dir
                        .sorted()
                        .first()
                        .map(|w| w.id.clone())
                        .unwrap_or_default();
                    if self.page == Page::Workspace {
                        self.select_workspace(id, window, cx);
                    } else {
                        self.workspace = id;
                    }
                }
            }
            "agent.update" if matches(Stream::Agents) => {
                self.dir.agents.apply(&data);
                if data["kind"] == "remove" {
                    let id = data["agentId"]
                        .as_str()
                        .or(data["id"].as_str())
                        .unwrap_or_default();
                    if !self.dir.agents.rows.contains_key(id) {
                        self.remove_agent(id, window, cx);
                    }
                } else if let Some(aid) = data["agent"]["id"].as_str() {
                    if let Some(a) = self.dir.agents.rows.get(aid)
                        && a.archived_at.is_none()
                        && let Some(wid) = a.workspace_id.as_ref()
                        && let Some(view) = self.views.get_mut(wid)
                    {
                        let tab = Tab::Agent(a.id.clone());
                        if !view.hidden.contains(&tab) && !view.tabs.contains(&tab) {
                            view.tabs.push(tab);
                        }
                    }
                    if self.agent_id() == Some(aid) && self.page == Page::Workspace {
                        self.clear_attention(window);
                    }
                }
            }
            "agent.timeline.replacement" if matches(Stream::Timeline) => {
                if data["agentId"].as_str() == self.agent_id()
                    && data["epoch"] != self.timeline.epoch
                {
                    self.expanded.clear();
                    self.timeline.highlighted = None;
                    self.load_timeline(false);
                }
            }
            "agent_stream" | "agent.stream" if matches(Stream::Timeline) => {
                if data["agentId"].as_str() != self.agent_id() {
                    return;
                }
                let event = &data["event"];
                match event["type"].as_str() {
                    Some("timeline") => {
                        if self.timeline.receive(data) {
                            self.load_timeline(false);
                        }
                    }
                    Some(
                        "turn_completed" | "turn_failed" | "turn_canceled" | "history_replaced",
                    ) => {
                        self.load_timeline(false);
                        if self.panel == Panel::Changes {
                            self.load_changes();
                        }
                    }
                    Some("permission_requested" | "permission_resolved") => {
                        self.reload_agent();
                    }
                    _ => {}
                }
            }
            "agent_attention_required" | "agent.attention.required" if matches(Stream::Session) => {
                self.alert(false, &data, window, cx)
            }
            "terminal_attention_required" | "terminal.attention.required"
                if matches(Stream::Session) =>
            {
                self.alert(true, &data, window, cx)
            }
            "agent_permission_request"
            | "agent.permission.request"
            | "agent_permission_resolved"
            | "agent.permission.resolved" => {
                let id = text(&data, "agentId");
                if let Some(agent) = self.dir.agents.rows.get_mut(&id) {
                    if data["request"].is_object() {
                        agent
                            .pending_permissions
                            .retain(|p| p["id"] != data["request"]["id"]);
                        agent.pending_permissions.push(data["request"].clone());
                    } else {
                        agent
                            .pending_permissions
                            .retain(|p| p["id"] != data["requestId"]);
                    }
                }
            }
            "providers_snapshot_update" | "provider.snapshot.update" => {
                if data["cwd"].is_null() || data["cwd"] == self.cwd() {
                    if data["entries"].is_array() {
                        self.install_catalog(&data);
                    } else {
                        self.load_providers(false);
                    }
                }
            }
            "terminal.list.changed" if matches(Stream::Terminals) => {
                self.terminal_list(&data, window, cx)
            }
            "terminal.stream.exit" => {
                let pane = Pane::BOTH.into_iter().find(|&p| {
                    matches(p.stream())
                        && data["terminalId"]
                            .as_str()
                            .is_none_or(|id| self.terminal_id(p) == Some(id))
                        && data["slot"]
                            .as_u64()
                            .is_none_or(|slot| self.pty(p).slot.map(u64::from) == Some(slot))
                });
                self.retained_exit(&data);
                if let Some(pane) = pane {
                    self.pty_mut(pane).slot = None;
                    self.pty_mut(pane).exited = true;
                }
            }
            "fs.file.update" if matches(Stream::File) => self.file_changed(&data["version"]),
            "checkout.diff.update" if matches(Stream::Diff) => self.install_diff(&data),
            "checkout.status.update" if data["cwd"] == self.cwd() => {
                self.release(Stream::Checkout);
                self.install_checkout(&data);
            }
            "workspace.setup.progress"
                if matches(Stream::Setup) && data["workspaceId"] == self.workspace =>
            {
                self.view_mut().setup = data;
            }
            "script_status_update" | "workspace_setup_status"
                if data["workspaceId"] == self.workspace =>
            {
                self.load_scripts()
            }
            "status.daemon_config_changed" => {
                if data["config"].is_object() {
                    self.overview.config = data["config"].clone();
                } else {
                    self.sync_host_settings();
                }
                if self.page == Page::Settings {
                    self.load_providers(false);
                }
            }
            _ => {}
        }
    }

    fn sync_host_settings(&mut self) {
        if self.supports("daemon.config.get") {
            self.request("daemon.config.get", json!({}), |s, reply, _, _| {
                if let Ok(data) = checked(reply) {
                    s.overview.config = data["config"].clone();
                }
            });
        }
    }

    pub(super) fn presence(&self, window: &Window) {
        if self.scope() != Scope::Owner {
            return;
        }
        let Some(client) = &self.connection.client else {
            return;
        };
        let visible = window.is_window_active();
        let focused = visible && self.page == Page::Workspace && self.modal.is_none();
        let terminal = if focused && self.lower_terminal.focus.is_focused(window) {
            self.split_id()
        } else if focused {
            self.terminal_id(Pane::Main)
        } else {
            None
        };
        client.heartbeat(json!({"deviceType":"web","appVisible":visible,"lastActivityAt":self.connection.last_activity,
            "focusedAgentId":if focused && terminal.is_none(){self.agent_id()}else{None},"focusedTerminalId":terminal}));
    }

    pub(super) fn clear_attention(&mut self, window: &Window) {
        if window.is_window_active()
            && self.page == Page::Workspace
            && self.modal.is_none()
            && let Some(agent) = self.agent()
            && agent.requires_attention
            && agent.pending_permissions.is_empty()
        {
            self.rpc(
                "agent.attention.clear",
                json!({"agentId":agent.id}),
                |_, _, _, _| {},
            );
        }
    }

    pub(super) fn on_active(&mut self, window: &mut Window, cx: &mut Cx) {
        self.update_document_options(window, cx);
        if self.page == Page::Workspace
            && matches!(
                self.tab(),
                Tab::New | Tab::Draft(_) | Tab::Agent(_) | Tab::Bot
            )
            && !self.draft_key.is_empty()
        {
            self.use_draft(self.draft_key.clone(), window, cx);
        }
        if self.connection.online() && self.connection.ready {
            self.clear_attention(window);
            for pane in Pane::BOTH {
                if self.page == Page::Workspace && self.pty(pane).focus.is_focused(window) {
                    self.fit_terminal(pane, true);
                }
            }
            if self.page == Page::Workspace && self.panel_open {
                match self.panel {
                    Panel::Changes => self.load_changes(),
                    Panel::Files => self.refresh_files(),
                    Panel::Scripts => self.load_scripts(),
                }
            }
        }
    }

    pub(super) fn tick(&mut self, tick: u64, window: &mut Window, cx: &mut Cx) {
        self.speech_tick(window, cx);
        self.bot_tick(tick, window);
        self.pairing_tick(window, cx);
        if self.page == Page::Online {
            if tick.is_multiple_of(5) {
                self.load_publication();
            }
            cx.notify();
        }
        if self.transfer.is_some()
            || self
                .drafts
                .get(&self.draft_key)
                .is_some_and(|draft| draft.sending)
        {
            cx.notify();
        }
        if self
            .timeline
            .highlighted
            .is_some_and(|(_, until)| until <= Instant::now())
        {
            self.timeline.highlighted = None;
            cx.notify();
        }
        if self.notice.as_ref().is_some_and(|n| n.2 <= Instant::now()) {
            self.notice = None;
            cx.notify();
        }
        if !self.connection.online() {
            // Leave the connection form and its focus alone while the user
            // enters another host. Discovery resumes when the dialog closes.
            if (self.connection.host_id.is_empty() && self.modal.is_some())
                || matches!(self.connection.target, Target::InvalidConfiguration(_))
            {
                return;
            }
            if !self.connection.connecting && self.connection.retry <= Instant::now() {
                self.connect(window, cx);
            }
            return;
        }
        if tick.is_multiple_of(15)
            && !self.scope().host_access()
            && window.is_window_active()
            && self.connection.ready
            && !self.connection.loading_shared
        {
            self.guest_workspaces(vec![], None, false);
        }
        if tick.is_multiple_of(30) {
            self.presence(window);
            cx.notify();
        }
        if self.page == Page::Host
            && (window.is_window_active()
                || (self.overview.stats.is_null()
                    && self.overview.warming_samples < 3
                    && self.overview.error.is_none()))
        {
            self.sample_host();
        }
        if tick.is_multiple_of(2)
            && self.page == Page::Workspace
            && let Tab::Script(name) = self.tab()
            && self.view().is_some_and(|v| {
                v.scripts
                    .iter()
                    .any(|r| r["scriptName"] == *name && r["lifecycle"] == "running")
            })
        {
            self.load_script_run(name.clone());
        }
        if tick.is_multiple_of(30) && self.page == Page::Usage {
            self.load_usage();
        }
        if tick.is_multiple_of(15) && self.page == Page::Schedules {
            self.load_schedules();
        }
    }
}
