use super::*;
use gpui::Focusable;
mod branches;
mod github;
mod search;
use github::CloneStatus;
use search::{LiveSearch, Lookup};

pub(super) struct Field {
    label: String,
    placeholder: String,
    value: String,
    secret: bool,
    multiline: bool,
}

impl Field {
    pub fn new(label: &str, placeholder: &str) -> Self {
        Self {
            label: label.into(),
            placeholder: placeholder.into(),
            value: String::new(),
            secret: false,
            multiline: false,
        }
    }
    pub fn value(mut self, value: impl Into<String>) -> Self {
        self.value = value.into();
        self
    }
    pub fn multiline(mut self) -> Self {
        self.multiline = true;
        self
    }
    pub fn secret(mut self) -> Self {
        self.secret = true;
        self
    }
}

enum FormInput {
    Single(Entity<InputState>),
    Multiple(Entity<TextareaState>),
}
impl FormInput {
    fn focus(&self, window: &mut Window, cx: &mut Cx) {
        match self {
            Self::Single(input) => input.update(cx, |s, cx| {
                s.focus(window, cx);
                s.select_all(window, cx);
            }),
            Self::Multiple(input) => input.update(cx, |s, cx| s.focus(window, cx)),
        }
    }
    fn value(&self, cx: &Cx) -> String {
        match self {
            Self::Single(input) => input.read(cx).value().to_string(),
            Self::Multiple(input) => input.read(cx).value().to_string(),
        }
    }
    fn element(&self) -> AnyElement {
        match self {
            Self::Single(input) => Input::new(input).into_any_element(),
            Self::Multiple(input) => Textarea::new(input).into_any_element(),
        }
    }
}

#[derive(Clone)]
pub(super) struct Choice {
    icon: &'static str,
    title: String,
    detail: String,
    action: ActionFn,
    selected: bool,
    danger: bool,
}
impl Choice {
    pub fn new(
        icon: &'static str,
        title: impl Into<String>,
        detail: impl Into<String>,
        action: impl Fn(&mut Desktop, &mut Window, &mut Cx) + 'static,
    ) -> Self {
        Self {
            icon,
            title: title.into(),
            detail: detail.into(),
            action: Rc::new(action),
            selected: false,
            danger: false,
        }
    }
    pub fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }
    pub fn danger(mut self) -> Self {
        self.danger = true;
        self
    }
}

type FormAction = Rc<dyn Fn(&mut Desktop, &[String], &mut Window, &mut Cx) -> Result<(), String>>;

enum Contents {
    KeyCapture(gpui::Subscription),
    Progress(uuid::Uuid, String),
    Clone(CloneStatus),
    Pairing(Box<bot::Pairing>),
    Webhook(Box<bot::WebhookReceipt>),
    Image(std::sync::Arc<gpui::Image>),
    Reader {
        body: String,
        actions: Vec<Choice>,
    },
    Picker {
        query: Entity<InputState>,
        choices: Vec<Choice>,
        index: usize,
        scroll: ScrollHandle,
        live: Option<LiveSearch>,
    },
    Form {
        body: String,
        submit: String,
        fields: Vec<(String, FormInput)>,
        action: FormAction,
        danger: bool,
    },
}
pub(super) struct Modal {
    title: String,
    contents: Contents,
    error: Option<String>,
}

#[cfg(all(unix, feature = "ui-smoke"))]
impl Modal {
    pub(super) fn has_image(&self) -> bool {
        matches!(&self.contents, Contents::Image(_))
    }
    pub(super) fn picker_has(&self, query: &str) -> bool {
        matches!(&self.contents, Contents::Picker {choices,..} if choices.iter().any(|item|item.title.contains(query)))
    }
    pub(super) fn form_has(&self, query: &str) -> bool {
        matches!(&self.contents, Contents::Form { body, .. } if body.contains(query))
    }
    pub(super) fn reader_has(&self, query: &str) -> bool {
        matches!(&self.contents, Contents::Reader { body, .. } if body.contains(query))
    }
}

fn filtered<'a>(choices: &'a [Choice], query: &str, live: &Option<LiveSearch>) -> Vec<&'a Choice> {
    if live.is_some() || query.trim().is_empty() {
        return choices.iter().collect();
    }
    let search = query.trim().to_lowercase();
    // An explicit title should win over the same text in a detail. For
    // example, the system language row also names the active locale.
    let mut exact = vec![];
    let mut partial = vec![];
    let mut details = vec![];
    for choice in choices {
        let title = choice.title.to_lowercase();
        if title == search {
            exact.push(choice);
        } else if title.contains(&search) {
            partial.push(choice);
        } else if choice.detail.to_lowercase().contains(&search) {
            details.push(choice);
        }
    }
    exact.append(&mut partial);
    exact.append(&mut details);
    exact
}

impl Desktop {
    pub(super) fn capture_key(
        &mut self,
        label: &str,
        w: &mut Window,
        cx: &mut Cx,
        assign: impl Fn(&mut Desktop, gpui::Keystroke, &mut Window, &mut Cx) -> Result<(), String>
        + 'static,
    ) {
        let view = cx.weak_entity();
        let handle = w.window_handle();
        self.focus.focus(w, cx);
        // The modal owns the interceptor. Dismissing, replacing or dropping it
        // immediately restores normal shortcuts, including text input.
        let listener = cx.intercept_keystrokes(move |event, w, cx| {
            if w.window_handle() != handle {
                return;
            }
            let _ = view.update(cx, |s, cx| {
                if !matches!(
                    s.modal.as_ref().map(|m| &m.contents),
                    Some(Contents::KeyCapture(_))
                ) {
                    return;
                }
                if event.keystroke.key == "escape" {
                    s.dismiss(w, cx);
                } else if let Err(message) = assign(s, event.keystroke.clone(), w, cx)
                    && let Some(dialog) = s.modal.as_mut()
                {
                    dialog.error = Some(message);
                }
                cx.notify();
                cx.stop_propagation();
                w.prevent_default();
            });
        });
        self.modal = Some(Modal {
            title: label.to_string(),
            contents: Contents::KeyCapture(listener),
            error: None,
        });
        cx.notify();
    }

    pub(super) fn progress(
        &mut self,
        title: String,
        message: impl Into<String>,
        window: &mut Window,
        cx: &mut Cx,
    ) -> uuid::Uuid {
        let id = uuid::Uuid::new_v4();
        self.focus.focus(window, cx);
        self.modal = Some(Modal {
            title,
            contents: Contents::Progress(id, message.into()),
            error: None,
        });
        cx.notify();
        id
    }

    pub(super) fn in_progress(&self, id: uuid::Uuid) -> bool {
        matches!(self.modal.as_ref().map(|m| &m.contents),
            Some(Contents::Progress(pending, _)) if id == *pending)
    }

    pub(super) fn finish_image(
        &mut self,
        id: uuid::Uuid,
        result: Result<std::sync::Arc<gpui::Image>, String>,
        window: &mut Window,
        cx: &mut Cx,
    ) {
        if !self.in_progress(id) {
            return;
        }
        match result {
            Ok(image) => {
                if let Some(modal) = &mut self.modal {
                    modal.contents = Contents::Image(image);
                }
            }
            Err(reason) => {
                self.dismiss(window, cx);
                self.fail(reason);
            }
        }
        cx.notify();
    }

    pub(super) fn reader(
        &mut self,
        title: impl Into<String>,
        body: impl Into<String>,
        actions: Vec<Choice>,
        window: &mut Window,
        cx: &mut Cx,
    ) {
        self.focus.focus(window, cx);
        self.modal = Some(Modal {
            title: title.into(),
            contents: Contents::Reader {
                body: body.into(),
                actions,
            },
            error: None,
        });
        cx.notify();
    }

    pub(super) fn picker(
        &mut self,
        title: impl Into<String>,
        choices: Vec<Choice>,
        window: &mut Window,
        cx: &mut Cx,
    ) {
        self.begin_picker(title.into(), choices, None, window, cx);
    }
    fn begin_picker(
        &mut self,
        title: String,
        choices: Vec<Choice>,
        remote: Option<(Lookup, &str)>,
        window: &mut Window,
        cx: &mut Cx,
    ) {
        let (placeholder, initial) = remote
            .as_ref()
            .map_or((tr("Type to filter…"), ""), |(kind, seed)| {
                (kind.placeholder(), *seed)
            });
        let query = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(placeholder)
                .default_value(initial.to_owned())
        });
        cx.subscribe_in(&query, window, |this, _, event, window, cx| {
            if let Some(Modal {
                contents: Contents::Picker { index, scroll, .. },
                ..
            }) = this.modal.as_mut()
            {
                match event {
                    InputEvent::Change => {
                        *index = 0;
                        scroll.scroll_to_item(0);
                        this.update_search(window, cx);
                        cx.notify();
                    }
                    InputEvent::PressEnter { .. } => this.accept_modal(window, cx),
                    _ => {}
                }
            }
        })
        .detach();
        query.update(cx, |state, cx| {
            let end = gpui::component::input::Position::new(0, initial.chars().count() as u32);
            state.set_cursor_position(end, window, cx);
        });
        self.modal = Some(Modal {
            title,
            contents: Contents::Picker {
                query,
                choices,
                index: 0,
                scroll: ScrollHandle::new(),
                live: remote.map(|(kind, _)| LiveSearch::new(kind)),
            },
            error: None,
        });
        self.update_search(window, cx);
        cx.notify();
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn form(
        &mut self,
        title: impl Into<String>,
        body: impl Into<String>,
        submit: &str,
        fields: Vec<Field>,
        window: &mut Window,
        cx: &mut Cx,
        action: impl Fn(&mut Self, &[String], &mut Window, &mut Cx) -> Result<(), String> + 'static,
    ) {
        let fields = fields
            .into_iter()
            .map(|f| {
                if f.multiline && !f.secret {
                    let input = cx.new(|cx| {
                        TextareaState::new(window, cx)
                            .auto_grow(3, 8)
                            .placeholder(f.placeholder)
                            .default_value(f.value)
                            .submit_on_enter(false)
                    });
                    cx.subscribe_in(&input, window, |this, _, event, window, cx| {
                        if matches!(
                            event,
                            InputEvent::PressEnter {
                                secondary: true,
                                ..
                            }
                        ) {
                            this.accept_modal(window, cx);
                        }
                    })
                    .detach();
                    return (f.label, FormInput::Multiple(input));
                }
                let input = cx.new(|cx| {
                    InputState::new(window, cx)
                        .placeholder(f.placeholder)
                        .default_value(f.value)
                        .masked(f.secret)
                });
                cx.subscribe_in(&input, window, |this, _, event, window, cx| {
                    if matches!(event, InputEvent::PressEnter { .. }) {
                        this.accept_modal(window, cx);
                    }
                })
                .detach();
                (f.label, FormInput::Single(input))
            })
            .collect::<Vec<_>>();
        if let Some((_, input)) = fields.first() {
            input.focus(window, cx);
        } else {
            self.focus.focus(window, cx);
        }
        self.modal = Some(Modal {
            title: title.into(),
            contents: Contents::Form {
                body: body.into(),
                submit: submit.into(),
                fields,
                action: Rc::new(action),
                danger: false,
            },
            error: None,
        });
        cx.notify();
    }

    pub(super) fn confirm(
        &mut self,
        title: impl Into<String>,
        description: impl Into<String>,
        submit: &str,
        window: &mut Window,
        cx: &mut Cx,
        action: impl Fn(&mut Self, &mut Window, &mut Cx) + 'static,
    ) {
        self.form(
            title,
            description,
            submit,
            vec![],
            window,
            cx,
            move |view, _, window, cx| {
                action(view, window, cx);
                Ok(())
            },
        );
        if let Some(Modal {
            contents: Contents::Form { danger, .. },
            ..
        }) = &mut self.modal
        {
            *danger = true;
        }
    }

    pub(super) fn dismiss(&mut self, window: &mut Window, cx: &mut Cx) {
        self.cancel_pairing();
        self.modal = None;
        self.checking_exit = None;
        self.focus_active_tab(window, cx);
    }

    pub(super) fn focus_active_tab(&mut self, window: &mut Window, cx: &mut Cx) {
        if self.focus_mode == Some(Pane::Split) && self.split_id().is_some() {
            self.lower_terminal.focus.focus(window, cx);
            cx.notify();
            return;
        }
        match (self.page, self.tab()) {
            (Page::Workspace, Tab::New | Tab::Draft(_) | Tab::Agent(_))
                if self.workspace().is_some() =>
            {
                self.focus_composer(window, cx)
            }
            (Page::Workspace, Tab::Bot) if self.can_message_bot() => {
                self.focus_composer(window, cx)
            }
            (Page::Workspace, Tab::Terminal(_)) => self.terminal.focus.focus(window, cx),
            (Page::Workspace, Tab::File(_) | Tab::Note) => self.focus_document(window, cx),
            (Page::Workspace, Tab::Browser(_)) => self.focus_address(window, cx),
            _ => self.focus.focus(window, cx),
        }
        cx.notify();
    }

    pub(super) fn move_form_focus(&self, backwards: bool, w: &mut Window, cx: &mut Cx) -> bool {
        let Some(Contents::Form { fields, .. }) = self.modal.as_ref().map(|m| &m.contents) else {
            return false;
        };
        if fields.len() < 2 {
            return false;
        }
        let Some(index) = fields.iter().position(|(_, input)| match input {
            FormInput::Single(e) => e.read(cx).focus_handle(cx).is_focused(w),
            FormInput::Multiple(e) => e.read(cx).focus_handle(cx).is_focused(w),
        }) else {
            return false;
        };
        let next = if backwards {
            index + fields.len() - 1
        } else {
            index + 1
        };
        fields[next % fields.len()].1.focus(w, cx);
        true
    }

    pub(super) fn move_modal(&mut self, up: bool, cx: &mut Cx) -> bool {
        let Some(Modal {
            contents:
                Contents::Picker {
                    index,
                    scroll,
                    choices,
                    query,
                    live,
                },
            ..
        }) = self.modal.as_mut()
        else {
            return false;
        };
        let count = filtered(choices, &query.read(cx).value(), live).len();
        if count > 0 {
            *index = if up {
                (*index + count - 1) % count
            } else {
                (*index + 1) % count
            };
            scroll.scroll_to_item(*index);
        }
        cx.notify();
        true
    }

    pub(super) fn accept_modal(&mut self, window: &mut Window, cx: &mut Cx) {
        let Some(mut modal) = self.modal.take() else {
            return;
        };
        match &modal.contents {
            Contents::Picker {
                query,
                choices,
                index,
                live,
                ..
            } => {
                let filtered = filtered(choices, &query.read(cx).value(), live);
                if let Some(choice) = filtered.get(*index) {
                    self.dismiss(window, cx);
                    (choice.action)(self, window, cx);
                } else {
                    self.modal = Some(modal);
                }
            }
            Contents::Pairing(_) | Contents::Webhook(_) => {
                self.modal = Some(modal);
            }
            Contents::Reader { .. }
            | Contents::KeyCapture(_)
            | Contents::Image(_)
            | Contents::Progress(..)
            | Contents::Clone(_) => self.dismiss(window, cx),
            Contents::Form { fields, action, .. } => {
                let values = fields
                    .iter()
                    .map(|(_, input)| input.value(cx))
                    .collect::<Vec<_>>();
                if let Err(error) = action(self, &values, window, cx) {
                    modal.error = Some(error);
                    self.modal = Some(modal);
                } else if self.modal.is_none() {
                    self.dismiss(window, cx);
                }
            }
        }
        cx.notify();
    }

    pub(super) fn modal_view(&self, window: &Window, cx: &mut Cx) -> Option<AnyElement> {
        let modal = self.modal.as_ref()?;
        let p = Palette::new(cx);
        let max_height = (window.viewport_size().height - px(110.)).min(px(610.));
        let mut card = col()
            .id("dialog")
            .role(gpui::Role::Dialog)
            .aria_label(modal.title.clone())
            .bg(p.bg)
            .text_color(p.ink)
            .rounded(px(13.))
            .border_1()
            .border_color(p.edge)
            .shadow_xl()
            .w(px(510.))
            .max_h(max_height)
            .overflow_hidden()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                row()
                    .px(px(18.))
                    .h(px(52.))
                    .flex_shrink_0()
                    .child(title(modal.title.clone()).text_size(px(15.)))
                    .child(spacer())
                    .child(tool("dismiss-dialog", "x", tr("Close"), cx, Self::dismiss)),
            );
        match &modal.contents {
            Contents::Picker {
                query,
                choices,
                index,
                scroll,
                live,
            } => {
                let choices = filtered(choices, &query.read(cx).value(), live);
                let empty = if live.as_ref().is_some_and(|s| s.loading) {
                    tr("Searching…")
                } else {
                    tr("No results")
                };
                card = card
                    .child(div().px(px(16.)).pb(px(12.)).child(Input::new(query)))
                    .child(rule(p))
                    .child(
                        col()
                            .id("picker-choices")
                            .p(px(6.))
                            .gap(px(2.))
                            .overflow_y_scroll()
                            .track_scroll(scroll)
                            .max_h(max_height - px(110.))
                            .when_some(modal.error.clone(), |s, error| {
                                s.child(
                                    div()
                                        .p(px(14.))
                                        .text_color(p.danger)
                                        .text_size(px(13.))
                                        .id("picker-error")
                                        .role(gpui::Role::Alert)
                                        .aria_label(error.clone())
                                        .child(error),
                                )
                            })
                            .when(choices.is_empty() && modal.error.is_none(), |s| {
                                s.child(muted(p, empty).p(px(14.)))
                            })
                            .children(choices.into_iter().enumerate().map(|(i, choice)| {
                                let action = choice.action.clone();
                                clickable(
                                    ("choice", i),
                                    choice.title.clone(),
                                    cx,
                                    move |this, window, cx| {
                                        this.dismiss(window, cx);
                                        action(this, window, cx);
                                    },
                                )
                                .px(px(11.))
                                .py(px(9.))
                                .gap(px(10.))
                                .flex_shrink_0()
                                .when(!choice.detail.is_empty(), |s| {
                                    s.aria_description(choice.detail.clone())
                                })
                                .aria_selected(i == *index)
                                .when(i == *index, |s| s.bg(p.sidebar))
                                .hover(move |s| s.bg(p.hover))
                                .child(icon(choice.icon, 16.).text_color(if choice.danger {
                                    p.danger
                                } else {
                                    p.sub
                                }))
                                .child(
                                    col()
                                        .flex_1()
                                        .gap(px(2.))
                                        .child(
                                            line(choice.title.clone())
                                                .font_weight(FontWeight::MEDIUM)
                                                .when(choice.danger, |s| s.text_color(p.danger)),
                                        )
                                        .when(!choice.detail.is_empty(), |s| {
                                            s.child(muted(p, choice.detail.clone()))
                                        }),
                                )
                                .when(choice.selected, |s| {
                                    s.child(icon("check", 15.).text_color(p.accent))
                                })
                            })),
                    );
            }
            Contents::KeyCapture(_listener) => {
                card = card.child(
                    col()
                        .p(px(18.))
                        .gap(px(8.))
                        .child(title("Press the new shortcut"))
                        .child(muted(p, "Press Esc to cancel."))
                        .when_some(modal.error.as_ref(), |c, err| {
                            c.child(muted(p, err.clone()).text_color(p.danger))
                        }),
                );
            }
            Contents::Webhook(receipt) => {
                card = card.child(receipt.view(p, max_height, cx));
            }
            Contents::Pairing(pair) => {
                card = card.child(pair.view(p, max_height, cx));
            }
            Contents::Clone(status) => {
                card = card.child(status.view(p));
            }
            Contents::Progress(_, message) => {
                card = card.child(
                    muted(p, message.clone())
                        .id("progress-label")
                        .role(gpui::Role::Status)
                        .aria_label(message.clone())
                        .p(px(18.)),
                );
            }
            Contents::Image(image) => {
                card = card
                    .w(px(880.))
                    .max_w(window.viewport_size().width - px(60.))
                    .child(
                        div().w_full().h(max_height - px(56.)).p(px(12.)).child(
                            gpui::img(image.clone())
                                .size_full()
                                .object_fit(gpui::ObjectFit::Contain),
                        ),
                    );
            }
            Contents::Reader { body, actions } => {
                card = card
                    .w(px(700.))
                    .max_w(window.viewport_size().width - px(60.))
                    .child(
                        col()
                            .id("reader-content")
                            .role(gpui::Role::Label)
                            .aria_label(body.clone())
                            .w_full()
                            .overflow_y_scroll()
                            .p(px(18.))
                            .text_size(px(14.))
                            .line_height(px(21.))
                            .child(
                                div()
                                    .w_full()
                                    .flex_shrink_0()
                                    .child(rich_text("reader-body", body)),
                            ),
                    )
                    .when(!actions.is_empty(), |s| {
                        s.child(rule(p)).child(
                            row()
                                .id("reader-actions")
                                .overflow_x_scroll()
                                .flex_shrink_0()
                                .p(px(12.))
                                .gap(px(6.))
                                .children(actions.iter().enumerate().map(|(i, choice)| {
                                    let action = choice.action.clone();
                                    button(
                                        ("reader-option", i),
                                        choice.title.clone(),
                                        cx,
                                        move |s, w, cx| {
                                            s.dismiss(w, cx);
                                            action(s, w, cx);
                                        },
                                    )
                                    .when(choice.danger, |b| b.text_color(p.danger))
                                })),
                        )
                    });
            }
            Contents::Form {
                body,
                submit,
                fields,
                danger,
                ..
            } => {
                card = card
                    .child(
                        col()
                            .id("form-fields")
                            .overflow_y_scroll()
                            .px(px(19.))
                            .pb(px(18.))
                            .gap(px(12.))
                            .when(!body.is_empty(), |s| {
                                s.child(
                                    div()
                                        .text_size(px(13.))
                                        .text_color(p.sub)
                                        .line_height(px(20.))
                                        .id("form-description")
                                        .role(gpui::Role::Label)
                                        .aria_label(body.clone())
                                        .child(body.clone()),
                                )
                            })
                            .children(fields.iter().enumerate().map(|(i, (label, input))| {
                                col()
                                    .id(("field-group", i))
                                    .role(gpui::Role::Group)
                                    .aria_label(label.clone())
                                    .gap(px(6.))
                                    .flex_shrink_0()
                                    .child(title(label.clone()).text_size(px(12.)))
                                    .child(input.element())
                            }))
                            .when_some(modal.error.clone(), |s, message| {
                                s.child(
                                    div()
                                        .id("form-error")
                                        .role(gpui::Role::Alert)
                                        .aria_label(message.clone())
                                        .text_color(p.danger)
                                        .text_size(px(13.))
                                        .child(message),
                                )
                            }),
                    )
                    .child(rule(p))
                    .child(
                        row()
                            .p(px(14.))
                            .gap(px(8.))
                            .justify_end()
                            .flex_shrink_0()
                            .child(button("cancel-dialog", tr("Cancel"), cx, Self::dismiss))
                            .child(action_button(
                                "submit-dialog",
                                submit.clone(),
                                *danger,
                                cx,
                                Self::accept_modal,
                            )),
                    );
            }
        }
        Some(
            col()
                .absolute()
                .inset_0()
                .size_full()
                .items_center()
                .pt(px(68.))
                .occlude()
                .bg(gpui::rgba(0x08080e50))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, window, cx| {
                        this.dismiss(window, cx);
                        cx.stop_propagation();
                    }),
                )
                .child(card)
                .into_any_element(),
        )
    }
}

impl Desktop {
    pub(super) fn show_webhook(&mut self, receipt: bot::WebhookReceipt, cx: &mut Cx) {
        self.modal = Some(Modal {
            title: tr("Webhook").to_owned(),
            contents: Contents::Webhook(Box::new(receipt)),
            error: None,
        });
        cx.notify();
    }

    pub(super) fn webhook(&self) -> Option<&bot::WebhookReceipt> {
        match &self.modal.as_ref()?.contents {
            Contents::Webhook(receipt) => Some(receipt),
            _ => None,
        }
    }

    pub(super) fn show_pairing(&mut self, title: String, pair: bot::Pairing, cx: &mut Cx) {
        self.modal = Some(Modal {
            title,
            contents: Contents::Pairing(Box::new(pair)),
            error: None,
        });
        cx.notify()
    }
    pub(super) fn pairing(&mut self) -> Option<&mut bot::Pairing> {
        match &mut self.modal.as_mut()?.contents {
            Contents::Pairing(p) => Some(p),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pick_explicit_name_over_matching_system_detail() {
        let options = vec![
            Choice::new("languages", "System", "简体中文", |_, _, _| {}),
            Choice::new("languages", "简体中文", "zh-CN", |_, _, _| {}),
            Choice::new("languages", "简体中文 (beta)", "", |_, _, _| {}),
        ];
        let titles = |q| {
            filtered(&options, q, &None)
                .into_iter()
                .map(|item| item.title.as_str())
                .collect::<Vec<_>>()
        };
        assert_eq!(titles(" "), ["System", "简体中文", "简体中文 (beta)"]);
        assert_eq!(
            titles("简体中文"),
            ["简体中文", "简体中文 (beta)", "System"]
        );
        assert_eq!(titles("ZH-cn"), ["简体中文"]);
    }
}
