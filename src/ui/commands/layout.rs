use super::*;

impl Desktop {
    /// Focus is transient. Never overwrite either panel's saved dimensions or
    /// the open tabs while hiding the other pane.
    pub(in crate::ui) fn toggle_focus(&mut self, w: &mut Window, cx: &mut Cx) {
        if self.page != Page::Workspace || self.workspace().is_none() {
            return;
        }
        if self.focus_mode.take().is_none() {
            let split = self.split_focused(w, cx);
            self.focus_mode = Some(if split { Pane::Split } else { Pane::Main });
            if !split && self.filter.read(cx).focus_handle(cx).is_focused(w) {
                self.focus_active_tab(w, cx);
            }
        }
        cx.notify();
    }
    pub(super) fn toggle_both(&mut self, w: &mut Window, cx: &mut Cx) {
        if self.page != Page::Workspace || self.workspace().is_none() {
            self.toggle_sidebar(w, cx);
            return;
        }
        let layout = self.layout(w);
        let show = layout.left == 0. && layout.right == 0.;
        self.focus_mode = None;
        self.sidebar_open = show;
        self.panel_open = show;
        if show {
            self.load_panel();
        } else if self.filter.read(cx).focus_handle(cx).is_focused(w) {
            self.focus_active_tab(w, cx);
        }
        self.remember_workspace(cx);
        cx.notify();
    }
    pub(super) fn reveal_panel(&mut self, panel: Panel, w: &mut Window, cx: &mut Cx) {
        if self.layout(w).right == 0. || self.panel != panel {
            self.toggle_panel(panel, w, cx);
        }
    }
    pub(super) fn cycle_workspace(&mut self, by: isize, w: &mut Window, cx: &mut Cx) {
        let ordered = self.visible_workspaces(cx);
        if ordered.is_empty() {
            return;
        }
        let index = ordered
            .iter()
            .position(|ws| ws.id == self.workspace)
            .map(|pos| (pos as isize + by).rem_euclid(ordered.len() as isize) as usize)
            .unwrap_or_else(|| if by < 0 { ordered.len() - 1 } else { 0 });
        let id = ordered[index].id.clone();
        if id != self.workspace || self.page != Page::Workspace {
            self.select_workspace(id, w, cx);
        }
    }

    pub(in crate::ui) fn set_theme(&mut self, mode: Appearance, w: &mut Window, cx: &mut Cx) {
        self.services.prefs.borrow_mut().appearance = mode;
        apply_theme(mode, Some(w), cx);
        self.services.apply_typography(cx);
        self.persist(cx);
        cx.refresh_windows();
    }
    pub(super) fn cycle_theme(&mut self, w: &mut Window, cx: &mut Cx) {
        let (next, caption) = match self.services.prefs.borrow().appearance {
            Appearance::System => (Appearance::Light, tr("Light")),
            Appearance::Light => (Appearance::Dark, tr("Dark")),
            Appearance::Dark => (Appearance::System, tr("System")),
        };
        self.set_theme(next, w, cx);
        self.success(format!("Appearance · {caption}"));
    }
}

impl Desktop {
    pub(super) fn navigation_key(
        &mut self,
        key: &gpui::Keystroke,
        window: &mut Window,
        cx: &mut Cx,
    ) -> bool {
        if !cfg!(target_os = "macos")
            && (self.terminal.focus.is_focused(window)
                || self.lower_terminal.focus.is_focused(window))
        {
            return false;
        }
        if let Some((tab, idx)) = keys::jump(key) {
            if tab {
                if self.page != Page::Workspace {
                    return false;
                }
                if let Some(next) = self.view().and_then(|v| v.tabs.get(idx)).cloned()
                    && (&next != self.tab() || self.split_focused(window, cx))
                {
                    self.open_tab(next, window, cx);
                }
            } else if let Some(id) = self.visible_workspaces(cx).get(idx).map(|ws| ws.id.clone())
                && (id != self.workspace || self.page != Page::Workspace)
            {
                self.select_workspace(id, window, cx);
            }
            return true;
        }
        let m = key.modifiers;
        if key.key != "l"
            || m.shift
            || m.alt
            || m.function
            || self.page != Page::Workspace
            || m.platform != cfg!(target_os = "macos")
            || m.control == cfg!(target_os = "macos")
        {
            return false;
        }
        if self.focus_mode == Some(Pane::Split) {
            self.focus_mode = None;
        }
        if self.browser().is_some() {
            self.focus_address(window, cx);
            return true;
        }
        if self.workspace().is_none() {
            return false;
        }
        if matches!(self.tab(), Tab::Agent(_) | Tab::New | Tab::Draft(_))
            || (self.tab() == &Tab::Bot && self.can_message_bot())
        {
            self.focus_composer(window, cx);
        } else {
            self.open_tab(self.fresh_draft(), window, cx);
        }
        true
    }
}
