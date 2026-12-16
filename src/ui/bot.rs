//! One optional manager tab per workspace. The daemon runs the bot and
//! retains its context when a window closes or the feature is hidden.
use super::*;
use gpui::Div;
use uuid::Uuid;

mod automation;
pub(super) use automation::WebhookReceipt;
mod channels;
mod pairing;
pub(super) use pairing::Pairing;
mod settings;
mod tickets;
mod view;

const BOT_CORE: &[&str] = &[
    "bot.get",
    "bot.setup",
    "bot.update",
    "bot.pause",
    "bot.resume",
    "bot.remove",
    "bot.channel.list",
    "bot.channel.types",
    "bot.channel.create",
    "bot.channel.update",
    "bot.channel.delete",
    "bot.channel.status",
    "bot.conversation.list",
    "bot.conversation.open",
    "bot.message.send",
    "bot.history.get",
    "bot.turn.get",
    "bot.turn.cancel",
    "bot.memory.get",
    "bot.memory.update",
];

#[derive(Default)]
pub(super) struct BotPage {
    pub data: Bot,
    id: Uuid,
    refresh: Uuid,
    scroll: ScrollHandle,
    loading: bool,
    changing: bool,
    pub loaded: bool,
    pub(super) error: Option<String>,
}

impl Desktop {
    pub(super) fn bot_enabled(&self) -> bool {
        self.services.prefs.borrow().workspace_bots
    }

    pub(super) fn bot_supported(&self) -> bool {
        self.feature("workspace-bots-v2")
            && self.supports("bot.get")
            && self
                .connection
                .server
                .as_ref()
                .is_some_and(|s| BOT_CORE.iter().all(|key| s.supports(key)))
    }

    fn on_bot(&self) -> bool {
        matches!(self.tab(), Tab::Bot | Tab::WorkspaceSettings)
            && self.page == Page::Workspace
            && self.bot_enabled()
            && self.bot_supported()
    }

    pub(super) fn can_message_bot(&self) -> bool {
        self.on_bot()
            && self.tab() == &Tab::Bot
            && self.scope() == Scope::Owner
            && self.bot.data.active()
            && self.bot.data.builtin()
            && self.bot.error.is_none()
    }

    pub(super) fn model_description(&self, execution: &Value) -> String {
        let provider = text(execution, "provider");
        let id = text(execution, "model");
        let name = provider_label(&provider);
        if id.is_empty() {
            return name.into();
        }
        let model = self
            .catalog
            .get(&provider)
            .and_then(|p| array(p, "models").iter().find(|m| m["id"] == id))
            .and_then(|m| m["label"].as_str())
            .filter(|v| !v.is_empty())
            .unwrap_or(&id);
        format!("{name} · {model}")
    }

    pub(super) fn toggle_workspace_bot(&mut self, active: bool, w: &mut Window, cx: &mut Cx) {
        let channel = self.bot.data.channel().to_owned();
        let (heading, description, action) = if active {
            (
                "Pause workspace bot?",
                "This also pauses connected channels.",
                tr("Pause"),
            )
        } else {
            (
                "Resume workspace bot?",
                "Configured channels can receive messages again.",
                tr("Resume"),
            )
        };
        self.form(
            heading,
            description,
            action,
            vec![],
            w,
            cx,
            move |s, _, _, _| {
                if s.bot.data.channel() != channel || s.bot.data.active() != active {
                    return Err("The bot state changed. Check its current status.".into());
                }
                s.bot_query(
                    "bot.get",
                    json!({"workspaceId":s.workspace}),
                    move |s, data, _, _| {
                        let bot = &data["bot"];
                        if bot["workspaceId"] != s.workspace
                            || bot["builtinChannelId"] != s.bot.data.channel()
                            || (bot["state"]["kind"] == "active") != active
                        {
                            s.fail("The bot changed. Check its current status.");
                            s.refresh_bot();
                            return;
                        }
                        if active {
                            s.bot_change("bot.pause", json!({}), "Bot paused");
                        } else {
                            s.bot_change("bot.resume", json!({}), "Bot resumed");
                        }
                    },
                );
                Ok(())
            },
        );
    }

    pub(super) fn open_bot(&mut self, w: &mut Window, cx: &mut Cx) {
        self.bot = BotPage {
            id: Uuid::new_v4(),
            ..Default::default()
        };
        self.focus.focus(w, cx);
        self.use_draft(String::new(), w, cx);
        self.refresh_bot();
    }

    pub(super) fn bot_tick(&mut self, tick: u64, w: &Window) {
        if self.on_bot()
            && !self.bot.loading
            && !self.bot.changing
            && self.modal.is_none()
            && w.is_window_active()
            && tick.is_multiple_of(if self.bot.data.working() {
                1
            } else if !self.bot.loaded {
                2
            } else {
                9
            })
        {
            self.refresh_bot();
        }
    }

    fn bot_fetch(
        &mut self,
        method: &'static str,
        params: Value,
        next: impl FnOnce(&mut Self, Value, &mut Window, &mut Cx) + 'static,
    ) {
        let id = self.bot.refresh;
        self.bot.loading = true;
        if !self.request(method, params, move |s, reply, w, cx| {
            if s.bot.refresh != id {
                return;
            }
            s.bot.loading = false;
            if !s.on_bot() {
                return;
            }
            let had_composer = s.can_message_bot();
            match checked(reply) {
                Ok(data) => {
                    s.bot.error = None;
                    next(s, data, w, cx);
                }
                Err(error) => s.bot.error = Some(error),
            }
            // A paused or retired bot removes the focused text editor. Keep
            // window shortcuts reachable across these asynchronous changes.
            if s.modal.is_none() && had_composer != s.can_message_bot() {
                s.focus_active_tab(w, cx);
            }
        }) {
            self.bot.loading = false;
            self.bot.error = Some("Reconnect to refresh the workspace bot.".into());
        }
    }

    pub(super) fn refresh_bot(&mut self) {
        if !self.on_bot() || self.bot.changing {
            return;
        }
        self.bot.refresh = Uuid::new_v4();
        self.bot_fetch(
            "bot.get",
            json!({"workspaceId":self.workspace}),
            |s, mut data, w, cx| {
                s.bot.loaded = true;
                let info = data["bot"].take();
                if !info.is_null()
                    && (info["workspaceId"] != s.workspace || !info["builtinChannelId"].is_string())
                {
                    s.bot.error = Some("The bot belongs to a different workspace.".into());
                    return;
                }
                s.bot.data.install(info);
                if s.tab() == &Tab::WorkspaceSettings {
                    return;
                }
                if s.bot.data.channel().is_empty() {
                    s.use_draft(String::new(), w, cx);
                    return;
                }
                s.bot_fetch(
                    "bot.conversation.list",
                    json!({"workspaceId":s.workspace}),
                    |s, data, w, cx| {
                        s.bot
                            .data
                            .conversations(array(&data, "conversations").to_vec());
                        if s.bot.data.selected.is_empty()
                            && s.bot.data.active()
                            && s.scope() == Scope::Owner
                        {
                            s.bot_fetch(
                                "bot.conversation.open",
                                json!({"workspaceId":s.workspace}),
                                |s, data, w, cx| {
                                    if data["conversation"]["channelId"] != s.bot.data.channel() {
                                        s.bot.error = Some(
                                            "The workspace bot changed. Reload its conversation."
                                                .into(),
                                        );
                                        return;
                                    }
                                    let id = text(&data["conversation"], "id");
                                    s.bot.data.chats.push(data["conversation"].clone());
                                    s.bot.data.select(&id);
                                    s.load_bot_history(false, w, cx);
                                },
                            );
                        } else {
                            s.load_bot_history(false, w, cx);
                        }
                    },
                );
            },
        );
    }

    fn load_bot_history(&mut self, earlier: bool, w: &mut Window, cx: &mut Cx) {
        let current = &self.bot.data;
        let key = if current.builtin() {
            format!(
                "bot:{}:{}:{}",
                self.workspace,
                current.channel(),
                current.selected
            )
        } else {
            String::new()
        };
        if key != self.draft_key {
            self.use_draft(key, w, cx);
            if self.modal.is_none() {
                self.focus_active_tab(w, cx);
            }
        }
        if self.bot.data.selected.is_empty() {
            return;
        }
        let after = self.bot.data.after(earlier);
        let params = json!({"workspaceId":self.workspace,"conversationId":self.bot.data.selected,
            "afterSequence":after,"limit":if earlier { BOT_PAGE } else { 50 }});
        self.bot_fetch("bot.history.get", params, move |s, data, _, _| {
            let before = s.bot.data.turns.len();
            let scroll = &s.bot.scroll;
            let near_end = scroll.max_offset().y + scroll.offset().y < px(56.);
            let top = scroll.top_item();
            s.bot.data.merge(&data);
            if earlier {
                scroll.scroll_to_item(top + s.bot.data.turns.len().saturating_sub(before));
            } else if near_end || before == 0 {
                scroll.scroll_to_bottom();
            }
        });
    }

    fn choose_bot_chat(&mut self, w: &mut Window, cx: &mut Cx) {
        let mut chats = Vec::new();
        for chat in &self.bot.data.chats {
            let id = text(chat, "id");
            let title = if chat["channelId"] == self.bot.data.channel() {
                "Workspace chat".into()
            } else {
                format!("{} · {}", text(chat, "channelKind"), text(chat, "peer"))
            };
            let selected = id == self.bot.data.selected;
            chats.push(
                Choice::new(
                    "messages-square",
                    title,
                    text(chat, "lastActivityAt"),
                    move |s, w, cx| {
                        s.bot.data.select(&id);
                        s.bot.refresh = Uuid::new_v4();
                        s.bot.scroll = ScrollHandle::new();
                        s.load_bot_history(false, w, cx);
                    },
                )
                .selected(selected),
            );
        }
        self.picker("Bot conversations", chats, w, cx);
    }

    pub(super) fn send_bot(&mut self) {
        if !self.can_message_bot() || self.bot.changing {
            return;
        }
        let key = self.draft_key.clone();
        let Some(draft) = self.drafts.get_mut(&key) else {
            return;
        };
        if key.is_empty() || draft.sending || draft.text.trim().is_empty() {
            return;
        }
        if draft.text.len() > 16 * 1024 || draft.text.contains('\0') {
            self.fail("Bot messages must be at most 16 KiB and contain no null characters.");
            return;
        }
        let receipt = draft
            .key
            .get_or_insert_with(|| Uuid::new_v4().to_string())
            .clone();
        let params = json!({"workspaceId":self.workspace, "conversationId":self.bot.data.selected,
            "messageId":receipt,"text":draft.text});
        draft.sending = true;
        let current = key.clone();
        let sent = self.request("bot.message.send", params, move |s, reply, w, cx| {
            // A duplicate with the same receipt means the host already saved this message.
            let result = match reply {
                Ok(v) if v["duplicate"] == true && v["turn"]["messageId"] == receipt => Ok(v),
                other => checked(other),
            };
            let Some(draft) = s.drafts.get_mut(&current) else {
                return;
            };
            draft.sending = false;
            if let Err(error) = result {
                s.fail(error);
                return;
            }
            if draft.key.as_ref() == Some(&receipt) {
                *draft = Draft::default();
                s.modified_drafts.insert(current.clone());
                if s.draft_key == current {
                    s.composer
                        .update(cx, |state, cx| state.set_value("", w, cx));
                }
                s.persist(cx);
            }
            if s.on_bot() && s.draft_key == current {
                s.refresh_bot();
                s.bot.scroll.scroll_to_bottom();
            }
        });
        if !sent && let Some(draft) = self.drafts.get_mut(&key) {
            draft.sending = false;
        }
    }

    // Queries bound to a dialog must not take over another tab when they return.
    fn bot_query(
        &mut self,
        method: &'static str,
        params: Value,
        done: impl FnOnce(&mut Self, Value, &mut Window, &mut Cx) + 'static,
    ) {
        let id = self.bot.id;
        let channel = self.bot.data.channel().to_owned();
        self.rpc(method, params, move |s, data, w, cx| {
            if s.on_bot() && s.bot.id == id && s.bot.data.channel() == channel && s.modal.is_none()
            {
                done(s, data, w, cx);
            }
        });
    }

    fn bot_change(&mut self, method: &'static str, extra: Value, notice: &'static str) {
        if !self.on_bot() || self.scope() != Scope::Owner || self.bot.changing {
            return;
        }
        let mut params = extra;
        params["workspaceId"] = json!(self.workspace);
        self.bot.refresh = Uuid::new_v4();
        self.bot.loading = false;
        let id = self.bot.id;
        self.bot.changing = self.request(method, params, move |s, reply, w, cx| {
            if s.bot.id != id {
                return;
            }
            s.bot.changing = false;
            if !s.on_bot() {
                return;
            }
            match checked(reply) {
                Ok(_) => {
                    s.success(notice);
                    if method == "bot.setup" && s.tab() == &Tab::WorkspaceSettings {
                        s.open_tab(Tab::Bot, w, cx);
                        return;
                    }
                }
                Err(error) => s.fail(error),
            }
            // Another client may already have set up, paused or removed it.
            s.refresh_bot();
        });
    }
}
