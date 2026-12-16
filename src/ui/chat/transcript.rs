use super::*;
use gpui::Div;

fn task_done(task: &Value) -> bool {
    task["completed"] == true || task["status"] == "completed"
}

// Keep line breaks in plain prompts. Let the Markdown parser handle
// lists, quoted passages, code, tables, links and equations.
fn prompt_text(body: &str) -> std::borrow::Cow<'_, str> {
    if !body.contains('\n')
        || body.contains(['*', '_', '~', '#', '>', '[', '`', '|', '$', '\\'])
        || body.lines().any(|line| {
            ["- ", "+ ", "    ", "\t"]
                .iter()
                .any(|p| line.starts_with(p))
                || line.as_bytes().first().is_some_and(u8::is_ascii_digit)
        })
    {
        std::borrow::Cow::Borrowed(body)
    } else {
        std::borrow::Cow::Owned(body.replace("\r\n", "\n").replace('\n', "\\\n"))
    }
}

fn item_info(item: &Entry) -> (&'static str, String) {
    let data = &item.item;
    let details = &data["detail"];
    match item.kind() {
        "reasoning" => ("brain", tr("Reasoning").into()),
        "compaction" => (
            "fold-vertical",
            format!("Context compaction · {}", text(data, "status")),
        ),
        "plugin" => ("blocks", text(data, "kind")),
        "voice" => ("mic", format!("Voice session · {}", text(data, "status"))),
        "todo" => (
            "list-checks",
            format!(
                "Tasks · {} of {}",
                array(data, "items").iter().filter(|a| task_done(a)).count(),
                array(data, "items").len()
            ),
        ),
        "tool_call" => match details["type"].as_str() {
            Some("shell") => ("terminal", label(&text(details, "command"), 130)),
            Some("read") => ("file-text", format!("Read {}", text(details, "filePath"))),
            Some("edit") => ("pencil", format!("Edit {}", text(details, "filePath"))),
            Some("write") => ("file-pen", format!("Write {}", text(details, "filePath"))),
            Some("search" | "grep") => ("search", format!("Search {}", text(details, "query"))),
            _ => ("wrench", text(data, "name")),
        },
        _ => ("info", label(item.body(), 125)),
    }
}

pub(super) fn item_body(item: &Entry) -> String {
    if item.is_message() {
        return item.message_text();
    }
    if !item.body().is_empty() {
        return item.body().to_owned();
    }
    let data = &item.item;
    if item.kind() == "todo" {
        return array(data, "items")
            .iter()
            .map(|task| {
                let state = if task_done(task) {
                    "✓"
                } else if task["status"] == "in_progress" {
                    "○"
                } else {
                    "·"
                };
                format!(
                    "{state} {}",
                    task["text"]
                        .as_str()
                        .or(task["content"].as_str())
                        .or(task["title"].as_str())
                        .unwrap_or_default()
                )
            })
            .collect::<Vec<_>>()
            .join("\n");
    }
    let d = &data["detail"];
    if d["type"] == "shell" {
        return format!(
            "$ {}\n{}\n{}",
            text(d, "command"),
            text(d, "output"),
            d["exitCode"]
                .as_i64()
                .map(|n| format!("Exit code {n}"))
                .unwrap_or_default()
        );
    }
    if let Some(content) = d["unifiedDiff"].as_str().or(d["content"].as_str()) {
        return content.into();
    }
    serde_json::to_string_pretty(if d.is_object() { d } else { data }).unwrap_or_default()
}

impl Desktop {
    fn message(&self, item: &Entry, i: usize, p: Palette, cx: &mut Cx) -> Div {
        let user = item.is_user();
        let key = format!(
            "{}-{}-{}",
            self.agent_id().unwrap_or_default(),
            item.start,
            item.kind()
        );
        let text = item.message_text();
        let size = self.services.prefs.borrow().font_size;
        let images = item.pictures();
        let mut block = col()
            .flex_shrink_0()
            .w_full()
            .max_w(px(self.services.prefs.borrow().content_width))
            .px(px(21.))
            .pt(px(13.))
            .gap(px(4.))
            .when(
                self.timeline
                    .highlighted
                    .is_some_and(|(seq, _)| item.contains(seq)),
                |s| s.bg(p.tinted).rounded(px(10.)),
            );
        if user {
            block = block.items_end();
        }
        let content = div()
            .id(("message-label", i))
            .when(!text.is_empty(), |s| {
                s.role(gpui::Role::Label).aria_label(format!(
                    "{} · {}",
                    if user { tr("You") } else { tr("Assistant") },
                    text
                ))
            })
            .min_w_0()
            .text_size(px(size))
            .line_height(px(size * 1.55))
            .when(user, |s| {
                s.max_w(gpui::relative(0.88))
                    .rounded(px(14.))
                    .px(px(15.))
                    .py(px(10.))
                    .bg(p.sidebar)
            })
            .when(!user, |s| s.w_full())
            .when_some(item.origin(), |s, origin| {
                s.child(muted(p, origin).text_color(p.accent).mb(px(3.)))
            })
            .when(!images.is_empty(), |s| {
                s.child(row().flex_wrap().gap(px(5.)).pb(px(3.)).children(
                    images.iter().enumerate().map(|(index, picture)| {
                        let target = picture.clone();
                        clickable(
                            format!("message-image-{i}-{index}"),
                            format!("Open {}", picture.name),
                            cx,
                            move |s, w, cx| s.preview_picture(&target, w, cx),
                        )
                        .h(px(27.))
                        .px(px(7.))
                        .gap(px(5.))
                        .border_1()
                        .border_color(p.edge)
                        .bg(p.bg)
                        .text_color(p.sub)
                        .hover(move |s| s.bg(p.hover).text_color(p.accent))
                        .child(icon("image", 14.))
                        .child(line(picture.name.clone()).text_size(px(12.)))
                    }),
                ))
            })
            .when(!text.is_empty(), |s| {
                if user {
                    s.child(self.workspace_markdown(key, &prompt_text(&text), cx))
                } else {
                    s.child(self.workspace_markdown(key, item.linked_text(&text), cx))
                }
            });
        let mut footer = row()
            .gap(px(6.))
            .h(px(23.))
            .text_size(px(11.))
            .text_color(p.faint)
            .child(line(timestamp(&item.time)))
            .child(
                tool(
                    ("copy", i),
                    "copy",
                    tr("Copy message"),
                    cx,
                    move |s, _, cx| s.copy(text.clone(), cx),
                )
                .size(px(22.))
                .text_color(p.faint),
            );
        if self.supports("agent.fork_context") && item.end > 0 && !self.timeline.epoch.is_empty() {
            let id = self.agent_id().unwrap_or_default().to_owned();
            let boundary = json!({"epoch": self.timeline.epoch, "seq": item.end});
            footer = footer.child(
                tool(
                    ("fork", i),
                    "git-fork",
                    tr("Fork from here"),
                    cx,
                    move |s, _, _| s.fork(&id, Some(&boundary)),
                )
                .size(px(22.))
                .text_color(p.faint),
            );
        }
        if user
            && let Some(msg) = item.item["messageId"].as_str().map(str::to_owned)
            && self.can_rewind()
        {
            footer = footer.child(
                tool(
                    ("rewind", i),
                    "undo-2",
                    tr("Rewind to this message"),
                    cx,
                    move |s, w, cx| s.rewind_options(&msg, w, cx),
                )
                .size(px(22.))
                .text_color(p.faint),
            );
        }
        block.child(content).child(footer)
    }

    fn event_line(&self, item: &Entry, i: usize, p: Palette, cx: &mut Cx) -> Div {
        let (symbol, name) = item_info(item);
        let key = format!("{}:{}", item.start, item.kind());
        let expanded = self.expanded.contains(&key);
        let error = item.item["status"] == "failed"
            || item.kind() == "error"
            || item.item["level"] == "error";
        let running = item.item["status"] == "running";
        let color = if error {
            p.danger
        } else if running {
            p.blue
        } else {
            p.sub
        };
        let header = clickable(("event", i), name.clone(), cx, move |s, _, _| {
            if !s.expanded.remove(&key) {
                s.expanded.insert(key.clone());
            }
        })
        .aria_expanded(expanded)
        .w_full()
        .h(px(28.))
        .px(px(5.))
        .gap(px(8.))
        .text_size(px(12.5))
        .text_color(color)
        .hover(move |s| s.bg(p.raised))
        .child(icon(symbol, 14.))
        .child(line(name).flex_1())
        .when(running, |s| s.child(dot(color)))
        .child(
            icon(
                if expanded {
                    "chevron-down"
                } else {
                    "chevron-right"
                },
                12.,
            )
            .text_color(p.faint),
        );
        col()
            .w_full()
            .max_w(px(self.services.prefs.borrow().content_width))
            .px(px(19.))
            .flex_shrink_0()
            .child(header)
            .when(expanded, |s| {
                let content = item_body(item);
                let display = if content.len() > 48_000 {
                    format!(
                        "{}\n\n… Copy to read the full output.",
                        content.chars().take(48_000).collect::<String>()
                    )
                } else {
                    content.clone()
                };
                s.child(
                    col()
                        .rounded(px(8.))
                        .bg(p.raised)
                        .p(px(11.))
                        .mb(px(6.))
                        .gap(px(5.))
                        .child(
                            row()
                                .child(muted(p, timestamp(&item.time)))
                                .child(spacer())
                                .child(
                                    tool(
                                        ("copy-detail", i),
                                        "copy",
                                        tr("Copy details"),
                                        cx,
                                        move |s, _, cx| s.copy(content.clone(), cx),
                                    )
                                    .size(px(21.)),
                                ),
                        )
                        .child(
                            div()
                                .id(("detail", i))
                                .role(gpui::Role::Label)
                                .aria_label(display.clone())
                                .max_h(px(360.))
                                .overflow_scroll()
                                .font_family(Theme::global(cx).mono_font_family.clone())
                                .text_color(p.sub)
                                .text_size(Theme::global(cx).mono_font_size)
                                .line_height(Theme::global(cx).mono_font_size * 1.5)
                                .child(display),
                        ),
                )
            })
    }

    fn transcript(&self, p: Palette, cx: &mut Cx) -> AnyElement {
        if self.timeline.entries.is_empty() && self.timeline.error.is_none() {
            let (name, desc) = if self.timeline.loading {
                (tr("Loading conversation…"), "")
            } else if self.agent().is_some_and(Agent::running) {
                (tr("Working…"), tr("Waiting for the first response."))
            } else {
                (
                    tr("Start the conversation"),
                    tr("Send a message to this agent."),
                )
            };
            return empty(p, "message-square", name, desc).into_any_element();
        }
        // Only create elements for the viewport and a small overdraw margin.
        // Keep the footer last when entries stream in or a page shrinks.
        self.sync_transcript_count();
        let rows = gpui::list(
            self.chat_scroll.clone(),
            cx.processor(move |s, i, _, cx| s.transcript_row(i, p, cx).into_any_element()),
        );
        div()
            .id("transcript")
            .w_full()
            .flex_1()
            .min_h(px(0.))
            .overflow_hidden()
            .child(rows.size_full())
            .into_any_element()
    }

    pub(super) fn sync_transcript_count(&self) {
        let existing = self.chat_scroll.item_count() - 2;
        let count = self.timeline.entries.len();
        if count != existing {
            let retained = existing.min(count);
            self.chat_scroll
                .splice(retained + 1..existing + 1, count - retained);
        }
    }

    pub(in crate::ui) fn prepend_transcript(&self, count: usize) {
        let top = self.chat_scroll.logical_scroll_top();
        // Splicing adjusts the scroll anchor for rows below the insertion.
        // When the header is visible, anchor to the first old message instead.
        self.chat_scroll.splice(1..1, count);
        if top.item_ix == 0 {
            self.chat_scroll.scroll_to(gpui::ListOffset {
                item_ix: count + 1,
                offset_in_item: px(0.),
            });
        }
    }

    fn transcript_row(&self, position: usize, p: Palette, cx: &mut Cx) -> Div {
        let wrapper = col().w_full().items_center().pb(px(3.));
        if position == 0 {
            return wrapper.pt(px(12.)).when(self.timeline.older, |s| {
                s.child(button(
                    "older",
                    if self.timeline.loading {
                        tr("Loading…")
                    } else {
                        tr("Load earlier messages")
                    },
                    cx,
                    |s, _, _| s.load_timeline(true),
                ))
            });
        }
        let i = position - 1;
        if let Some(item) = self.timeline.entries.get(i) {
            return wrapper.child(if item.is_message() {
                self.message(item, i, p, cx)
            } else {
                self.event_line(item, i, p, cx)
            });
        }
        let mut list = wrapper.pb(px(16.)).gap(px(3.));
        if let Some(error) = self
            .timeline
            .error
            .as_ref()
            .or_else(|| self.agent().and_then(|a| a.last_error.as_ref()))
        {
            list = list.child(
                row()
                    .w_full()
                    .max_w(px(self.services.prefs.borrow().content_width))
                    .gap(px(7.))
                    .px(px(21.))
                    .text_color(p.danger)
                    .child(icon("circle-alert", 14.))
                    .child(div().flex_1().text_size(px(13.)).child(error.clone()))
                    .child(tool(
                        "retry-history",
                        "refresh-cw",
                        tr("Refresh"),
                        cx,
                        |s, _, _| s.load_timeline(false),
                    )),
            );
        }
        if self.agent().is_some_and(Agent::running) {
            list = list.child(
                row()
                    .w_full()
                    .max_w(px(self.services.prefs.borrow().content_width))
                    .px(px(22.))
                    .pt(px(8.))
                    .gap(px(7.))
                    .child(dot(p.accent))
                    .child(muted(p, tr("Working…"))),
            );
        }
        list
    }

    fn new_conversation(&self, p: Palette, cx: &mut Cx) -> Div {
        let ws = self.workspace().unwrap();
        col()
            .w_full()
            .flex_1()
            .justify_center()
            .items_center()
            .gap(px(12.))
            .overflow_hidden()
            .child(brand(p, 68.))
            .child(
                title(tr("What can I help with?"))
                    .text_size(px(25.))
                    .line_height(px(34.)),
            )
            .child(
                clickable(
                    "new-target",
                    format!("{} · {}", tr("Workspace actions"), ws.title()),
                    cx,
                    |s, w, cx| {
                        let id = s.workspace.clone();
                        s.workspace_menu(&id, w, cx);
                    },
                )
                .max_w(gpui::relative(0.84))
                .px(px(8.))
                .h(px(30.))
                .gap(px(6.))
                .text_color(p.sub)
                .hover(move |s| s.bg(p.hover))
                .child(icon("folder", 14.))
                .child(line(ws.project_display_name.clone()))
                .when(!ws.branch().is_empty(), |s| {
                    s.child(icon("git-branch", 13.))
                        .child(line(ws.branch().to_owned()))
                })
                .child(icon("chevron-down", 12.)),
            )
            .when(
                self.drafts
                    .get(&self.draft_key)
                    .is_some_and(|d| !d.system_prompt.is_empty()),
                |s| {
                    s.child(
                        button(
                            "edit-instructions",
                            tr("Custom system prompt"),
                            cx,
                            Self::task_instructions,
                        )
                        .child(icon("pencil", 12.)),
                    )
                },
            )
    }

    fn controls(&self, small: bool, p: Palette, cx: &mut Cx) -> Div {
        let draft = self.drafts.get(&self.draft_key);
        let enabled = draft.is_some_and(|d| {
            !d.sending && (!d.text.trim().is_empty() || !d.attachments.is_empty())
        }) && self.connection.online()
            && self.speech.is_none();
        let running = self.agent().is_some_and(Agent::running);
        let current = self.current_selection();
        let provider = if current.provider.is_empty() {
            tr("Provider")
        } else {
            provider_label(&current.provider)
        };
        let model = current.model_info(&self.catalog);
        let model_name = model
            .and_then(|m| m["label"].as_str())
            .unwrap_or(&current.model);
        let model_label = if let Some(preset) = &current.preset {
            format!("{} · {model_name}", preset.name)
        } else if model_name.is_empty() {
            tr("Model").to_owned()
        } else {
            model_name.to_owned()
        };
        let (mode, danger) = self.mode_label(&current);
        let buttons = row()
            .w_full()
            .flex_shrink_0()
            .gap(px(2.))
            .text_size(px(12.))
            .text_color(p.sub)
            .child(tool(
                "attach",
                "paperclip",
                tr("Attach files or images"),
                cx,
                Self::attach_files,
            ))
            .child(tool(
                "agent-config",
                "sliders-horizontal",
                tr("Agent configuration"),
                cx,
                Self::pick_options,
            ))
            .when(self.agent().is_none(), |s| {
                s.child(
                    clickable("provider", provider.to_owned(), cx, Self::pick_provider)
                        .h(px(28.))
                        .px(px(5.))
                        .hover(move |s| s.bg(p.hover))
                        .child(line(provider.to_owned()).font_weight(FontWeight::MEDIUM)),
                )
            })
            .child(
                clickable("model", model_label.clone(), cx, Self::pick_model)
                    .h(px(28.))
                    .gap(px(4.))
                    .px(px(5.))
                    .max_w(px(205.))
                    .hover(move |s| s.bg(p.hover))
                    .child(line(model_label))
                    .child(icon("chevron-down", 11.)),
            )
            .when(!current.thinking.is_empty() && !small, |s| {
                s.child(
                    clickable(
                        "thinking",
                        format!("{} · {}", tr("Reasoning"), current.thinking),
                        cx,
                        Self::pick_thinking,
                    )
                    .h(px(28.))
                    .px(px(5.))
                    .hover(move |s| s.bg(p.hover))
                    .gap(px(5.))
                    .child(icon("brain", 13.))
                    .child(line(current.thinking)),
                )
            })
            .child(spacer())
            .when(self.show_voice_button(), |s| {
                s.child(tool(
                    "microphone",
                    "mic",
                    tr("Dictation and voice"),
                    cx,
                    Self::microphone,
                ))
            })
            .when(running, |s| {
                s.child(
                    clickable(
                        "busy-behavior",
                        self.services.prefs.borrow().active_turn.key(),
                        cx,
                        Self::pick_behavior,
                    )
                    .px(px(5.))
                    .h(px(28.))
                    .hover(move |s| s.bg(p.hover))
                    .child(line(self.services.prefs.borrow().active_turn.key())),
                )
                .child(tool("stop", "square", tr("Stop turn"), cx, Self::stop).text_color(p.danger))
            })
            .child(
                clickable("send", tr("Send"), cx, Self::submit)
                    .justify_center()
                    .flex_shrink_0()
                    .child(icon(
                        if draft.is_some_and(|d| d.sending) {
                            "ellipsis"
                        } else {
                            "arrow-up"
                        },
                        17.,
                    ))
                    .tooltip(|w, cx| {
                        gpui::component::tooltip::Tooltip::new(tr("Send")).build(w, cx)
                    })
                    .size(px(30.))
                    .rounded_full()
                    .bg(if enabled { p.green } else { p.hover })
                    .text_color(if enabled {
                        rgb(0xffffff).into()
                    } else {
                        p.faint
                    })
                    .hover(move |s| {
                        s.bg(if enabled {
                            p.green.opacity(0.88)
                        } else {
                            p.edge
                        })
                    }),
            );
        let footer = row()
            .w_full()
            .flex_shrink_0()
            .text_size(px(12.))
            .gap(px(5.))
            .text_color(p.sub)
            .child(
                clickable(
                    "mode",
                    format!("{} · {mode}", tr("Permission mode")),
                    cx,
                    Self::pick_mode,
                )
                .gap(px(5.))
                .h(px(24.))
                .px(px(5.))
                .hover(move |s| s.bg(p.hover))
                .when(danger, |s| s.text_color(p.danger))
                .child(icon(
                    if danger {
                        "shield-alert"
                    } else {
                        "shield-check"
                    },
                    13.,
                ))
                .child(line(mode))
                .child(icon("chevron-down", 11.)),
            )
            .when(self.command_query().is_some(), |s| {
                s.child(
                    tool(
                        "commands",
                        "slash",
                        tr("Commands and skills"),
                        cx,
                        Self::slash_commands,
                    )
                    .size(px(24.)),
                )
            })
            .when(
                self.agent().is_some() && self.supports("agent.side_question.history"),
                |s| {
                    s.child(
                        tool(
                            "btw",
                            "messages-square",
                            tr("Side questions"),
                            cx,
                            Self::side_history,
                        )
                        .size(px(24.)),
                    )
                },
            )
            .child(
                tool(
                    "agent-menu",
                    "ellipsis",
                    tr("Agent options"),
                    cx,
                    |s, w, cx| s.tab_menu(s.tab().clone(), w, cx),
                )
                .size(px(24.)),
            )
            .child(spacer())
            .when_some(self.context_summary(), |s, usage| s.child(muted(p, usage)))
            .when(self.tab().is_draft() && !small, |s| {
                s.child(muted(
                    p,
                    if self.services.prefs.borrow().submit_on_enter {
                        tr("Shift + Enter for a new line").into()
                    } else {
                        shortcut(tr("Mod+Enter to send"))
                    },
                ))
            });
        col()
            .w_full()
            .max_w(px(self.services.prefs.borrow().content_width))
            .px(px(16.))
            .pb(px(7.))
            .gap(px(5.))
            .flex_shrink_0()
            .child(
                col()
                    .id("input-box")
                    .when(
                        self.suggestion().is_some() || self.offers_completion(cx),
                        |s| {
                            s.capture_action(cx.listener(
                                |s, _: &gpui::component::input::IndentInline, w, cx| {
                                    if s.completion_key("tab", w, cx) || s.accept_suggestion(w, cx)
                                    {
                                        cx.stop_propagation();
                                        w.prevent_default();
                                    }
                                },
                            ))
                        },
                    )
                    .w_full()
                    .rounded(px(15.))
                    .border_1()
                    .border_color(p.edge)
                    .bg(p.bg)
                    .shadow_sm()
                    .p(px(9.))
                    .gap(px(5.))
                    .on_drop(cx.listener(Self::drop_files))
                    .when_some(self.suggestion(), |s, text| {
                        let caption = label(text.lines().next().unwrap_or_default(), 160);
                        s.child(
                            clickable("prompt-suggestion", caption.clone(), cx, |s, w, cx| {
                                s.accept_suggestion(w, cx);
                            })
                            .w_full()
                            .p(px(6.))
                            .gap(px(8.))
                            .bg(p.raised)
                            .hover(move |s| s.bg(p.hover))
                            .child(icon("sparkles", 14.).text_color(p.accent))
                            .child(muted(p, caption).flex_1())
                            .child(muted(p, "Tab").text_color(p.accent).flex_shrink_0()),
                        )
                    })
                    .children(self.speech_controls(p, cx))
                    .children(self.completion_menu(p, cx))
                    .children(self.attachment_strip(p, cx))
                    .child(self.composer_input(cx))
                    .child(buttons),
            )
            .child(footer)
    }

    fn task_progress(&self, p: Palette, cx: &mut Cx) -> Option<Div> {
        let tasks = &self.timeline.tasks;
        if tasks.is_empty() {
            return None;
        }
        let done = tasks.iter().filter(|task| task_done(task)).count();
        let current = tasks
            .iter()
            .find(|task| task["status"] == "in_progress")
            .or_else(|| tasks.iter().find(|task| !task_done(task)));
        let caption = current.map_or(tr("All tasks complete"), |item| {
            item["activeForm"]
                .as_str()
                .filter(|s| !s.is_empty())
                .or(item["text"].as_str())
                .unwrap_or_default()
        });
        let expanded = self.expanded.contains("task-list");
        let heading = clickable(
            "task-progress",
            format!("{} · {done}/{}", tr("Tasks"), tasks.len()),
            cx,
            |s, _, _| {
                if !s.expanded.remove("task-list") {
                    s.expanded.insert("task-list".to_owned());
                }
            },
        )
        .aria_expanded(expanded)
        .w_full()
        .h(px(31.))
        .px(px(8.))
        .gap(px(8.))
        .text_color(p.sub)
        .text_size(px(12.))
        .hover(move |s| s.bg(p.hover))
        .child(icon("list-checks", 15.).text_color(if current.is_none() {
            p.green
        } else {
            p.blue
        }))
        .child(line(format!("{done}/{}", tasks.len())).font_weight(FontWeight::MEDIUM))
        .child(line(label(caption, 110)).flex_1())
        .child(icon(
            if expanded {
                "chevron-down"
            } else {
                "chevron-right"
            },
            13.,
        ));
        Some(
            col()
                .flex_shrink_0()
                .w_full()
                .max_w(px(self.services.prefs.borrow().content_width))
                .px(px(16.))
                .pb(px(5.))
                .child(heading)
                .when(expanded, |s| {
                    let mut list = col()
                        .id("task-rows")
                        .max_h(px(130.))
                        .overflow_y_scroll()
                        .border_l_1()
                        .border_color(p.edge)
                        .pl(px(10.))
                        .ml(px(14.))
                        .text_size(px(12.))
                        .gap(px(6.))
                        .py(px(6.));
                    let mut previous = "";
                    for task in tasks {
                        let group = task["group"]["title"].as_str().unwrap_or_default();
                        if group != previous && !group.is_empty() {
                            list =
                                list.child(line(label(group, 100)).font_weight(FontWeight::MEDIUM));
                        }
                        previous = group;
                        let (name, tint) = if task_done(task) {
                            ("circle-check", p.green)
                        } else if task["status"] == "in_progress" {
                            ("circle-dot", p.blue)
                        } else {
                            ("circle", p.faint)
                        };
                        list = list.child(
                            row()
                                .gap(px(7.))
                                .flex_shrink_0()
                                .child(icon(name, 13.).text_color(tint))
                                .child(
                                    div()
                                        .flex_1()
                                        .text_color(if task_done(task) { p.sub } else { p.ink })
                                        .child(text(task, "text")),
                                ),
                        );
                    }
                    s.child(list)
                }),
        )
    }

    fn context_summary(&self) -> Option<String> {
        let usage = &self.agent()?.last_usage;
        if let (Some(used), Some(total)) = (
            usage["contextWindowUsedTokens"].as_u64(),
            usage["contextWindowMaxTokens"].as_u64(),
        ) && total > 0
        {
            return Some(format!("{}% context", used.saturating_mul(100) / total));
        }
        usage["outputTokens"]
            .as_u64()
            .map(|tokens| format!("{tokens} output tokens"))
    }

    pub(in crate::ui) fn chat_view(&self, window: &mut Window, cx: &mut Cx) -> AnyElement {
        let p = Palette::new(cx);
        let new = self.tab().is_draft();
        let remaining = self.layout(window).center;
        let footer_space = (f32::from(window.viewport_size().height) - 500.).clamp(12., 170.);
        col()
            .relative()
            .flex_1()
            .items_center()
            .w_full()
            .overflow_hidden()
            .when(new, |s| s.child(self.new_conversation(p, cx)))
            .when(!new, |s| s.child(self.transcript(p, cx)))
            .when(!new && !self.following(), |s| {
                s.child(
                    tool(
                        "bottom",
                        "arrow-down",
                        tr("Latest message"),
                        cx,
                        |s, _, _| s.chat_scroll.set_follow_mode(gpui::FollowMode::Tail),
                    )
                    .bg(p.raised)
                    .border_1()
                    .border_color(p.edge)
                    .rounded_full()
                    .mb(px(5.)),
                )
            })
            .children(self.task_progress(p, cx))
            .when_some(
                self.agent()
                    .filter(|a| a.writable())
                    .and_then(|a| self.permission_view(a, p, cx)),
                |s, permissions| {
                    s.child(
                        col()
                            .w_full()
                            .max_w(px(self.services.prefs.borrow().content_width))
                            .px(px(16.))
                            .mb(px(7.))
                            .child(permissions),
                    )
                },
            )
            .when(self.agent().is_none_or(Agent::writable), |s| {
                s.child(self.controls(remaining < 545., p, cx))
            })
            .when_some(self.agent().filter(|a| !a.writable()), |s, agent| {
                let actions = self.child_actions(agent);
                s.child(
                    row()
                        .p(px(12.))
                        .gap(px(8.))
                        .child(muted(p, tr("Read-only session")))
                        .when(!actions.is_empty(), |s| {
                            let id = agent.id.clone();
                            s.child(button(
                                "child-controls",
                                tr("Subagent controls"),
                                cx,
                                move |s, w, cx| {
                                    if let Some(agent) = s.dir.agents.rows.get(&id) {
                                        let actions = s.child_actions(agent);
                                        s.picker(agent.name(), actions, w, cx);
                                    }
                                },
                            ))
                        }),
                )
            })
            .when(new, |s| s.child(div().flex_1().max_h(px(footer_space))))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn task_labels_use_canonical_text_and_completion_flags() {
        let todo = Entry::projected(&json!({"item":{"type":"todo","items":[
            {"text":"First","completed":true},
            {"text":"Second","completed":false,"status":"in_progress"},
            {"text":"Third","completed":false}
        ]}}));
        assert_eq!(item_info(&todo).1, "Tasks · 1 of 3");
        assert_eq!(item_body(&todo), "✓ First\n○ Second\n· Third");
    }
}
