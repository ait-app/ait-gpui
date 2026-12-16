//! Agent links navigate an existing, authenticated directory. They never
//! supply connection details, select an account, or bypass a modal.
use super::*;

impl Services {
    pub(super) fn open_destination(&self, request: Destination, cx: &mut App) {
        if request == Destination::Usage {
            let current = cx.active_window();
            let view = self
                .windows
                .borrow()
                .iter()
                .filter_map(|weak| weak.upgrade())
                .filter(|view| view.read(cx).scope().page(Page::Usage))
                .max_by_key(|view| {
                    let s = view.read(cx);
                    (Some(s.native_window) == current, s.connection.ready)
                });
            if let Some(view) = view {
                let handle = view.read(cx).native_window;
                let _ = cx.update_window(handle, |_, w, cx| {
                    w.activate_window();
                    view.update(cx, |s, cx| {
                        if s.modal.is_some() || s.pending_destination.is_some() {
                            s.fail("Finish the current action before viewing usage.");
                        } else if !s.connection.ready {
                            s.pending_destination = Some(Destination::Usage);
                        } else {
                            s.show_page(Page::Usage, w, cx);
                        }
                        cx.notify();
                    });
                });
                return;
            }
            // A guest-only window does not imply permission to start a local host.
            if current.is_some() {
                return;
            }
        }
        if let Destination::Agent(link) = &request {
            let current = cx.active_window();
            let view = self
                .windows
                .borrow()
                .iter()
                .filter_map(|weak| weak.upgrade())
                .max_by_key(|view| {
                    let s = view.read(cx);
                    (
                        s.host_id() == link.server,
                        s.connection.online() && s.dir.agents.rows.contains_key(&link.agent),
                        s.modal.is_none(),
                        Some(s.native_window) == current,
                    )
                });
            if let Some(view) = view {
                let handle = view.read(cx).native_window;
                let _ = cx.update_window(handle, |_, w, cx| {
                    w.activate_window();
                    view.update(cx, |s, cx| {
                        if (s.host_id() == link.server || s.host_id().is_empty())
                            && s.connection.connecting
                            && s.pending_destination.is_none()
                            && s.modal.is_none()
                        {
                            s.pending_destination = Some(Destination::Agent(link.clone()));
                        } else {
                            s.follow_link(link, w, cx);
                        }
                        cx.notify();
                    })
                });
                return;
            }
        }
        self.open_at(Target::startup(), None, Some(request), cx);
    }
}

impl Desktop {
    fn validate_link(&self, link: &AgentLink) -> Result<(), String> {
        if !self.connection.online() {
            return Err("Connect to the agent’s host and open the link again.".into());
        }
        if link.server != self.host_id() {
            return Err(
                "This link is for a different host. Connect to that host and try again.".into(),
            );
        }
        let Some(agent) = self.dir.agents.rows.get(&link.agent) else {
            return Err("This agent is archived or unavailable on the connected host.".into());
        };
        if !agent
            .workspace_id
            .as_ref()
            .is_some_and(|id| self.dir.workspaces.rows.contains_key(id))
        {
            return Err("This agent’s workspace is archived or unavailable.".into());
        }
        Ok(())
    }
    pub(super) fn follow_link(&mut self, link: &AgentLink, w: &mut Window, cx: &mut Cx) {
        if self.modal.is_some() {
            self.fail("Finish the current dialog before opening an agent link.");
        } else if let Err(message) = self.validate_link(link) {
            self.fail(message);
        } else {
            self.notice = None;
            self.open_agent(&link.agent, w, cx);
        }
    }

    pub(super) fn link_dialog(&mut self, w: &mut Window, cx: &mut Cx) {
        self.form(
            tr("Open agent link"),
            "Paste an ait:// or ait-gpui:// link for the current host.",
            tr("Open"),
            vec![Field::new("Agent link", "ait-gpui://h/…/agent/…")],
            w,
            cx,
            |s, v, w, cx| {
                let link = AgentLink::parse(&v[0]).ok_or("Enter a valid agent link.")?;
                s.validate_link(&link)?;
                s.notice = None;
                s.open_agent(&link.agent, w, cx);
                Ok(())
            },
        );
    }
}
