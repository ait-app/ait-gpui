use super::*;

impl Desktop {
    pub(super) fn reference_choice(&self, path: &str) -> Choice {
        let file = path.to_string();
        let detail = if self
            .view()
            .and_then(|v| v.editors.get(&Tab::File(file.clone())))
            .is_some_and(|e| e.dirty)
        {
            "Reference the saved file · excludes unsaved edits"
        } else {
            "Attach a workspace path without sending"
        };
        Choice::new(
            "message-square-plus",
            tr("Add to chat"),
            detail,
            move |s, w, cx| {
                s.add_reference(&file, None, w, cx);
            },
        )
    }

    pub(super) fn add_reference(
        &mut self,
        path: &str,
        lines: Option<(u32, u32)>,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        let Some(reference) = Attachment::workspace(path, lines) else {
            self.fail("This path cannot be attached as a workspace reference.");
            return;
        };
        if self.tab().is_draft() || self.agent().is_some_and(Agent::writable) {
            self.attach_reference(self.tab().clone(), reference, w, cx);
            return;
        }
        let new = reference.clone();
        let mut choices = vec![Choice::new(
            "square-pen",
            "New agent draft",
            "Reference the saved file",
            move |s, w, cx| {
                s.attach_reference(s.fresh_draft(), new.clone(), w, cx);
            },
        )];
        if let Some(view) = self.view() {
            for tab in view.tabs.iter().filter(|t| t.is_draft()) {
                let Some(key) = tab.draft_key(&self.workspace) else {
                    continue;
                };
                if !self.draft_has_content(&key) {
                    continue;
                }
                let tab = tab.clone();
                let title = self.drafts.get(&key).map_or("", |d| d.text.trim());
                let value = reference.clone();
                choices.push(Choice::new(
                    "pencil",
                    if title.is_empty() {
                        "Unsent draft".into()
                    } else {
                        label(title, 72)
                    },
                    "Continue a draft",
                    move |s, w, cx| s.attach_reference(tab.clone(), value.clone(), w, cx),
                ));
            }
        }
        for agent in self
            .dir
            .for_workspace(&self.workspace)
            .into_iter()
            .filter(|a| a.writable())
        {
            let tab = Tab::Agent(agent.id.clone());
            let value = reference.clone();
            choices.push(Choice::new(
                "message-square",
                agent.name(),
                agent.model(),
                move |s, w, cx| {
                    s.attach_reference(tab.clone(), value.clone(), w, cx);
                },
            ));
        }
        self.picker(
            format!("Add {} to chat", label(&reference.name, 42)),
            choices,
            w,
            cx,
        );
    }

    fn attach_reference(&mut self, tab: Tab, reference: Attachment, w: &mut Window, cx: &mut Cx) {
        if let Tab::Agent(id) = &tab
            && !self
                .dir
                .for_workspace(&self.workspace)
                .iter()
                .any(|a| a.id == *id && a.writable())
        {
            self.fail("This conversation is no longer writable.");
            return;
        }
        if self.tab() != &tab {
            self.open_tab(tab, w, cx);
        }
        let draft = self.drafts.entry(self.draft_key.clone()).or_default();
        if draft.sending {
            self.fail("Wait for the pending message before attaching a file.");
            return;
        }
        if !draft
            .attachments
            .iter()
            .any(|a| a.payload == reference.payload)
        {
            draft.attachments.push(reference);
            draft.changed();
        }
        self.focus_composer(w, cx);
        cx.notify();
    }
}
