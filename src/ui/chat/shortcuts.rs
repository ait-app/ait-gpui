//! Check provider command ownership again at submission. An old completion
//! result must never archive an agent after the user has changed tabs.
use super::*;

impl Desktop {
    pub(super) fn client_commands(
        &self,
        catalog: &Value,
        query: &str,
    ) -> Vec<(Shortcut, &'static str)> {
        if self
            .drafts
            .get(&self.draft_key)
            .is_some_and(|d| !d.attachments.is_empty())
        {
            return vec![];
        }
        Shortcut::ALL
            .into_iter()
            .filter(|kind| self.shortcut_supported(*kind))
            .filter_map(|kind| {
                let names = kind.names();
                let name = names
                    .iter()
                    .copied()
                    .find(|name| *name == query)
                    .or_else(|| names.iter().copied().find(|name| name.starts_with(query)))?;
                (kind.owner(name, catalog) == CommandOwner::Client).then_some((kind, name))
            })
            .collect()
    }

    pub(super) fn shortcut_supported(&self, command: Shortcut) -> bool {
        let Some(agent) = self.agent().filter(|a| a.writable()) else {
            return false;
        };
        match command {
            Shortcut::Archive | Shortcut::Clear => {
                agent.capabilities["supportsArchive"] != false && self.supports("agent.archive")
            }
            Shortcut::Aside => {
                self.supports("agent.side_question.ask")
                    && self.supports("agent.side_question.history")
            }
        }
    }

    pub(super) fn check_shortcut(&mut self, w: &mut Window, cx: &mut Cx) -> bool {
        let Some(agent) = self.agent_id().map(str::to_owned) else {
            return false;
        };
        let key = self.draft_key.clone();
        let Some(draft) = self.drafts.get_mut(&key) else {
            return false;
        };
        let Some((command, name)) = Shortcut::parse(&draft.text, !draft.attachments.is_empty())
        else {
            return false;
        };
        if draft.sending {
            return true;
        }
        let name = name.to_owned();
        let revision = draft
            .key
            .get_or_insert_with(|| uuid::Uuid::new_v4().to_string())
            .clone();
        let Some(params) = self.command_query() else {
            self.run_shortcut(command, w, cx);
            return true;
        };
        self.drafts.get_mut(&key).unwrap().sending = true;
        let pending = key.clone();
        let sent = self.request("agent.commands.list.v2", params, move |s, reply, w, cx| {
            let Some(draft) = s.drafts.get_mut(&pending) else {
                return;
            };
            draft.sending = false;
            if draft.key.as_ref() != Some(&revision) || s.draft_key != pending || s.agent_id() != Some(&agent) || s.modal.is_some() || s.page != Page::Workspace || s.speech.is_some() {
                return;
            }
            let catalog = match checked(reply) {
                Ok(data) if data["agentId"] == agent => data,
                Ok(_) => {
                    s.fail("The active command list changed. Try again.");
                    return;
                }
                Err(e) => {
                    s.fail(format!("Could not check slash commands. {e}"));
                    return;
                }
            };
            match command.owner(&name, &catalog) {
                CommandOwner::Client => s.run_shortcut(command, w, cx),
                CommandOwner::Provider => s.submit_message(w, cx),
                CommandOwner::Ambiguous => s.fail(format!("More than one provider command claims /{name}. Nothing was sent.")),
                CommandOwner::Unknown => s.fail("The host could not verify which command would run. Try again after reconnecting."),
            }
        });
        if !sent && let Some(d) = self.drafts.get_mut(&key) {
            d.sending = false;
        }
        true
    }

    fn run_shortcut(&mut self, command: Shortcut, w: &mut Window, cx: &mut Cx) {
        if !self.shortcut_supported(command) {
            self.fail("This action is unavailable for the current agent.");
            return;
        }
        let key = self.draft_key.clone();
        let agent = self.agent().unwrap();
        let id = agent.id.clone();
        let revision = self.drafts[&key].key.clone();
        if command == Shortcut::Aside {
            let draft = &self.drafts[&key];
            if !draft.attachments.is_empty() {
                self.fail("Side questions do not accept attachments. Remove the attachments before asking.");
                return;
            }
            let question = Shortcut::question(&draft.text);
            if question.is_empty() {
                self.fill_composer(String::new(), w, cx);
                self.side_history(w, cx);
                return;
            }
            let params = json!({"agentId":id,"question":question,"requestId":revision});
            self.drafts.get_mut(&key).unwrap().sending = true;
            let pending = key.clone();
            if !self.request(
                "agent.side_question.ask",
                params,
                move |s, response, w, cx| {
                    if let Some(draft) = s.drafts.get_mut(&pending) {
                        draft.sending = false;
                    }
                    match checked(response) {
                        Ok(reply) if reply["receipt"] == "accepted" => {
                            s.clear_command(&pending, &revision, w, cx);
                            if s.agent_id() == Some(&id)
                                && s.modal.is_none()
                                && s.page == Page::Workspace
                            {
                                s.side_history(w, cx);
                            } else {
                                s.success("Side question accepted");
                            }
                        }
                        Ok(reply) => s.fail(
                            reply["reason"]
                                .as_str()
                                .unwrap_or("Check side question history before retrying."),
                        ),
                        Err(error) => s.fail(error),
                    }
                },
            ) && let Some(draft) = self.drafts.get_mut(&key)
            {
                draft.sending = false;
            }
            return;
        }
        let selection = Selection::from_agent(agent);
        let fresh = command == Shortcut::Clear;
        let title = if fresh {
            "Archive and start a new draft?"
        } else {
            "Archive this agent?"
        };
        let detail = format!(
            "“{}” will move to History.{}",
            agent.name(),
            if fresh {
                " The new draft will use this agent’s provider, model, reasoning and permission mode."
            } else {
                ""
            }
        );
        self.confirm(title, detail, tr("Archive"), w, cx, move |s, w, cx| {
            if s.agent_id() != Some(&id)
                || s.draft_key != key
                || !s.shortcut_supported(command)
                || s.drafts
                    .get(&key)
                    .is_none_or(|d| d.key != revision || d.sending)
            {
                return;
            }
            let progress = s.progress(tr("Archiving agent").into(), "Waiting for the host…", w, cx);
            if fresh {
                s.clear_after_archive.insert(id.clone(), selection.clone());
            }
            s.drafts.get_mut(&key).unwrap().sending = true;
            let pending = key.clone();
            let archived = id.clone();
            let revision = revision.clone();
            let sent = s.request(
                "agent.archive",
                json!({"agentId":id}),
                move |s, reply, w, cx| {
                    if s.in_progress(progress) {
                        s.dismiss(w, cx);
                    }
                    if let Some(draft) = s.drafts.get_mut(&pending) {
                        draft.sending = false;
                    }
                    if let Err(message) = checked(reply) {
                        s.clear_after_archive.remove(&archived);
                        s.fail(message);
                        return;
                    }
                    s.dir.agents.rows.remove(&archived);
                    s.remove_agent(&archived, w, cx);
                    s.clear_command(&pending, &revision, w, cx);
                    s.success(tr("Agent archived"));
                },
            );
            if !sent {
                s.dismiss(w, cx);
                s.clear_after_archive.remove(&id);
                s.drafts.get_mut(&key).unwrap().sending = false;
            }
        });
    }

    fn clear_command(&mut self, key: &str, revision: &Option<String>, w: &mut Window, cx: &mut Cx) {
        if let Some(draft) = self.drafts.get_mut(key)
            && &draft.key == revision
        {
            *draft = Draft::default();
            self.modified_drafts.insert(key.to_owned());
            if self.draft_key == key {
                self.composer
                    .update(cx, |state, cx| state.set_value("", w, cx));
            }
            self.persist(cx);
        }
    }
}
