//! The text input is a single native editor. Draft contents and in-flight
//! receipts are kept separately for each workspace or existing agent.
use super::*;

mod actions;
mod attachments;
mod children;
mod completion;
mod fork;
pub(super) use completion::Completion;
mod permissions;
mod presets;
mod profiles;
mod providers;
mod recent;
pub(super) use recent::Recent;
mod rewind;
mod search;
mod shortcuts;
mod speech;
pub(super) use speech::Speech;
mod submission;
mod transcript;

pub(super) fn transcript_state() -> gpui::ListState {
    // The pagination control and status footer occupy the two stable boundary rows.
    let list = gpui::ListState::new(2, gpui::ListAlignment::Top, px(220.));
    list.set_follow_mode(gpui::FollowMode::Tail);
    list
}

impl Desktop {
    pub(super) fn draft_has_content(&self, key: &str) -> bool {
        if let Some(draft) = self.drafts.get(key)
            && (draft.has_transient_work() || !draft.text.is_empty())
        {
            return true;
        }
        !self.modified_drafts.contains(key)
            && self
                .services
                .prefs
                .borrow()
                .host_layouts
                .get(self.host_id())
                .and_then(|host| host.drafts.get(key))
                .is_some_and(|s| !s.is_empty())
    }

    // Prefer the workspace's empty primary composer. A pending draft,
    // instructions or an upload must never be included in a second task.
    pub(super) fn fresh_draft(&self) -> Tab {
        if self.draft_has_content(&format!("new:{}", self.workspace)) {
            Tab::Draft(uuid::Uuid::new_v4().to_string())
        } else {
            Tab::New
        }
    }

    pub(super) fn new_agent(&mut self, window: &mut Window, cx: &mut Cx) {
        if self.workspace().is_some() {
            self.open_tab(self.fresh_draft(), window, cx);
        } else if self.dir.workspaces.rows.is_empty() {
            self.new_workspace(window, cx);
        } else {
            let options = self
                .dir
                .sorted()
                .into_iter()
                .map(|ws| {
                    let id = ws.id.clone();
                    Choice::new(
                        "folder",
                        ws.title(),
                        &ws.project_display_name,
                        move |s, w, cx| {
                            s.select_workspace_tab(id.clone(), Some(Tab::New), w, cx);
                        },
                    )
                })
                .collect();
            self.picker("Start an agent in…", options, window, cx);
        }
    }

    pub(super) fn use_draft(&mut self, key: String, window: &mut Window, cx: &mut Cx) {
        self.completion = None;
        let same = self.draft_key == key;
        self.draft_key = key.clone();
        let saved = self
            .services
            .prefs
            .borrow()
            .host_layouts
            .get(self.host_id())
            .and_then(|s| s.drafts.get(&key))
            .cloned()
            .unwrap_or_default();
        let draft = self.drafts.entry(key.clone()).or_default();
        if !self.modified_drafts.contains(&key)
            && !draft.sending
            && draft.attachments.is_empty()
            && draft.text != saved
        {
            draft.text = saved;
            draft.changed();
        } else if same {
            return;
        }
        self.composer.update(cx, |state, cx| {
            state.set_value(draft.text.clone(), window, cx)
        });
    }
    pub(super) fn suggestion(&self) -> Option<&str> {
        if self.page != Page::Workspace
            || self.modal.is_some()
            || !self.connection.online()
            || self
                .drafts
                .get(&self.draft_key)
                .is_some_and(|d| d.sending || !d.text.is_empty() || !d.attachments.is_empty())
        {
            return None;
        }
        self.agent()?.suggestion(&self.overview.config)
    }

    pub(super) fn accept_suggestion(&mut self, window: &mut Window, cx: &mut Cx) -> bool {
        if !self.composer.read(cx).value().is_empty() {
            return false;
        }
        let Some(value) = self.suggestion().map(str::to_owned) else {
            return false;
        };
        self.fill_composer(value, window, cx);
        true
    }

    // TextareaState programmatic edits can suppress InputEvent::Change.
    // Keep the receipt, persisted draft and visible text in sync immediately.
    fn fill_composer(&mut self, value: String, window: &mut Window, cx: &mut Cx) {
        let input = self.composer.clone();
        input.update(cx, |state, cx| {
            state.select_all(window, cx);
            state.replace(value, window, cx);
            state.focus(window, cx);
        });
        self.composer_event(&input, &InputEvent::Change, window, cx);
    }

    pub(super) fn focus_composer(&mut self, window: &mut Window, cx: &mut Cx) {
        self.composer
            .update(cx, |state, cx| state.focus(window, cx));
    }
    pub(super) fn composer_event(
        &mut self,
        input: &Entity<TextareaState>,
        event: &InputEvent,
        window: &mut Window,
        cx: &mut Cx,
    ) {
        if self.draft_key.is_empty() {
            return;
        }
        match event {
            InputEvent::Change => {
                let draft = self.drafts.entry(self.draft_key.clone()).or_default();
                let contents = input.read(cx).value().to_string();
                if contents != draft.text {
                    draft.text = contents;
                    draft.changed();
                    self.modified_drafts.insert(self.draft_key.clone());
                    self.persist(cx);
                    if self.tab() != &Tab::Bot {
                        self.update_completion(window, cx);
                    }
                }
                cx.notify();
            }
            InputEvent::PressEnter { secondary, shift }
                if *secondary || (!*shift && self.services.prefs.borrow().submit_on_enter) =>
            {
                if self.modal.is_none() && (*secondary || !self.completion_key("enter", window, cx))
                {
                    self.submit(window, cx);
                }
            }
            _ => cx.notify(),
        }
    }

    pub(super) fn reload_agent(&mut self) {
        if let Some(id) = self.agent_id().map(str::to_owned) {
            self.rpc("agent.get", json!({"agentId":id}), move |s, data, _, _| {
                if s.dir.agents.rows.contains_key(&id) {
                    s.dir.agents.put(&data["agent"]);
                }
            });
        }
    }

    pub(super) fn following(&self) -> bool {
        self.chat_scroll.is_following_tail()
    }

    pub(super) fn load_timeline(&mut self, prior: bool) {
        let Some(id) = self.agent_id().map(str::to_owned) else {
            return;
        };
        if self.page != Page::Workspace {
            return;
        }
        if self.timeline.loading {
            self.timeline.refresh_pending |= !prior;
            return;
        }
        let mut params = json!({"agentId":id,"limit":60,"direction":if prior{"before"}else{"tail"},"projection":"projected"});
        if prior {
            let Some(cursor) = self.timeline.cursor() else {
                return;
            };
            params["cursor"] = cursor;
        }
        let subscription = self
            .connection
            .subscriptions
            .get(&Stream::Timeline)
            .cloned();
        self.timeline.loading =
            self.request("agent.timeline.get", params, move |s, reply, _, _| {
                if s.agent_id() != Some(&id)
                    || s.page != Page::Workspace
                    || s.connection.subscriptions.get(&Stream::Timeline) != subscription.as_ref()
                {
                    return;
                }
                match checked(reply) {
                    Ok(data) => {
                        let old = s.timeline.entries.len();
                        let anchor = if prior { None } else { s.reading_anchor() };
                        let replaced =
                            !prior && (data["epoch"] != s.timeline.epoch || data["reset"] == true);
                        if data["staleCursor"] == true && prior {
                            s.timeline.refresh_pending = true;
                        } else {
                            s.timeline.merge(&data, prior);
                            if replaced {
                                s.expanded.clear();
                                s.chat_scroll = transcript_state();
                            } else if let Some(anchor) = anchor {
                                s.restore_anchor(anchor);
                            } else if prior && s.timeline.entries.len() > old {
                                s.prepend_transcript(s.timeline.entries.len() - old);
                            }
                        }
                    }
                    Err(error) => s.timeline.error = Some(error),
                }
                s.timeline.finish_loading();
                if std::mem::take(&mut s.timeline.refresh_pending) {
                    s.load_timeline(false);
                }
            });
    }
    fn stop(&mut self, _: &mut Window, _: &mut Cx) {
        if let Some(id) = self.agent_id() {
            self.rpc("agent.cancel", json!({"agentId":id}), |s, _, _, _| {
                s.reload_agent()
            });
        }
    }
    pub(super) fn pick_behavior(&mut self, window: &mut Window, cx: &mut Cx) {
        let choices = [
            (
                ActiveTurn::Queue,
                tr("Queue"),
                tr("Send after this turn finishes"),
                "list-end",
            ),
            (
                ActiveTurn::Steer,
                tr("Steer"),
                tr("Guide the current turn"),
                "corner-down-right",
            ),
            (
                ActiveTurn::Interrupt,
                tr("Interrupt"),
                tr("Stop the current turn and send"),
                "square",
            ),
        ]
        .into_iter()
        .map(|(key, name, detail, symbol)| {
            Choice::new(symbol, name, detail, move |s, _, cx| {
                s.services.prefs.borrow_mut().active_turn = key;
                s.persist(cx);
                cx.refresh_windows();
            })
            .selected(key == self.services.prefs.borrow().active_turn)
        })
        .collect();
        self.picker(tr("When the agent is busy"), choices, window, cx);
    }
}
