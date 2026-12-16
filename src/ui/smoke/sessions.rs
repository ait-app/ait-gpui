use super::*;

impl Harness {
    pub(super) fn verify_session_browser(&mut self, fixture: &Fixture) -> Result<()> {
        let handle = fixture.seed_session();
        let workspace = self.update(|s, w, cx| {
            let workspace = s
                .dir
                .workspaces
                .rows
                .values()
                .find(|ws| std::path::Path::new(&ws.cwd) == fixture.cwd)
                .unwrap()
                .id
                .clone();
            s.select_workspace(workspace.clone(), w, cx);
            s.notice = None;
            workspace
        })?;
        self.until("back to the original project for native import", |s| {
            s.workspace == workspace
                && s.catalog.entries.iter().any(|entry| {
                    entry["provider"] == "codex" && entry["supportsSessionImport"] == true
                })
        })?;
        self.update(|s, w, cx| s.tab_picker(w, cx))?;
        self.choose("Import a session")?;
        self.choose("Codex")?;
        self.until("provider sessions for this project", |s| {
            s.modal.as_ref().is_some_and(|m| {
                m.picker_has("Review the onboarding guide") && m.picker_has("Enter session ID")
            })
        })?;
        self.choose("Search native sessions")?;
        self.input("onboarding")?;
        self.click("submit-dialog")?;
        self.until("provider searched the selected folder", |s| {
            s.modal
                .as_ref()
                .is_some_and(|m| m.picker_has("Review the onboarding guide"))
        })?;
        self.snapshot("native-search")?;
        self.choose("Review the onboarding guide")?;
        self.until("prompt preview without opening a writer", |s| {
            s.modal
                .as_ref()
                .is_some_and(|m| m.reader_has("Are the steps complete?"))
        })?;
        self.snapshot("native-preview")?;
        self.click(("reader-option", 0usize))?;
        self.until(
            "native transcript imported into the selected workspace",
            |s| {
                s.workspace == workspace
                    && s.agent_id().is_some()
                    && s.timeline
                        .entries
                        .iter()
                        .any(|e| e.body() == "Add a section on verifying the installation.")
            },
        )?;
        let agent = self.update(|s, _, _| s.agent_id().unwrap().to_owned())?;
        self.click("agent-menu")?;
        self.choose("Archive agent")?;
        self.click("submit-dialog")?;
        self.until("archived the imported conversation", |s| {
            !s.dir.agents.rows.contains_key(&agent) && s.modal.is_none()
        })?;
        self.update(|s, w, cx| {
            s.notice = None;
            s.show_page(Page::History, w, cx);
        })?;
        self.click(("history-source", 1usize))?;
        self.until("archived session is available in provider history", |s| {
            s.overview
                .sessions
                .iter()
                .any(|entry| entry["providerHandleId"] == handle)
        })?;
        let index = self.update(|s, _, _| {
            s.overview
                .sessions
                .iter()
                .position(|entry| entry["providerHandleId"] == handle)
                .unwrap()
        })?;
        self.click(("history-entry", index))?;
        self.until(
            "history offers import even without full preview support",
            |s| {
                s.modal
                    .as_ref()
                    .is_some_and(|m| m.reader_has("Are the steps complete?"))
            },
        )?;
        self.click(("reader-option", 0usize))?;
        self.until("session restore kept one Ait identity", |s| {
            s.agent_id() == Some(&agent)
                && s.workspace == workspace
                && s.page == Page::Workspace
                && s.timeline
                    .entries
                    .iter()
                    .any(|e| e.body() == "Add a section on verifying the installation.")
        })
    }
}
