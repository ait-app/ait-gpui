//! The host elects one notification recipient. An additional per-app cache
//! coalesces the same event arriving by direct and Hub sessions.
use super::*;
use gpui::component::{WindowExt, notification::Notification};

#[derive(Debug, PartialEq, Eq, PartialOrd, Ord, Clone)]
struct AlertKey {
    host: String,
    tab: Tab,
    reason: String,
    timestamp: String,
}
struct Alert {
    key: AlertKey,
    workspace: Option<String>,
    title: &'static str,
    body: &'static str,
}
impl Alert {
    fn parse(host: &str, data: &Value, terminal: bool) -> Option<Self> {
        if host.is_empty() || data["shouldNotify"] != true || data["muted"] == true {
            return None;
        }
        let id = data[if terminal { "terminalId" } else { "agentId" }]
            .as_str()?
            .to_owned();
        if id.is_empty() || id.len() > 256 {
            return None;
        }
        let reason = data["reason"].as_str()?;
        // Host-provided bodies can contain command output and conversation
        // excerpts. Keep those off the lock screen.
        let (title, body) = match (terminal, reason) {
            (true, "needs_input") => ("A terminal needs input", "Return to Ait to continue."),
            (true, "finished") => ("Terminal command finished", "Open Ait to see the output."),
            (false, "permission") => ("Agent needs your approval", "Review the request in Ait."),
            (false, "error") => ("Agent reported an error", "Open Ait to review the task."),
            (false, "finished") => (tr("Agent finished"), "Open Ait to review the result."),
            _ => return None,
        };
        let tab = if terminal {
            Tab::Terminal(id)
        } else {
            Tab::Agent(id)
        };
        let workspace = data["workspaceId"]
            .as_str()
            .or_else(|| data["notification"]["data"]["workspaceId"].as_str())
            .map(str::to_owned);
        Some(Self {
            key: AlertKey {
                host: host.into(),
                tab,
                reason: reason.into(),
                timestamp: label(&text(data, "timestamp"), 64),
            },
            title,
            body,
            workspace,
        })
    }
}

#[derive(Default)]
pub(super) struct Delivered(BTreeMap<AlertKey, Instant>);
impl Delivered {
    fn claim(&mut self, key: &AlertKey, now: Instant) -> bool {
        self.0.retain(|_, expiry| *expiry > now);
        if self.0.contains_key(key) {
            return false;
        }
        if self.0.len() >= 2048
            && let Some(first) = self
                .0
                .iter()
                .min_by_key(|(_, time)| **time)
                .map(|(key, _)| key.clone())
        {
            self.0.remove(&first);
        }
        let ttl = if key.timestamp.is_empty() || matches!(key.tab, Tab::Terminal(_)) {
            5
        } else {
            86400
        };
        self.0.insert(key.clone(), now + Duration::from_secs(ttl));
        true
    }
}

impl Desktop {
    pub(super) fn set_alerts(&mut self, enabled: bool, window: &mut Window, cx: &mut Cx) {
        self.services.prefs.borrow_mut().desktop_alerts = enabled;
        self.persist(cx);
        self.subscribe_session();
        for view in self
            .services
            .windows
            .borrow()
            .iter()
            .filter_map(|v| v.upgrade())
        {
            if view.entity_id() != cx.entity_id() {
                view.update(cx, |s, _| s.subscribe_session());
            }
        }
        if enabled {
            window.push_notification(
                Notification::new()
                    .title("Ait GPUI")
                    .message("Desktop notifications are enabled.")
                    .system(),
                cx,
            );
        } else {
            window.remove_notification::<Alert>(cx);
        }
        cx.refresh_windows();
    }

    pub(super) fn alert(&self, terminal: bool, data: &Value, w: &mut Window, cx: &mut Cx) {
        if !self.services.prefs.borrow().desktop_alerts || self.scope() != Scope::Owner {
            return;
        }
        let Some(alert) = Alert::parse(self.host_id(), data, terminal) else {
            return;
        };
        if w.is_window_active() && self.page == Page::Workspace && self.tab() == &alert.key.tab {
            return;
        }
        if !self
            .services
            .delivered
            .borrow_mut()
            .claim(&alert.key, Instant::now())
        {
            return;
        }
        let view = cx.weak_entity();
        let note = Notification::new()
            .id1::<Alert>(uuid::Uuid::new_v4().to_string())
            .title(alert.title)
            .message(alert.body)
            .system()
            .on_click(move |_, window, cx| {
                let _ = view.update(cx, |s, cx| s.follow_alert(&alert, window, cx));
            });
        w.push_notification(note, cx);
    }

    fn follow_alert(&mut self, alert: &Alert, w: &mut Window, cx: &mut Cx) {
        if self.host_id() != alert.key.host
            || !self.services.prefs.borrow().desktop_alerts
            || self.modal.is_some()
        {
            return;
        }
        match &alert.key.tab {
            Tab::Agent(id) => self.open_agent(id, w, cx),
            Tab::Terminal(id) => {
                let workspace = alert.workspace.clone().or_else(|| {
                    self.views
                        .iter()
                        .find(|(_, v)| v.terminals.iter().any(|t| &t.id == id))
                        .map(|(id, _)| id.clone())
                });
                if let Some(id) = workspace.filter(|id| self.dir.workspaces.rows.contains_key(id)) {
                    self.select_workspace_tab(id, Some(alert.key.tab.clone()), w, cx);
                } else {
                    self.fail("This terminal is no longer available.");
                }
            }
            _ => {}
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn notifications_are_opt_in_deduplicated_and_exclude_content() {
        let mut data = json!({"agentId":"a","reason":"permission","timestamp":"turn-1",
            "notification":{"body":"private", "data":{"workspaceId":"w"}}});
        assert!(Alert::parse("host", &data, false).is_none());
        data["shouldNotify"] = json!(true);
        let first = Alert::parse("host", &data, false).unwrap();
        assert!(!first.body.contains("private"));
        assert_eq!(first.workspace.as_deref(), Some("w"));
        let mut seen = Delivered::default();
        let now = Instant::now();
        assert!(seen.claim(&first.key, now));
        assert!(!seen.claim(&first.key, now + Duration::from_secs(6)));
        assert!(seen.claim(&Alert::parse("other", &data, false).unwrap().key, now));
        data["muted"] = json!(true);
        assert!(Alert::parse("host", &data, false).is_none());
        let terminal = json!({"terminalId":"t","shouldNotify":true,"reason":"finished"});
        let key = Alert::parse("host", &terminal, true).unwrap().key;
        assert!(seen.claim(&key, now));
        assert!(!seen.claim(&key, now));
        assert!(seen.claim(&key, now + Duration::from_secs(6)));
    }
}
