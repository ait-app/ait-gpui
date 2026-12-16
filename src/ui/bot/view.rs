use super::*;

impl Desktop {
    pub(in crate::ui) fn bot_view(&self, p: Palette, cx: &mut Cx) -> Div {
        if !self.bot_enabled() {
            return empty(
                p,
                "bot",
                "Workspace bot is hidden",
                "Enable the experimental workspace bot under Settings → About.",
            );
        }
        if !self.bot_supported() {
            return empty(
                p,
                "bot",
                "Workspace bot unavailable",
                "Connect to a host with workspace bot v2 support.",
            );
        }
        if let Some(error) = &self.bot.error {
            return empty(
                p,
                "circle-alert",
                "Could not load the workspace bot",
                error.clone(),
            )
            .child(button("retry-bot", tr("Reload"), cx, |s, _, _| {
                s.refresh_bot()
            }));
        }
        if !self.bot.loaded {
            return empty(p, "bot", "Loading workspace bot…", "");
        }
        let state = &self.bot.data;
        let owner = self.scope() == Scope::Owner;
        if state.channel().is_empty() {
            return empty(p,"bot",tr("Workspace bot"),
                if owner { "Set up a manager for this workspace. It can coordinate agents, track tickets and respond to events while you are away." }
                else { "The owner has not set up a bot for this workspace." })
                .when(self.view().is_some_and(|v|v.unsaved_bot_memory.is_some()),|s|s.child(button("recover-memory","Recover memory",cx,Self::unsaved_bot_memory)))
                .when(owner,|s|s.child(primary("setup-bot",tr("Set up bot"),cx,Self::configure_bot)));
        }
        let headline = self.model_description(&state.info["execution"]);
        let selector = if state.builtin() {
            "Workspace chat".into()
        } else {
            state
                .conversation()
                .map(|c| text(c, "peer"))
                .unwrap_or_else(|| "Conversations".into())
        };
        let header = row()
            .w_full()
            .flex_shrink_0()
            .px(px(12.))
            .py(px(8.))
            .gap(px(6.))
            .child(
                clickable("bot-chats", selector.clone(), cx, Self::choose_bot_chat)
                    .h(px(28.))
                    .px(px(6.))
                    .max_w(px(230.))
                    .gap(px(6.))
                    .hover(move |s| s.bg(p.hover))
                    .child(icon("messages-square", 15.))
                    .child(title(selector.clone()))
                    .child(icon("chevron-down", 12.)),
            )
            .child(muted(p, headline.clone()).flex_1())
            .when(self.supports("bot.ticket.list"), |s| {
                s.child(tool(
                    "bot-tickets",
                    "list-checks",
                    "Tickets",
                    cx,
                    Self::bot_tickets,
                ))
            })
            .when(self.supports("bot.notifications.list"), |s| {
                s.child(tool(
                    "bot-events",
                    "bell",
                    "Bot notifications",
                    cx,
                    Self::bot_notifications,
                ))
            })
            .child(tool(
                "bot-refresh",
                "refresh-cw",
                tr("Reload"),
                cx,
                |s, _, _| s.refresh_bot(),
            ))
            .child(tool(
                "bot-settings",
                "settings",
                "Bot settings",
                cx,
                Self::bot_settings,
            ));
        let mut page = col()
            .size_full()
            .overflow_hidden()
            .items_center()
            .child(header)
            .child(rule(p));
        if self.view().is_some_and(|v| v.unsaved_bot_memory.is_some()) {
            page = page.child(button(
                "recover-memory",
                "Recover unsaved memory",
                cx,
                Self::unsaved_bot_memory,
            ));
        }
        if !state.active() {
            let reason = if state.info["state"]["reason"] == "directory_missing" {
                "Paused because the workspace directory is missing."
            } else {
                "The bot is paused. Previous messages remain available."
            };
            page = page.child(
                row()
                    .w_full()
                    .px(px(16.))
                    .py(px(6.))
                    .gap(px(6.))
                    .bg(p.raised)
                    .child(icon("pause", 14.).text_color(p.orange))
                    .child(muted(p, reason).flex_1())
                    .when(owner, |s| {
                        s.child(button("bot-resume", tr("Resume"), cx, |s, _, _| {
                            s.bot_change("bot.resume", json!({}), "Bot resumed");
                        }))
                    }),
            );
        }
        page = if state.turns.is_empty() {
            let message = if self.bot.loading {
                tr("Loading conversation…")
            } else if self.can_message_bot() {
                "What should this bot manage?"
            } else {
                "No messages"
            };
            page.child(empty(p, "bot", message, ""))
        } else {
            page.child(
                col()
                    .id("bot-history")
                    .flex_1()
                    .w_full()
                    .items_center()
                    .py(px(12.))
                    .gap(px(8.))
                    .track_scroll(&self.bot.scroll)
                    .overflow_y_scroll()
                    .child(row().flex_shrink_0().when(state.first() > 1, |s| {
                        s.child(button("bot-earlier", "Earlier messages", cx, |s, w, cx| {
                            if !s.bot.loading {
                                s.load_bot_history(true, w, cx);
                            }
                        }))
                    }))
                    .children(state.turns.values().map(|v| self.bot_turn(v, p, cx))),
            )
        };
        if self.can_message_bot() {
            let sending = self.drafts.get(&self.draft_key).is_some_and(|d| d.sending);
            let count = self.composer.read(cx).value().len();
            let width = self.services.prefs.borrow().content_width;
            page.child(
                col()
                    .w_full()
                    .max_w(px(width))
                    .p(px(16.))
                    .flex_shrink_0()
                    .child(
                        col()
                            .p(px(10.))
                            .gap(px(6.))
                            .rounded(px(14.))
                            .border_1()
                            .border_color(p.edge)
                            .bg(p.bg)
                            .shadow_sm()
                            .child(
                                Textarea::new(&self.composer)
                                    .appearance(false)
                                    .bordered(false),
                            )
                            .child(
                                row()
                                    .gap(px(7.))
                                    .w_full()
                                    .child(
                                        clickable(
                                            "bot-pick-model",
                                            headline.clone(),
                                            cx,
                                            Self::configure_bot,
                                        )
                                        .h(px(26.))
                                        .min_w_0()
                                        .max_w(gpui::relative(0.48))
                                        .gap(px(4.))
                                        .px(px(5.))
                                        .hover(move |s| s.bg(p.hover))
                                        .child(icon("cpu", 14.).text_color(p.sub))
                                        .child(muted(p, headline))
                                        .child(icon("chevron-down", 12.).text_color(p.sub)),
                                    )
                                    .child(tool(
                                        "bot-pick-conversation",
                                        "messages-square",
                                        selector,
                                        cx,
                                        Self::choose_bot_chat,
                                    ))
                                    .child(spacer())
                                    .when(count > 12 * 1024, |s| {
                                        s.child(
                                            muted(p, format!("{count} / 16384 bytes"))
                                                .when(count > 16 * 1024, |s| {
                                                    s.text_color(p.danger)
                                                }),
                                        )
                                    })
                                    .child(primary(
                                        "bot-send",
                                        if sending {
                                            tr("Sending…")
                                        } else {
                                            tr("Send")
                                        },
                                        cx,
                                        |s, _, _| s.send_bot(),
                                    )),
                            ),
                    ),
            )
        } else if state.active() {
            page.child(muted(p, "Read-only conversation").p(px(16.)))
        } else {
            page
        }
    }

    fn bot_turn(&self, turn: &Value, p: Palette, cx: &mut Cx) -> Div {
        let id = text(turn, "id");
        let input = text(turn, "text");
        let answer = bot_reply(turn);
        let status = text(turn, "status");
        let when = timestamp(&text(turn, "createdAt"));
        let width = self.services.prefs.borrow().content_width;
        let wake = turn["wake"].is_object();
        let visible = !input.is_empty() && !wake;
        let mut body = col()
            .w_full()
            .max_w(px(width))
            .px(px(18.))
            .gap(px(8.))
            .flex_shrink_0()
            .when(visible, |s| {
                s.child(
                    row().justify_end().child(
                        div()
                            .max_w(gpui::relative(0.88))
                            .bg(p.sidebar)
                            .rounded(px(12.))
                            .px(px(13.))
                            .py(px(10.))
                            .child(self.workspace_markdown(
                                format!("bot-request-{id}"),
                                &input,
                                cx,
                            )),
                    ),
                )
            })
            .when(wake, |s| s.child(muted(p, "Workspace notification")))
            .when(!answer.is_empty(), |s| {
                s.child(self.workspace_markdown(format!("bot-reply-{id}"), &answer, cx))
            });
        if let Some(error) = turn["error"].as_str() {
            body = body.child(
                div()
                    .text_size(px(13.))
                    .text_color(p.danger)
                    .child(error.to_owned()),
            );
        }
        let caption = if status == "completed" {
            when
        } else {
            format!("{} · {when}", status.replace('_', " "))
        };
        let cancel = self.scope() == Scope::Owner && self.bot.data.active() && pending_turn(turn);
        let copy = if answer.is_empty() { input } else { answer };
        body.child(
            row()
                .gap(px(6.))
                .pb(px(5.))
                .child(
                    muted(p, caption)
                        .when(matches!(status.as_str(), "failed" | "uncertain"), |s| {
                            s.text_color(p.danger)
                        }),
                )
                .when(!copy.is_empty(), |s| {
                    s.child(
                        tool(
                            format!("bot-copy-{id}"),
                            "copy",
                            tr("Copy"),
                            cx,
                            move |s, _, cx| s.copy(copy.clone(), cx),
                        )
                        .size(px(22.)),
                    )
                })
                .when(cancel, |s| {
                    s.child(
                        tool(
                            format!("bot-cancel-{id}"),
                            "square",
                            tr("Cancel turn"),
                            cx,
                            move |s, w, cx| {
                                let id = id.clone();
                                s.confirm(
                                    "Cancel this turn?",
                                    "Any work already done will be kept.",
                                    tr("Cancel turn"),
                                    w,
                                    cx,
                                    move |s, _, _| {
                                        s.bot_change(
                                            "bot.turn.cancel",
                                            json!({"turnId":id}),
                                            "Cancellation requested",
                                        )
                                    },
                                );
                            },
                        )
                        .text_color(p.danger),
                    )
                }),
        )
    }
}
