use super::*;
use std::ops::Range;
use uuid::Uuid;

#[derive(PartialEq, Debug, Clone)]
enum Trigger {
    File,
    Command,
}

#[derive(PartialEq, Debug, Clone)]
struct Word {
    range: Range<usize>,
    trigger: Trigger,
    query: String,
}

fn word(text: &str, cursor: usize) -> Option<Word> {
    let before = text.get(..cursor)?;
    let (start, trigger) = if before.starts_with('/') {
        (0, Trigger::Command)
    } else {
        let start = before.rfind('@')?;
        if start > 0 && !before[..start].ends_with(char::is_whitespace) {
            return None;
        }
        (start, Trigger::File)
    };
    let query = &before[start + 1..];
    if query.len() > 512
        || query.contains(['"', '\'', '@'])
        || query.chars().any(char::is_whitespace)
    {
        return None;
    }
    if trigger == Trigger::Command && query.contains('/') {
        return None;
    }
    Some(Word {
        range: start..cursor,
        trigger,
        query: query.into(),
    })
}

struct Suggestion {
    title: String,
    detail: String,
    replacement: String,
    shortcut: bool,
    icon: &'static str,
}
pub(in crate::ui) struct Completion {
    id: Uuid,
    word: Word,
    choices: Vec<Suggestion>,
    current: usize,
    scroll: ScrollHandle,
}

fn quote_path(path: &str) -> String {
    format!("\"{}\"", path.replace('"', "\\\""))
}

fn suggestions(word: &Word, data: &Value, cwd: &str) -> Vec<Suggestion> {
    match word.trigger {
        Trigger::File => suggested_paths(data, cwd)
            .map(|(path, dir)| Suggestion {
                title: filename(&path).to_owned(),
                replacement: quote_path(&path),
                shortcut: false,
                icon: if dir { "folder" } else { "file" },
                detail: path,
            })
            .collect(),
        Trigger::Command => {
            let query = word.query.to_lowercase();
            visible_commands(data)
                .into_iter()
                .filter_map(|c| {
                    let name = c["name"].as_str()?.trim_start_matches('/');
                    if name.is_empty() || !name.to_lowercase().contains(&query) {
                        return None;
                    }
                    Some(Suggestion {
                        title: format!("/{name}"),
                        detail: text(c, "description"),
                        icon: if c["kind"] == "skill" {
                            "sparkles"
                        } else {
                            "command"
                        },
                        replacement: format!("/{name} "),
                        shortcut: false,
                    })
                })
                .take(60)
                .collect()
        }
    }
}

impl Desktop {
    pub(super) fn command_query(&self) -> Option<Value> {
        if !self.supports("agent.commands.list.v2") {
            return None;
        }
        if let Some(agent) = self.agent_id() {
            Some(json!({"agentId":agent}))
        } else if self.scope().host_access()
            && self.tab().is_draft()
            && !self.selection.provider.is_empty()
        {
            Some(json!({"agentId":"draft","draftConfig":self.selection.config(self.cwd())}))
        } else {
            None
        }
    }

    fn current_word(&self, cx: &Cx) -> Option<Word> {
        let state = self.composer.read(cx);
        if self.modal.is_some()
            || self.page != Page::Workspace
            || !state.selected_range().is_empty()
            || !matches!(self.tab(), Tab::Agent(_) | Tab::New | Tab::Draft(_))
        {
            return None;
        }
        word(&state.value(), state.cursor())
    }

    pub(super) fn update_completion(&mut self, window: &mut Window, cx: &mut Cx) {
        self.completion = None;
        let Some(word) = self.current_word(cx) else {
            return;
        };
        let cwd = self.cwd().to_owned();
        let (method, params) = match word.trigger {
            Trigger::File if self.supports("directory.suggestions") => (
                "directory.suggestions",
                file_query(&cwd, &word.query, true, 30),
            ),
            Trigger::Command => {
                let Some(query) = self.command_query() else {
                    return;
                };
                ("agent.commands.list.v2", query)
            }
            _ => return,
        };
        let id = Uuid::new_v4();
        self.completion = Some(Completion {
            id,
            word,
            choices: Vec::new(),
            current: 0,
            scroll: ScrollHandle::new(),
        });
        cx.spawn_in(window, async move |view, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(140))
                .await;
            let _ = view.update(cx, |s, cx| {
                if !s
                    .completion
                    .as_ref()
                    .is_some_and(|c| c.id == id && Some(&c.word) == s.current_word(cx).as_ref())
                {
                    return;
                }
                s.request(method, params, move |s, reply, _, cx| {
                    let Some(mut c) = s.completion.take() else {
                        return;
                    };
                    if c.id != id {
                        s.completion = Some(c);
                        return;
                    }
                    if let Ok(data) = checked(reply) {
                        if c.word.trigger == Trigger::Command
                            && c.word.range.end == s.composer.read(cx).value().len()
                        {
                            for (kind, name) in s.client_commands(&data, &c.word.query) {
                                c.choices.push(Suggestion {
                                    title: format!("/{name}"),
                                    icon: "command",
                                    replacement: format!("/{name} "),
                                    detail: kind.description().into(),
                                    shortcut: true,
                                });
                            }
                        }
                        c.choices.extend(suggestions(&c.word, &data, &cwd));
                    }
                    if !c.choices.is_empty() {
                        s.completion = Some(c);
                    }
                    cx.notify();
                });
            });
        })
        .detach();
    }

    #[cfg(all(unix, feature = "ui-smoke"))]
    pub(in crate::ui) fn has_candidates(&self) -> bool {
        self.completion
            .as_ref()
            .is_some_and(|s| !s.choices.is_empty())
    }
    pub(in crate::ui) fn offers_completion(&self, cx: &Cx) -> bool {
        self.completion.as_ref().is_some_and(|c| {
            !c.choices.is_empty() && Some(&c.word) == self.current_word(cx).as_ref()
        })
    }
    pub(in crate::ui) fn completion_key(&mut self, key: &str, w: &mut Window, cx: &mut Cx) -> bool {
        if !self.offers_completion(cx) {
            return false;
        }
        let Some(c) = self.completion.as_mut() else {
            return false;
        };
        let count = c.choices.len();
        match key {
            "escape" => self.completion = None,
            "up" | "down" => {
                c.current = (c.current + if key == "up" { count - 1 } else { 1 }) % count;
                c.scroll.scroll_to_item(c.current);
            }
            "enter" if c.choices[c.current].shortcut => {
                self.apply_completion(w, cx);
                self.submit(w, cx);
            }
            "tab" | "enter" => self.apply_completion(w, cx),
            _ => return false,
        }
        cx.notify();
        true
    }

    fn apply_completion(&mut self, w: &mut Window, cx: &mut Cx) {
        let Some(c) = self.completion.take() else {
            return;
        };
        if self.current_word(cx).as_ref() != Some(&c.word) {
            return;
        }
        let Some(item) = c.choices.get(c.current) else {
            return;
        };
        let input = self.composer.clone();
        input.update(cx, |state, cx| {
            state.set_selected_range(c.word.range, cx);
            state.replace(item.replacement.clone(), w, cx);
            state.focus(w, cx);
        });
        self.composer_event(&input, &InputEvent::Change, w, cx);
    }
    pub(super) fn completion_menu(&self, p: Palette, cx: &mut Cx) -> Option<AnyElement> {
        let complete = self
            .completion
            .as_ref()
            .filter(|_| self.offers_completion(cx))?;
        let id = complete.id;
        Some(
            col()
                .id("completion-menu")
                .max_h(px(118.))
                .overflow_y_scroll()
                .track_scroll(&complete.scroll)
                .children(complete.choices.iter().enumerate().map(|(i, choice)| {
                    clickable(
                        ("completion", i),
                        choice.title.clone(),
                        cx,
                        move |s, w, cx| {
                            if let Some(c) = s.completion.as_mut().filter(|c| c.id == id) {
                                c.current = i;
                                s.apply_completion(w, cx);
                            }
                        },
                    )
                    .gap(px(7.))
                    .px(px(8.))
                    .h(px(29.))
                    .flex_shrink_0()
                    .when(complete.current == i, |s| s.bg(p.tinted))
                    .hover(move |s| s.bg(p.hover))
                    .child(icon(choice.icon, 13.).text_color(p.sub))
                    .child(
                        line(choice.title.clone())
                            .max_w(px(200.))
                            .font_weight(FontWeight::MEDIUM),
                    )
                    .child(muted(p, choice.detail.clone()).flex_1())
                    .when(complete.current == i, |s| {
                        s.child(muted(p, "Tab").text_color(p.accent))
                    })
                }))
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn file_mentions_follow_utf8_cursor_and_preserve_spaces() {
        let text = "🚀 Review @src after";
        let pos = text.find(" after").unwrap();
        let matched = word(text, pos).unwrap();
        assert_eq!(matched.query, "src");
        assert_eq!(&text[matched.range], "@src");
        assert!(word("me@domain", 9).is_none());
        assert!(word(text, 1).is_none());
        assert!(word("already @done ", 14).is_none());
        assert_eq!(quote_path("a \"quote\""), "\"a \\\"quote\\\"\"");
    }
    #[test]
    fn slash_completion_honors_provider_visibility() {
        let active = word("/bu", 3).unwrap();
        let data = json!({"commands":[{"name":"build"},{"name":"bug","menuVisible":false},{"name":"review"}]});
        let items = suggestions(&active, &data, "");
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].replacement, "/build ");
        assert!(word("/build ", 7).is_none());
    }
}
