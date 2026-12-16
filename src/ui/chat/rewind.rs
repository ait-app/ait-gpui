use super::*;

const MODES: [(&str, &str, &str, &str); 3] = [
    (
        "supportsRewindConversation",
        "conversation",
        "Conversation only",
        "Remove this message and later conversation history. Keep files as they are.",
    ),
    (
        "supportsRewindFiles",
        "files",
        "Files only",
        "Restore files to the state before this message. Keep conversation history.",
    ),
    (
        "supportsRewindBoth",
        "both",
        "Conversation and files",
        "Remove this message and later history and restore the earlier files.",
    ),
];
impl Desktop {
    pub(super) fn can_rewind(&self) -> bool {
        self.supports("agent.rewind")
            && self.agent().is_some_and(|a| {
                a.writable()
                    && !a.running()
                    && a.pending_permissions.is_empty()
                    && MODES
                        .iter()
                        .any(|(cap, _, _, _)| a.capabilities[*cap] == true)
            })
    }
    pub(super) fn rewind_options(&mut self, msg: &str, w: &mut Window, cx: &mut Cx) {
        let Some(agent) = self.agent().filter(|_| self.can_rewind()) else {
            return;
        };
        let mut choices = vec![];
        for (cap, mode, name, description) in MODES {
            if agent.capabilities[cap] != true {
                continue;
            }
            let name = tr(name);
            let (id, message) = (agent.id.clone(), msg.to_owned());
            choices.push(
                Choice::new("undo-2", name, description, move |s, w, cx| {
                    let (id, message) = (id.clone(), message.clone());
                    s.confirm(
                        format!("Rewind · {name}?"),
                        format!("{description} This action cannot be undone."),
                        "Rewind",
                        w, cx,
                        move |s, _, cx| {
                            if !s.can_rewind() || s.agent_id() != Some(id.as_str()) {
                                s.fail("The agent state has changed. Check the conversation before rewinding.");
                                return;
                            }
                            if mode != "conversation"
                                && let Err(error) = s.checkout_available(cx) {
                                s.fail(error);
                                return;
                            }
                            let active = id.clone();
                            let params = json!({"agentId":id,"messageId":message,"mode":mode});
                            s.rpc("agent.rewind", params, move |s, _, w, cx| {
                                if s.agent_id() == Some(&active) && s.page == Page::Workspace {
                                    s.open_tab(Tab::Agent(active), w, cx);
                                    s.reload_agent();
                                    if mode != "conversation" {
                                        s.load_panel();
                                    }
                                }
                                s.success("Rewind complete");
                            });
                        },
                    );
                }).danger()
            );
        }
        self.picker("Rewind to before this message", choices, w, cx);
    }
}
