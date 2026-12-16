use super::*;

impl Harness {
    fn launch_sheet(&mut self, title: &str) -> Result<()> {
        self.update(|s, w, cx| {
            let pid = s.workspace().unwrap().project_id.clone();
            s.workspace_options(&pid, w, cx);
        })?;
        self.choose("Local directory")?;
        self.input(title)?;
        self.click("submit-dialog")?;
        Ok(())
    }
    pub(super) fn verify_launch(&mut self) -> Result<()> {
        self.update(|s, _, _| s.notice = None)?;
        self.launch_sheet("First turn")?;
        self.snapshot("launch")?;
        self.choose("Start an agent")?;
        self.choose("Codex")?;
        self.snapshot("launch-options")?;
        self.choose("Write first message")?;
        self.input("Inspect the workspace")?;
        self.click("submit-dialog")?;
        self.until("first prompt delivered to the new workspace", |s| {
            s.launches.is_empty()
                && s.workspace().is_some_and(|ws| ws.title() == "First turn")
                && s.timeline
                    .entries
                    .iter()
                    .any(|e| e.body() == "Echo: Inspect the workspace")
        })?;

        let (original, count) =
            self.update(|s, _, _| (s.workspace.clone(), s.dir.workspaces.rows.len()))?;
        self.launch_sheet("Recover a launch")?;
        self.choose("Start an agent")?;
        self.choose("Codex")?;
        self.choose("Write first message")?;
        self.input("One prompt only")?;
        self.update(|s, w, cx| {
            s.accept_modal(w, cx);
            s.connection.drop_latest_reply();
            s.dismiss(w, cx);
        })?;
        self.until("lost reply leaves a recoverable request", |s| {
            s.modal.is_none()
                && s.launches.len() == 1
                && s.has_transient_drafts()
                && s.workspace == original
                && s.notice
                    .as_ref()
                    .is_some_and(|n| n.0.contains("Lost reply"))
        })?;
        self.update(|s, w, cx| s.connect(w, cx))?;
        self.until("reconnected after the workspace was created", |s| {
            s.connection.online()
                && s.connection.subscriptions.contains_key(&Stream::Terminals)
                && s.workspace == original
                && s.dir.workspaces.rows.len() == count + 1
        })?;
        self.update(|s, w, cx| s.new_workspace(w, cx))?;
        self.choose("Workspace request")?;
        self.choose("Check status")?;
        self.until("receipt opens the completed agent without replay", |s| {
            s.launches.is_empty()
                && s.workspace != original
                && s.dir.workspaces.rows.len() == count + 1
                && s.timeline
                    .entries
                    .iter()
                    .filter(|e| e.body() == "Echo: One prompt only")
                    .count()
                    == 1
        })?;
        let link = self.update(|s, _, _| AgentLink {
            server: s.host_id().to_string(),
            agent: s.agent_id().unwrap().to_owned(),
        })?;
        self.launch_sheet("Start a shell")?;
        self.choose("Start a terminal")?;
        self.until("new terminal belongs to the created workspace", |s| {
            s.terminal.slot.is_some()
                && s.workspace()
                    .is_some_and(|ws| ws.title() == "Start a shell")
                && s.launches.is_empty()
        })?;
        self.input("printf 'launch-%s\\n' shell")?;
        self.press("enter")?;
        self.until("the new workspace has a live PTY", |s| {
            s.terminal.contents().contains("launch-shell")
        })?;
        let wrong = AgentLink {
            server: "other-host".into(),
            agent: link.agent.clone(),
        };
        let services = self.update(|s, _, _| s.services.clone())?;
        self.app
            .update(|cx| services.open_destination(Destination::Agent(wrong), cx));
        self.until("foreign host link leaves this shell active", |s| {
            s.terminal.slot.is_some()
                && s.notice
                    .as_ref()
                    .is_some_and(|n| n.0.contains("different host"))
        })?;
        self.update(|s, w, cx| s.command_palette(w, cx))?;
        self.choose("Open agent link")?;
        self.input(&link.url().replacen("ait-gpui:", "ait:", 1))?;
        self.click("submit-dialog")?;
        self.until("original agent URL opens the correct conversation", |s| {
            s.agent_id() == Some(link.agent.as_str())
        })?;
        self.update(|s, w, cx| s.show_page(Page::Board, w, cx))?;
        self.app.update(|cx| {
            services.open_destination(Destination::from_url(&link.url(), false).unwrap(), cx)
        });
        self.until("app URL routes to the authenticated window", |s| {
            s.page == Page::Workspace && s.agent_id() == Some(link.agent.as_str())
        })?;
        let active = self.update(|s, _, _| s.workspace.clone())?;
        self.app.update(|cx| {
            services.open_destination(
                Destination::from_url("ait-gpui://usage", false).unwrap(),
                cx,
            )
        });
        self.until("usage link kept the active host", |s| {
            s.page == Page::Usage && s.workspace == active
        })?;
        self.app
            .update(|cx| services.open_destination(Destination::Agent(link.clone()), cx));
        self.until("agent link restored the workspace", |s| {
            s.page == Page::Workspace && s.agent_id() == Some(link.agent.as_str())
        })?;
        self.until("only an idle provider session can be reloaded", |s| {
            s.can_reload_provider() && !s.timeline.loading
        })?;
        self.click("agent-menu")?;
        self.choose("Reload agent")?;
        self.click("submit-dialog")?;
        self.until("restored transcript from the saved provider session", |s| {
            s.modal.is_none()
                && !s.timeline.loading
                && s.notice.as_ref().is_some_and(|n| n.0 == "Reloaded agent")
                && !s.timeline.entries.is_empty()
        })?;
        self.update(|s, _, _| s.notice = None)?;
        self.press("cmd-shift-p")?;
        self.until("workspace pin uses the host’s saved state", |s| {
            s.workspace().is_some_and(|w| w.pinned_at.is_some())
        })?;
        self.press("cmd-shift-backspace")?;
        self.until("archive shortcut always asks first", |s| {
            s.workspace == active && s.modal.is_some()
        })?;
        self.press("escape")?;
        self.press("cmd-]")?;
        self.until("keyboard moves to the next workspace", |s| {
            s.workspace != active
        })?;
        self.press("cmd-1")?;
        self.until("numbered workspace jump uses pinned order", |s| {
            s.workspace == active
        })?;
        self.click("workspace-display")?;
        self.choose("Group by status")?;
        self.choose("Last activity")?;
        self.choose("Show title and branch")?;
        self.press("escape")?;
        self.until("sidebar display choices are shared preferences", |s| {
            let options = s.services.prefs.borrow().workspace_list;
            options.by_status && options.activity && options.branch
        })?;
        self.snapshot("workspace-status")?;
        let visible = self.update(|s, _, cx| s.visible_workspaces(cx).len())?;
        self.click("project-group:pinned")?;
        ensure!(
            self.update(|s, _, cx| {
                let rows = s.visible_workspaces(cx);
                rows.len() + 1 == visible && rows.iter().all(|w| w.id != active)
            })?,
            "A collapsed pin should be absent from keyboard navigation"
        );
        self.click("project-group:pinned")?;
        self.click("workspace-display")?;
        self.choose("Filter by project")?;
        self.click(("choice", 1usize))?;
        self.frame()?;
        ensure!(
            self.update(|s, _, cx| {
                let rows = s.visible_workspaces(cx);
                !rows.is_empty() && rows.iter().all(|r| r.project_id == rows[0].project_id)
            })?,
            "Project filter did not limit visible shortcuts"
        );
        self.click("clear-filter")?;
        ensure!(self.update(|s, _, cx| s.visible_workspaces(cx).len() == visible)?);
        self.click("workspace-display")?;
        self.choose("Restore defaults")?;
        self.until(
            "cleared sidebar filters and restored project grouping",
            |s| s.services.prefs.borrow().workspace_list == WorkspaceList::default(),
        )?;
        self.press("cmd-shift-e")?;
        self.until("files shortcut reveals the correct panel", |s| {
            s.panel_open && s.panel == Panel::Files
        })?;
        self.press("cmd-shift-g")?;
        self.until("changes shortcut reveals the correct panel", |s| {
            s.panel_open && s.panel == Panel::Changes
        })?;
        self.press("cmd-.")?;
        self.until("hide both sidebars", |s| !s.sidebar_open && !s.panel_open)?;
        self.press("cmd-.")?;
        self.until("restore both sidebars", |s| s.sidebar_open && s.panel_open)?;
        self.update(|s, w, cx| s.open_tab(Tab::Note, w, cx))?;
        self.press(if cfg!(target_os = "macos") {
            "cmd-alt-1"
        } else {
            "alt-1"
        })?;
        self.until("tab index jump", |s| {
            s.view()
                .is_some_and(|v| v.tabs.first() == Some(s.tab()) && s.tab() != &Tab::Note)
        })?;
        self.update(|s, w, cx| s.open_tab(Tab::Note, w, cx))?;
        self.press("cmd-l")?;
        self.input("Keyboard draft")?;
        self.until("composer shortcut starts a separate draft", |s| {
            s.tab().is_draft() && s.drafts[&s.draft_key].text == "Keyboard draft"
        })?;
        let appearance = self.update(|s, _, _| s.services.prefs.borrow().appearance)?;
        self.press("cmd-alt-t")?;
        self.until("theme cycling from a focused composer", |s| {
            s.services.prefs.borrow().appearance != appearance
        })?;
        Ok(())
    }
}
