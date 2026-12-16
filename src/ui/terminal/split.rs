//! Independent PTY streams share the host connection. A split terminal
//! stays mounted while the user changes the main tab, including to another
//! terminal. Both surfaces own their geometry and their input focus.
use super::*;
use gpui::Focusable;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::ui) enum Pane {
    Main,
    Split,
}

impl Pane {
    pub(in crate::ui) const BOTH: [Self; 2] = [Self::Main, Self::Split];

    pub(in crate::ui) fn stream(self) -> Stream {
        match self {
            Self::Main => Stream::Terminal,
            Self::Split => Stream::LowerTerminal,
        }
    }
    pub(super) fn element(self, id: &'static str) -> ElementId {
        match self {
            Self::Main => id.into(),
            Self::Split => format!("split-{id}").into(),
        }
    }
}

impl Desktop {
    pub(in crate::ui) fn pty(&self, pane: Pane) -> &TerminalView {
        match pane {
            Pane::Main => &self.terminal,
            Pane::Split => &self.lower_terminal,
        }
    }

    pub(in crate::ui) fn pty_mut(&mut self, pane: Pane) -> &mut TerminalView {
        match pane {
            Pane::Main => &mut self.terminal,
            Pane::Split => &mut self.lower_terminal,
        }
    }

    pub(in crate::ui) fn split_id(&self) -> Option<&str> {
        self.view()?.split_terminal.as_deref()
    }

    pub(in crate::ui) fn terminal_id(&self, pane: Pane) -> Option<&str> {
        match pane {
            Pane::Main => {
                if let Tab::Terminal(id) = self.tab() {
                    Some(id.as_str())
                } else {
                    None
                }
            }
            Pane::Split => self.split_id(),
        }
    }

    pub(super) fn input_pane(&self, w: &Window) -> Pane {
        if self.lower_terminal.focus.is_focused(w) {
            Pane::Split
        } else {
            Pane::Main
        }
    }

    pub(in crate::ui) fn split_focused(&self, w: &Window, cx: &Cx) -> bool {
        self.page == Page::Workspace
            && self.split_id().is_some()
            && (self.lower_terminal.focus.is_focused(w)
                || self
                    .lower_terminal
                    .find
                    .as_ref()
                    .is_some_and(|find| find.input.read(cx).focus_handle(cx).is_focused(w)))
    }

    pub(in crate::ui) fn detach_split(&mut self) {
        self.release(Stream::LowerTerminal);
        self.lower_terminal.reset();
    }

    pub(in crate::ui) fn unpin_split(&mut self) {
        self.detach_split();
        if self.focus_mode == Some(Pane::Split) {
            self.focus_mode = None;
        }
        if let Some(id) = self.view_mut().split_terminal.take() {
            let tab = Tab::Terminal(id.clone());
            let view = self.view_mut();
            if view.terminals.iter().any(|t| t.id == id) && !view.tabs.contains(&tab) {
                view.tabs.push(tab);
            }
        }
    }

    pub(in crate::ui) fn close_split(&mut self, w: &mut Window, cx: &mut Cx) {
        let focused = self.split_focused(w, cx);
        self.unpin_split();
        if focused {
            self.focus_active_tab(w, cx);
        }
        self.remember_workspace(cx);
        cx.notify();
    }

    pub(super) fn pin_terminal(&mut self, id: String, w: &mut Window, cx: &mut Cx) {
        if self.page != Page::Workspace || self.workspace().is_none() {
            return;
        }
        if !self
            .view()
            .is_some_and(|v| v.terminals.iter().any(|t| t.id == id))
        {
            self.fail("This terminal is no longer running.");
            return;
        }
        let tab = Tab::Terminal(id.clone());
        if self.tab() == &tab {
            self.fail("Choose a different terminal for the split pane.");
            return;
        }
        self.focus_mode = None;
        self.unpin_split();
        let view = self.view_mut();
        view.hidden.remove(&tab);
        view.tabs.retain(|t| t != &tab);
        view.split_terminal = Some(id.clone());
        self.attach_terminal(Pane::Split, id, true, w, cx);
        self.remember_workspace(cx);
        cx.notify();
    }

    pub(in crate::ui) fn restore_split(&mut self, w: &mut Window, cx: &mut Cx) {
        if self.page != Page::Workspace || self.lower_terminal.bound.is_some() {
            return;
        }
        if let Some(id) = self.split_id().map(str::to_owned)
            && self
                .view()
                .is_some_and(|v| v.terminals.iter().any(|t| t.id == id))
            && self.terminal_id(Pane::Main) != Some(id.as_str())
        {
            self.attach_terminal(Pane::Split, id, false, w, cx);
        }
    }

    pub(in crate::ui) fn arrange_split(&mut self, right: bool, w: &mut Window, cx: &mut Cx) {
        if self.page != Page::Workspace || self.workspace().is_none() {
            return;
        }
        self.focus_mode = None;
        self.view_mut().split_right = right;
        if self.split_id().is_some() {
            self.remember_workspace(cx);
            cx.notify();
        } else {
            self.choose_split(w, cx);
        }
    }

    pub(in crate::ui) fn choose_split(&mut self, w: &mut Window, cx: &mut Cx) {
        let mut rows = Vec::new();
        if self.supports("terminal.create") {
            rows.push(Choice::new(
                "plus",
                tr("New terminal"),
                "Start a shell in this workspace",
                |s, _, _| {
                    s.create_terminal_in(json!({}), Pane::Split);
                },
            ));
        }
        if let Some(view) = self.view() {
            for terminal in &view.terminals {
                if Pane::BOTH
                    .iter()
                    .any(|p| self.terminal_id(*p) == Some(terminal.id.as_str()))
                {
                    continue;
                }
                let id = terminal.id.clone();
                rows.push(Choice::new(
                    "terminal",
                    terminal.name(),
                    if self.drives_terminal(&id) {
                        "Running shell"
                    } else {
                        tr("Read-only")
                    },
                    move |s, w, cx| s.pin_terminal(id.clone(), w, cx),
                ));
            }
        }
        if rows.is_empty() {
            self.fail("No other terminal is available.");
        } else {
            let right = self.view().is_some_and(|v| v.split_right);
            self.picker(
                if right {
                    tr("Split pane right")
                } else {
                    tr("Split pane down")
                },
                rows,
                w,
                cx,
            );
        }
    }

    pub(super) fn terminal_menu(&mut self, pane: Pane, w: &mut Window, cx: &mut Cx) {
        let Some(id) = self.terminal_id(pane).map(str::to_owned) else {
            return;
        };
        if pane == Pane::Main {
            self.tab_menu(Tab::Terminal(id), w, cx);
        } else {
            let mut choices = self.terminal_choices(&id);
            let right = self.view().is_some_and(|v| v.split_right);
            choices.extend([
                Choice::new(
                    if right { "panel-bottom" } else { "panel-right" },
                    if right {
                        "Move pane down"
                    } else {
                        "Move pane right"
                    },
                    "",
                    move |s, w, cx| s.arrange_split(!right, w, cx),
                ),
                Choice::new("panels-top-left", "Move to tab", "", move |s, w, cx| {
                    s.open_tab(Tab::Terminal(id.clone()), w, cx)
                }),
                Choice::new("repeat", "Switch terminal", "", Self::choose_split),
                Choice::new(
                    "x",
                    tr("Close split pane"),
                    "Leave the shell running",
                    Self::close_split,
                ),
            ]);
            self.picker(tr("Terminal"), choices, w, cx);
        }
    }
}
