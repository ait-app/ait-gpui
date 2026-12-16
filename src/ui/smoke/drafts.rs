use super::*;

impl Harness {
    pub(super) fn verify_drafts(&mut self) -> Result<()> {
        let primary = self.update(|s, _, cx| {
            s.remember_workspace(cx);
            s.selection.clone()
        })?;
        self.press(if cfg!(target_os = "macos") {
            "cmd-shift-a"
        } else {
            "ctrl-shift-a"
        })?;
        self.until("new draft leaves the pending prompt alone", |s| {
            matches!(s.tab(), Tab::Draft(_)) && s.drafts[&s.draft_key].text.is_empty()
        })?;
        self.input("Second task")?;
        let (extra, key) = self.update(|s, _, cx| {
            s.selection.thinking = "low".into();
            s.remember_workspace(cx);
            (s.tab().clone(), s.draft_key.clone())
        })?;
        self.snapshot("drafts")?;
        self.update(|s, w, cx| s.open_tab(Tab::New, w, cx))?;
        self.until("restored primary draft and provider", |s| {
            s.drafts[&s.draft_key].text == "Review \"docs/shortcuts.md\"" && s.selection == primary
        })?;
        self.update(|s, w, cx| {
            s.save_preferences();
            let id = s.workspace.clone();
            s.views.remove(&id);
            s.drafts.remove(&key);
            s.select_workspace_tab(id, Some(extra.clone()), w, cx);
        })?;
        self.until("loaded extra draft from saved workspace layout", |s| {
            s.tab() == &extra
                && s.drafts
                    .get(&s.draft_key)
                    .is_some_and(|d| d.text == "Second task")
                && s.selection.thinking == "low"
        })?;
        let close = if cfg!(target_os = "macos") {
            "cmd-w"
        } else {
            "ctrl-w"
        };
        self.press(close)?;
        self.click("cancel-dialog")?;
        ensure!(
            self.update(
                |s, _, _| s.tab() == &extra && s.drafts[&s.draft_key].text == "Second task"
            )?
        );
        self.press(close)?;
        self.click("submit-dialog")?;
        self.until("discarded only the extra draft", |s| {
            s.tab() == &Tab::New
                && s.selection == primary
                && s.drafts[&s.draft_key].text == "Review \"docs/shortcuts.md\""
        })?;
        self.update(|s, _, _| s.save_preferences())?;
        ensure!(self.update(|s, _, _| {
            !s.services.prefs.borrow().host_layouts[s.host_id()]
                .drafts
                .contains_key(&key)
        })?);
        Ok(())
    }
}

impl Harness {
    pub(super) fn verify_shortcuts(&mut self) -> Result<()> {
        self.until("commands provider", |s| {
            s.catalog
                .get("codex")
                .is_some_and(|p| p["status"] == "ready")
        })?;
        self.update(|s, w, cx| {
            s.new_agent(w, cx);
            s.selection = Selection::for_provider(s.catalog.get("codex").unwrap());
            s.remember_workspace(cx);
        })?;
        self.input("Check the new checkout")?;
        self.press("enter")?;
        self.until("shortcut test conversation", |s| {
            s.agent().is_some_and(|a| !a.running())
                && s.timeline
                    .entries
                    .iter()
                    .any(|e| e.body() == "Echo: Check the new checkout")
        })?;
        let (agent, selection) = self.update(|s, _, _| {
            (
                s.agent_id().unwrap().to_owned(),
                Selection::from_agent(s.agent().unwrap()),
            )
        })?;
        self.input("/q")?;
        self.until("archive alias available", Desktop::has_candidates)?;
        self.snapshot("commands")?;
        self.press("enter")?;
        self.until("client command waits for archive confirmation", |s| {
            s.modal.is_some() && s.agent_id() == Some(&agent)
        })?;
        self.click("cancel-dialog")?;
        self.press(if cfg!(target_os = "macos") {
            "cmd-a"
        } else {
            "ctrl-a"
        })?;
        self.input("/clear")?;
        self.press(if cfg!(target_os = "macos") {
            "cmd-enter"
        } else {
            "ctrl-enter"
        })?;
        self.until("clear uses a fresh command catalog", |s| {
            s.modal.is_some() && s.agent_id() == Some(&agent)
        })?;
        self.click("submit-dialog")?;
        self.until(
            "cleared draft retains the archived agent’s configuration",
            |s| {
                s.tab().is_draft()
                    && s.selection == selection
                    && s.drafts[&s.draft_key].text.is_empty()
                    && !s.dir.agents.rows.contains_key(&agent)
                    && s.notice.as_ref().is_some_and(|n| n.0 == "Agent archived")
            },
        )?;
        Ok(())
    }
}
