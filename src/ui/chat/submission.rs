//! A send is bound to one draft revision, even if the user keeps typing,
//! navigates or switches tabs while the host checks a linked preset.
use super::*;
use std::collections::VecDeque;

struct Submission {
    workspace: String,
    agent: Option<String>,
    queued: bool,
    key: String,
    receipt: Option<String>,
    method: &'static str,
    params: Value,
    files: VecDeque<(usize, LocalFile)>,
}

enum PresetLookup {
    Agent,
    New { name: String, source: String },
}

impl PresetLookup {
    fn missing(&self, context: &Value) -> Option<String> {
        match self {
            Self::Agent
                if context["selectedAvailable"] == false
                    && context["selectedModelPreset"].is_object() =>
            {
                Some(text(&context["selectedModelPreset"], "name"))
            }
            Self::New { name, source }
                if !array(context, "presets")
                    .iter()
                    .any(|p| p["name"] == *name && p["source"] == *source) =>
            {
                Some(name.clone())
            }
            _ => None,
        }
    }
}
impl Desktop {
    pub(in crate::ui) fn submit(&mut self, window: &mut Window, cx: &mut Cx) {
        if self.tab() == &Tab::Bot && self.page == Page::Workspace {
            self.send_bot();
            return;
        }
        if self.speech.is_some() {
            self.fail("Finish dictating or end the call before sending a message.");
            return;
        }
        if self.page != Page::Workspace
            || !matches!(self.tab(), Tab::New | Tab::Draft(_) | Tab::Agent(_))
        {
            return;
        }
        self.completion = None;
        if !self.check_shortcut(window, cx) {
            self.submit_message(window, cx);
        }
    }

    pub(super) fn submit_message(&mut self, window: &mut Window, cx: &mut Cx) {
        let Some(workspace) = self.workspace().cloned() else {
            return;
        };
        let agent = self.agent_id().map(str::to_owned);
        if agent.is_some() && self.agent().is_none_or(|a| !a.writable()) {
            return;
        }
        if agent.is_none() && self.selection.provider.is_empty() {
            self.pick_provider(window, cx);
            return;
        }
        let behavior = self
            .agent()
            .is_some_and(Agent::running)
            .then_some(self.services.prefs.borrow().active_turn.key());
        let key = self.draft_key.clone();
        let review_all = self.feature("checkout-diff-all-v1");
        let Some(draft) = self.drafts.get_mut(&key) else {
            return;
        };
        if draft.sending || (draft.text.trim().is_empty() && draft.attachments.is_empty()) {
            return;
        }
        if let Err(error) = draft.validate(review_all) {
            self.fail(error);
            return;
        }
        let (method, params) =
            draft.message(&workspace, &self.selection, agent.as_deref(), behavior);
        draft.sending = true;
        let submission = Submission {
            workspace: workspace.id,
            agent,
            queued: behavior == Some("queue"),
            receipt: draft.key.clone(),
            key: key.clone(),
            method,
            params,
            files: draft
                .attachments
                .iter()
                .filter(|a| !a.image)
                .enumerate()
                .filter_map(|(index, a)| Some((index, a.file.clone()?)))
                .collect(),
        };

        // With a deleted preset the daemon can accept a queued message, then
        // reject it at provider admission. Keep the draft until the selection
        // can be resolved. Restricted guests cannot read the owner's library.
        let lookup = if let Some(agent) = self.agent()
            && agent.has_selected_model_preset
            && self.supports("agent.model_preset.context")
        {
            Some((
                "agent.model_preset.context",
                json!({"agentId":agent.id}),
                PresetLookup::Agent,
            ))
        } else if submission.agent.is_none()
            && self.supports("provider.presets.list")
            && let Some(preset) = &self.selection.preset
            && preset.cwd == workspace.cwd
        {
            Some((
                "provider.presets.list",
                json!({"provider":self.selection.provider,"cwd":workspace.cwd}),
                PresetLookup::New {
                    name: preset.name.clone(),
                    source: preset.source.clone(),
                },
            ))
        } else {
            None
        };
        if let Some((method, params, lookup)) = lookup {
            if !self.request(method, params, move |s, result, w, cx| {
                let missing = match checked(result) {
                    Ok(data) => lookup.missing(&data),
                    Err(e) => {
                        s.finish_submission(&submission.key);
                        s.fail(e);
                        return;
                    }
                };
                if let Some(name) = missing {
                    s.finish_submission(&submission.key);
                    s.fail(format!(
                        "Preset “{name}” is unavailable. Select a model and send again."
                    ));
                    if s.draft_key == submission.key
                        && s.workspace == submission.workspace
                        && s.page == Page::Workspace
                        && s.modal.is_none()
                        && matches!(s.tab(), Tab::New | Tab::Draft(_) | Tab::Agent(_))
                    {
                        s.pick_model(w, cx);
                    }
                    return;
                }
                s.deliver(submission, w, cx);
            }) {
                self.finish_submission(&key);
            }
        } else {
            self.deliver(submission, window, cx);
        }
        cx.notify();
    }

    fn upload_attachment(&mut self, mut send: Submission, index: usize, file: LocalFile) {
        if !self.supports("file.upload") {
            self.finish_submission(&send.key);
            self.fail("This host or share does not support file uploads.");
            return;
        }
        let key = send.key.clone();
        let result = self.connection.upload(
            file.clone(),
            Box::new(move |s, result, w, cx| {
                let uploaded = match checked(result).and_then(|value| file.completed(&value)) {
                    Ok(uploaded) => uploaded,
                    Err(error) => {
                        s.finish_submission(&send.key);
                        s.fail(error);
                        return;
                    }
                };
                // Reuse completed uploads if sending the actual message fails.
                // Index in the snapshot and position in a still-editable draft
                // may differ, so only replace the original in-memory file.
                if let Some(draft) = s.drafts.get_mut(&send.key)
                    && let Some(item) = draft.attachments.iter_mut().find(|a| {
                        a.file.as_ref().is_some_and(|source| {
                            std::sync::Arc::ptr_eq(&source.bytes, &file.bytes)
                        })
                    })
                {
                    item.payload = uploaded.clone();
                    item.file = None;
                }
                send.params["attachments"][index] = uploaded;
                s.deliver(send, w, cx);
            }),
        );
        if let Err(error) = result {
            self.finish_submission(&key);
            self.fail(error.to_string());
        }
    }

    fn finish_submission(&mut self, key: &str) {
        if let Some(draft) = self.drafts.get_mut(key) {
            draft.sending = false;
        }
    }

    fn deliver(&mut self, mut send: Submission, window: &mut Window, cx: &mut Cx) {
        if let Some((index, file)) = send.files.pop_front() {
            self.upload_attachment(send, index, file);
            return;
        }
        let Submission {
            workspace,
            agent,
            queued,
            key,
            receipt,
            method,
            params,
            ..
        } = send;
        let original_key = key.clone();
        if self.request(method, params, move |this, result, window, cx| {
            let Some(draft) = this.drafts.get_mut(&key) else {
                return;
            };
            draft.sending = false;
            let data = match checked(result) {
                Ok(data) => data,
                Err(e) => {
                    this.fail(e);
                    return;
                }
            };
            let unmodified = draft.key == receipt;
            let current = this.draft_key == key;
            if unmodified {
                *draft = Draft::default();
                this.modified_drafts.insert(key.clone());
                if current {
                    this.composer
                        .update(cx, |state, cx| state.set_value("", window, cx));
                }
                this.persist(cx);
            }
            let active = current
                && this.workspace == workspace
                && this.page == Page::Workspace
                && this.modal.is_none();
            if agent.is_none() {
                if let Some(id) = this.dir.agents.put(&data["agent"]) {
                    if active && unmodified && this.tab().is_draft() {
                        if let Tab::Draft(_) = this.tab() {
                            let view = this.view_mut();
                            let assigned = Tab::Agent(id.clone());
                            view.tabs.retain(|t| t != &assigned);
                            if let Some(entry) = view.tabs.iter_mut().find(|t| **t == view.active) {
                                *entry = assigned;
                            }
                            view.draft_selections.remove(&key);
                        }
                        this.open_tab(Tab::Agent(id), window, cx);
                    } else {
                        this.success("Agent created");
                    }
                } else {
                    this.fail(
                        "Ait accepted the prompt but returned no agent. Refresh the workspace.",
                    );
                }
            } else if active && this.agent_id() == agent.as_deref() {
                this.chat_scroll.set_follow_mode(gpui::FollowMode::Tail);
                this.load_timeline(false);
                this.focus_composer(window, cx);
                if queued {
                    this.success("Message queued");
                }
            }
        }) {
            self.connection.activity();
            self.presence(window);
        } else {
            self.finish_submission(&original_key);
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn missing_presets_are_not_replaced_with_a_different_source() {
        let check = PresetLookup::New {
            name: "work".into(),
            source: "ait".into(),
        };
        let other = json!({"presets":[{"name":"work","source":"provider"}]});
        assert_eq!(check.missing(&other), Some("work".into()));
        assert!(
            check
                .missing(&json!({"presets":[{"name":"work","source":"ait"}]}))
                .is_none()
        );
        assert!(
            PresetLookup::Agent
                .missing(&json!({"selectedModelPreset":null,"selectedAvailable":false}))
                .is_none()
        );
        assert_eq!(
            PresetLookup::Agent
                .missing(&json!({"selectedModelPreset":{"name":"work"},"selectedAvailable":false})),
            Some("work".into())
        );
    }
}
