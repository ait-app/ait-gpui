use super::*;

impl Harness {
    pub(super) fn verify_bot(&mut self) -> Result<()> {
        self.press(if cfg!(target_os = "macos") {
            "cmd-,"
        } else {
            "ctrl-,"
        })?;
        self.app.update_window(self.window, |_, w, cx| {
            w.scroll(
                "enter",
                gpui::ScrollDelta::Pixels(point(px(0.), px(-5000.))),
                cx,
            );
        })?;
        self.frame()?;
        self.frame()?;
        self.snapshot("about")?;
        self.click("experimental-bot")?;
        self.click("back")?;
        self.press(if cfg!(target_os = "macos") {
            "cmd-t"
        } else {
            "ctrl-t"
        })?;
        self.choose("Workspace bot")?;
        self.until("new bot setup", |s| {
            s.tab() == &Tab::Bot && s.bot.loaded && s.bot.data.info.is_null()
        })?;
        self.click("setup-bot")?;
        self.choose("Provider")?;
        self.choose("codex")?;
        self.snapshot("bot-config")?;
        self.choose("Tool access")?;
        self.choose("What the Bot can do")?;
        self.choose("Assistant")?;
        self.choose("Apply to setup")?;
        self.choose("Create bot")?;
        self.until("setup exposes the agent management scope", |s| {
            let expected = if s.feature("workspace-bot-manage-scope-v1") {
                "Only agents the Bot started"
            } else {
                "All agents"
            };
            s.modal.as_ref().is_some_and(|m| m.form_has(expected))
        })?;
        self.click("submit-dialog")?;
        self.until("built-in channel available", Desktop::can_message_bot)?;
        self.until(
            "bot setup used an attended mode and the advertised management scope",
            |s| {
                let permissions = &s.bot.data.info["permissions"];
                permissions["modes"]["codex"][0].is_string()
                    && permissions["modes"]["codex"][0] != "full-access"
                    && (permissions["manageScope"] == "bot")
                        == s.feature("workspace-bot-manage-scope-v1")
            },
        )?;
        self.input("bot hello")?;
        self.press("enter")?;
        self.until("offline bot answered", |s| {
            s.bot
                .data
                .turns
                .values()
                .any(|v| v["status"] == "completed" && bot_reply(v) == "Echo: bot hello")
        })?;
        self.input("A bot draft")?;
        self.snapshot("bot")?;
        self.click("bot-pick-model")?;
        self.until("model controls in bot composer", |s| {
            s.modal.as_ref().is_some_and(|m| m.picker_has("Model"))
        })?;
        self.press("escape")?;
        self.click("bot-pick-conversation")?;
        self.until("conversation controls in bot composer", |s| {
            s.modal
                .as_ref()
                .is_some_and(|m| m.picker_has("Workspace chat"))
        })?;
        self.press("escape")?;
        self.press("cmd-t")?;
        self.choose("Workspace settings")?;
        self.until(
            "workspace settings show local access without opening a conversation",
            |s| {
                s.tab() == &Tab::WorkspaceSettings
                    && s.bot.loaded
                    && s.bot.data.active()
                    && s.bot.data.selected.is_empty()
                    && s.bot.data.turns.is_empty()
                    && s.overview.workspace_shares.is_some()
                    && !s.can_message_bot()
            },
        )?;
        self.snapshot("workspace-settings")?;
        self.click("workspace-active-bot")?;
        self.click("submit-dialog")?;
        self.until("workspace switch pauses the bot", |s| {
            s.bot.data.info["state"]["kind"] == "paused"
        })?;
        self.click("workspace-active-bot")?;
        self.click("submit-dialog")?;
        self.until("workspace switch resumes the bot", |s| s.bot.data.active())?;
        self.click("workspace-open-bot")?;
        self.until(
            "workspace settings preserve the chat draft and history",
            |s| {
                s.can_message_bot()
                    && s.bot.data.turns.len() == 1
                    && s.drafts
                        .get(&s.draft_key)
                        .is_some_and(|d| d.text == "A bot draft")
            },
        )?;
        self.click("bot-settings")?;
        self.choose("Memory")?;
        self.until("edit bot memory", |s| s.modal.is_some())?;
        self.input("Local memory")?;
        // Concurrent owner edit between opening the form and clicking Save.
        self.update(|s, _, _| {
            s.rpc("bot.memory.get", json!({"workspaceId":s.workspace}), |s, info, _, _| {
                let update = json!({"workspaceId":s.workspace,"expected":info["revision"],"text":"Other edit"});
                s.rpc("bot.memory.update", update, |s, _, _, _| s.success("Concurrent edit"));
            })
        })?;
        self.until("concurrent bot edit", |s| {
            s.notice.as_ref().is_some_and(|n| n.0 == "Concurrent edit")
        })?;
        self.click("submit-dialog")?;
        self.until("recover local bot memory after conflict", |s| {
            s.modal
                .as_ref()
                .is_some_and(|m| m.reader_has("Local memory"))
                && s.unsaved()
        })?;
        self.snapshot("bot-conflict")?;
        self.click(("reader-option", 1usize))?;
        self.until("reload current bot memory", |s| s.modal.is_some())?;
        self.input(" and local memory")?;
        self.click("submit-dialog")?;
        self.until("saved bot memory", |s| {
            s.notice.as_ref().is_some_and(|n| n.0 == "Bot memory saved")
                && s.view().is_some_and(|v| v.unsaved_bot_memory.is_none())
        })?;
        self.click("bot-settings")?;
        self.choose("Tool access")?;
        self.snapshot("bot-access")?;
        if self
            .app
            .update(|cx| self.view.read(cx).feature("workspace-bot-manage-scope-v1"))
        {
            self.choose("Prompt and configure agents")?;
            self.choose("All agents")?;
            self.choose("Save permissions")?;
            self.until(
                "warn before allowing access to agents started manually",
                |s| {
                    s.modal
                        .as_ref()
                        .is_some_and(|m| m.form_has("This includes agents you started"))
                },
            )?;
            self.press("escape")?;
            self.click("bot-settings")?;
            self.choose("Tool access")?;
        }
        self.choose("What the Bot can do")?;
        self.choose("Manager")?;
        self.choose("Save permissions")?;
        self.until("scripts require explicit review", |s| {
            s.modal
                .as_ref()
                .is_some_and(|m| m.form_has("Commands can read host credentials"))
        })?;
        self.update(|s, _, _| {
            s.rpc(
                "bot.permissions.update",
                json!({"workspaceId":s.workspace,"permissions":{"groups":["observe"],"modes":{}}}),
                |s, _, _, _| s.success("Other owner changed permissions"),
            )
        })?;
        self.until("concurrent permission edit", |s| {
            s.notice
                .as_ref()
                .is_some_and(|n| n.0 == "Other owner changed permissions")
        })?;
        self.click("submit-dialog")?;
        self.until("stale permissions rejected without an overwrite", |s| {
            s.notice
                .as_ref()
                .is_some_and(|n| n.1 && n.0.contains("permissions changed"))
                && s.bot.data.info["permissions"]["groups"] == json!(["observe"])
        })?;
        self.click("bot-settings")?;
        self.choose("Tool access")?;
        self.choose("What the Bot can do")?;
        self.choose("Assistant")?;
        self.choose("Save permissions")?;
        self.click("submit-dialog")?;
        self.until("save and re-read bot permissions", |s| {
            let permissions = &s.bot.data.info["permissions"];
            s.notice
                .as_ref()
                .is_some_and(|n| n.0 == "Bot permissions saved")
                && permissions["modes"]["codex"][0].is_string()
                && (permissions["manageScope"] == "bot")
                    == s.feature("workspace-bot-manage-scope-v1")
        })?;
        self.click("bot-settings")?;
        self.choose("Channels")?;
        self.choose("Workspace chat")?;
        self.until("inspect workspace channel", |s| {
            s.modal
                .as_ref()
                .is_some_and(|m| m.reader_has(s.bot.data.channel()))
        })?;
        self.press("escape")?;
        self.click("bot-settings")?;
        self.choose("Channels")?;
        self.choose("Add channel")?;
        self.until("host offers negotiated pairing methods", |s| {
            s.modal
                .as_ref()
                .is_some_and(|m| m.picker_has("Pair · Telegram"))
        })?;
        self.snapshot("channel-types")?;
        self.choose("Pair · Telegram")?;
        self.choose("Direct messages")?;
        self.input("synthetic-placeholder")?;
        self.snapshot("pairing-form")?;
        self.press("escape")?;
        self.update(|s, w, cx| s.pairing_example(true, w, cx))?;
        self.until("late pairing reply left the dialog closed", |s| {
            s.modal.is_none()
        })?;
        self.update(|s, w, cx| s.pairing_example(false, w, cx))?;
        ensure!(self.update(|s, _, _| s.pairing().is_some())?);
        self.update(|s, w, cx| s.pairing_example_status("waiting", w, cx))?;
        self.snapshot("pairing-offline")?;
        self.click("cancel-pairing")?;
        self.until("canceled an offline pairing", |s| s.modal.is_none())?;
        for outcome in ["expire", "failed", "complete"] {
            self.update(|s, w, cx| {
                s.pairing_example(false, w, cx);
                s.pairing_example_status(outcome, w, cx)
            })?;
            self.until(
                &format!("pairing result {outcome} dismissed the code"),
                |s| s.modal.is_none(),
            )?;
        }
        self.verify_automation()?;
        let saved =
            self.update(|s, _, _| serde_json::to_string(&*s.services.prefs.borrow()).unwrap())?;
        ensure!(
            !saved.contains("offline-webhook-secret")
                && !saved.contains("offline-example")
                && !saved.contains("BEGIN PRIVATE KEY")
        );
        ensure!(!saved.contains("example_fixture") && !saved.contains("synthetic-placeholder"));
        eprintln!("✓ preferences omit pairing credentials and URLs");
        self.click("bot-tickets")?;
        self.until("ticket list", |s| s.modal.is_some())?;
        self.press("escape")?;
        self.click("bot-events")?;
        self.until("notification log", |s| s.modal.is_some())?;
        self.press("escape")?;
        self.click("bot-settings")?;
        self.choose("Pause bot")?;
        self.click("submit-dialog")?;
        self.until("paused bot keeps history", |s| {
            !s.can_message_bot() && !s.bot.data.active() && s.bot.data.turns.len() == 1
        })?;
        self.click("bot-settings")?;
        self.choose("Memory")?;
        self.until("read latest memory while paused", |s| {
            s.modal
                .as_ref()
                .is_some_and(|m| m.reader_has("Other edit") && m.reader_has("local memory"))
        })?;
        self.press("escape")?;
        self.click("bot-resume")?;
        self.until("resume bot and restore draft", |s| {
            s.can_message_bot() && s.drafts[&s.draft_key].text == "A bot draft"
        })?;
        self.click("bot-settings")?;
        self.choose("Reset context")?;
        self.click("submit-dialog")?;
        self.until("bot started a fresh context", |s| {
            s.bot
                .data
                .conversation()
                .is_some_and(|c| c["generation"] == 1)
        })?;
        self.click("bot-settings")?;
        self.choose("Remove bot")?;
        self.click("submit-dialog")?;
        self.until("bot removed", |s| {
            s.bot.data.info.is_null() && s.bot.data.turns.is_empty() && s.draft_key.is_empty()
        })?;
        self.press(if cfg!(target_os = "macos") {
            "cmd-w"
        } else {
            "ctrl-w"
        })?;
        self.until("window shortcuts still work after bot removal", |s| {
            s.tab() != &Tab::Bot
        })?;
        Ok(())
    }
}

impl Harness {
    fn verify_automation(&mut self) -> Result<()> {
        self.click("bot-settings")?;
        self.choose("Channels")?;
        self.choose("Add channel")?;
        self.choose("Webhook")?;
        self.until("webhook explains activation before creation", |s| {
            s.modal.as_ref().is_some_and(|m| m.form_has("only once"))
        })?;
        self.click("submit-dialog")?;
        self.until("offline webhook leaves the bot active", |s| {
            s.modal.is_none()
                && s.bot.data.active()
                && s.notice
                    .as_ref()
                    .is_some_and(|n| n.0.contains("Online service"))
        })?;
        self.update(|s, w, cx| s.webhook_example(true, w, cx))?;
        self.until("dismissed webhook ignores late secret", |s| {
            s.modal.is_none()
        })?;
        self.update(|s, w, cx| s.webhook_example(false, w, cx))?;
        self.until("synthetic webhook receipt", |s| s.webhook().is_some())?;
        self.snapshot("webhook")?;
        for (button, expected) in [
            (
                "copy-webhook-url",
                "https://service.example/events/offline-example",
            ),
            ("copy-webhook-secret", "offline-webhook-secret"),
        ] {
            self.click(button)?;
            ensure!(self.app.update(
                |cx| cx.read_from_clipboard().and_then(|i| i.text()).as_deref() == Some(expected)
            ));
        }
        self.click("webhook-done")?;
        self.until("discarded one-time receipt", |s| s.webhook().is_none())?;
        self.click("bot-settings")?;
        self.choose("Channels")?;
        self.choose("Add channel")?;
        self.choose("GitHub App")?;
        self.choose("App settings")?;
        self.input("Iv1.offline")?;
        self.click("submit-dialog")?;
        self.choose("Add repository")?;
        self.choose("workspace")?;
        self.input("example/fixture")?;
        self.press("tab")?;
        self.input("dev1, dev2")?;
        self.press("shift-tab")?;
        self.press("tab")?;
        self.snapshot("github-repository")?;
        self.click("submit-dialog")?;
        self.until("GitHub repository bound to project", |s| {
            s.modal
                .as_ref()
                .is_some_and(|m| m.picker_has("example/fixture"))
        })?;
        self.choose("Status language")?;
        self.snapshot("github-channel")?;
        self.choose("Review settings")?;
        self.app.update(|cx| {
            cx.write_to_clipboard(ClipboardItem::new_string(
                "-----BEGIN PRIVATE KEY-----\nZml4dHVyZQ==\n-----END PRIVATE KEY-----\n".into(),
            ))
        });
        self.choose("Paste private key")?;
        self.until(
            "GitHub approval names repository and senders, omits private key",
            |s| {
                s.modal.as_ref().is_some_and(|m| {
                    m.form_has("example/fixture")
                        && m.form_has("dev1, dev2")
                        && !m.form_has("BEGIN PRIVATE KEY")
                })
            },
        )?;
        self.snapshot("github-confirm")?;
        self.click("cancel-dialog")?;
        self.app
            .update(|cx| cx.write_to_clipboard(ClipboardItem::new_string(String::new())));
        self.until("canceled before any GitHub request", |s| s.modal.is_none())?;
        Ok(())
    }
}
