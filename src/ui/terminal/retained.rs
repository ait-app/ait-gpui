//! Retain a small number of open terminal tabs in this workspace. Output
//! continues to update the parser, without resize claims or keyboard input.
//! Closed tabs, other workspaces and reconnects always release the stream.
use super::*;
use std::collections::VecDeque;

const MAX_TABS: usize = 2;
// Reserve against the configured scrollback capacity, not just today's output.
const MAX_CELLS: usize = 2_600_000;

struct Retained {
    id: String,
    subscription: String,
    terminal: TerminalView,
    unread: bool,
}
#[derive(Default)]
pub(in crate::ui) struct RetainedTerminals {
    entries: VecDeque<Retained>,
}

impl RetainedTerminals {
    pub(in crate::ui) fn unread(&self, id: &str) -> bool {
        self.entries.iter().any(|t| t.id == id && t.unread)
    }
    pub(in crate::ui) fn by_slot(&mut self, slot: u8) -> Option<&mut TerminalView> {
        self.entries
            .iter_mut()
            .find(|t| t.terminal.slot == Some(slot))
            .map(|t| &mut t.terminal)
    }
    pub(in crate::ui) fn output(
        &mut self,
        slot: u8,
        restore: bool,
        data: &[u8],
        dark: bool,
    ) -> Option<bool> {
        let entry = self
            .entries
            .iter_mut()
            .find(|t| t.terminal.slot == Some(slot))?;
        entry.terminal.write(restore, data, Colors { dark }, false);
        let before = entry.unread;
        entry.unread |= !restore && !data.is_empty();
        Some(before != entry.unread)
    }

    fn capacity_cells(&self) -> usize {
        self.entries
            .iter()
            .map(|entry| {
                let (rows, cols) = entry.terminal.parser.screen().size();
                (usize::from(rows) + entry.terminal.history_lines) * usize::from(cols)
            })
            .sum()
    }
}

impl Desktop {
    pub(in crate::ui) fn retain_terminal(&mut self, cx: &mut Cx) {
        let Some(id) = self.terminal.bound.clone() else {
            return;
        };
        if self.terminal.exited
            || self.terminal.slot.is_none()
            || !self
                .view()
                .is_some_and(|v| v.tabs.contains(&Tab::Terminal(id.clone())))
        {
            return;
        }
        let Some(subscription) = self.connection.subscriptions.remove(&Stream::Terminal) else {
            return;
        };
        let mut terminal = std::mem::replace(&mut self.terminal, TerminalView::new(cx));
        terminal.find = None;
        terminal.dragging = false;
        terminal.marked.clear();
        terminal.tracking = Default::default();
        self.retained.entries.push_front(Retained {
            id,
            terminal,
            subscription,
            unread: false,
        });
        self.trim_terminals();
    }

    pub(in crate::ui) fn trim_terminals(&mut self) {
        while self.retained.entries.len() > MAX_TABS || self.retained.capacity_cells() > MAX_CELLS {
            if let Some(old) = self.retained.entries.pop_back() {
                self.release_id(old.subscription);
            }
        }
    }

    pub(in crate::ui) fn forget_terminals(&mut self) {
        while let Some(entry) = self.retained.entries.pop_front() {
            self.release_id(entry.subscription);
        }
    }

    pub(in crate::ui) fn remove_retained(&mut self, id: &str) {
        if let Some(i) = self
            .retained
            .entries
            .iter()
            .position(|entry| entry.id == id)
            && let Some(old) = self.retained.entries.remove(i)
        {
            self.release_id(old.subscription);
        }
    }

    pub(in crate::ui) fn retained_exit(&mut self, data: &Value) {
        let Some(id) = data["subscriptionId"].as_str() else {
            return;
        };
        self.retained.entries.retain(|t| t.subscription != id);
    }

    pub(super) fn reconcile_terminals(&mut self, open: &[Tab]) {
        let stale = self
            .retained
            .entries
            .iter()
            .filter(|entry| !open.contains(&Tab::Terminal(entry.id.clone())))
            .map(|entry| entry.id.clone())
            .collect::<Vec<_>>();
        for id in stale {
            self.remove_retained(&id);
        }
    }

    pub(super) fn reattach_retained(
        &mut self,
        pane: Pane,
        id: &str,
        focus: bool,
        w: &mut Window,
        cx: &mut Cx,
    ) -> bool {
        let Some(i) = self
            .retained
            .entries
            .iter()
            .position(|entry| entry.id == id)
        else {
            return false;
        };
        let Some(entry) = self.retained.entries.remove(i) else {
            return false;
        };
        if self.services.prefs.borrow().scrollback != entry.terminal.history_lines {
            self.release_id(entry.subscription);
            return false;
        }
        self.release(pane.stream());
        self.connection
            .subscriptions
            .insert(pane.stream(), entry.subscription);
        *self.pty_mut(pane) = entry.terminal;
        if focus && self.modal.is_none() {
            self.pty(pane).focus.focus(w, cx);
            if w.is_window_active() {
                self.fit_terminal(pane, true);
            }
        }
        true
    }
}
