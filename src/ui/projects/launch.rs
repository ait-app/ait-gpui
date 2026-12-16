//! Foreground navigation belongs to a particular progress dialog. The
//! operation itself can finish in the background, even after a disconnect.
use super::*;
mod agent;

pub(in crate::ui) struct Launch {
    plan: WorkspacePlan,
    message: String,
    waiting: bool,
    workspace: Option<String>,
    unknown: bool,
}

impl Desktop {
    pub(super) fn launch_options(&mut self, plan: WorkspacePlan, w: &mut Window, cx: &mut Cx) {
        let title = plan.name.clone();
        if let Some(number) = plan.params["source"]["checkoutSource"]["number"].as_u64() {
            self.confirm(format!("Check out #{number}?"),
                "This worktree may include changes from another repository. Review the code before trusting its setup scripts or starting an agent.",
                tr("Check out"), w,cx,move|s,w,cx|s.start_workspace(plan.clone(),w,cx));
            return;
        }
        let open = plan.clone();
        let mut choices = vec![Choice::new(
            "folder-open",
            tr("Open workspace"),
            "Create it without sending a message",
            move |s, w, cx| s.start_workspace(open.clone(), w, cx),
        )];
        if self.supports("terminal.create") {
            let mut shell = plan.clone();
            shell.terminal = true;
            choices.push(Choice::new(
                "terminal",
                tr("Start a terminal"),
                "Open the default shell when the workspace is ready",
                move |s, w, cx| s.start_workspace(shell.clone(), w, cx),
            ));
        }
        // Shared projects use separate workspace and agent capabilities. The
        // combined creation endpoint is used only over owner connections.
        if self.scope() == Scope::Owner
            && self.supports("agent.create")
            && self.supports("creation.subscribe")
        {
            choices.push(Choice::new(
                "message-square-plus",
                tr("Start an agent…"),
                "Choose a model and write a first message",
                move |s, w, cx| s.launch_models(plan.clone(), w, cx),
            ));
        }
        self.picker(format!("Create · {title}"), choices, w, cx);
    }

    pub(super) fn pending_launches(&self, project: Option<&str>, choices: &mut Vec<Choice>) {
        for (key, launch) in &self.launches {
            if project.is_some_and(|id| launch.plan.params["source"]["projectId"] != id) {
                continue;
            }
            let key = key.clone();
            choices.push(Choice::new(
                "clock",
                format!("Workspace request · {}", launch.plan.name),
                launch.message.clone(),
                move |s, w, cx| s.launch_recovery(&key, w, cx),
            ));
        }
    }

    fn launch_recovery(&mut self, key: &str, w: &mut Window, cx: &mut Cx) {
        let Some(launch) = self.launches.get(key) else {
            return;
        };
        let mut choices = Vec::new();
        if let Some(id) = launch
            .workspace
            .clone()
            .filter(|id| self.dir.workspaces.rows.contains_key(id))
        {
            choices.push(Choice::new(
                "folder-open",
                "Open created workspace",
                "Inspect what the host saved",
                move |s, w, cx| s.select_workspace(id.clone(), w, cx),
            ));
        }
        if !launch.waiting && self.supports("creation.subscribe") && self.scope() == Scope::Owner {
            let key = key.to_owned();
            choices.push(Choice::new(
                "refresh-cw",
                tr("Check status"),
                "Read the host’s latest result without sending another request",
                move |s, w, cx| s.send_workspace(&key, true, w, cx),
            ));
        }
        if let Some(prompt) = launch.plan.prompt() {
            let message = prompt.to_owned();
            choices.push(Choice::new(
                "copy",
                "Copy first message",
                "Save the original prompt to the clipboard",
                move |s, _, cx| s.copy(message.clone(), cx),
            ));
        }
        if !launch.waiting {
            if !launch.unknown && self.supports("creation.subscribe") {
                let key = key.to_owned();
                choices.push(Choice::new(
                    "repeat",
                    tr("Retry request"),
                    "Reuse the same workspace and message IDs",
                    move |s, w, cx| s.send_workspace(&key, false, w, cx),
                ));
            }
            let forget = key.to_owned();
            choices.push(Choice::new(
                "trash",
                tr("Forget request"),
                "Remove the local retry information",
                move|s,w,cx|{
                    let key=forget.clone();
                    let detail="Remove the local request and its first message? Work on the host will continue.";
                    s.confirm("Forget this request?", detail, "Forget", w,cx, move|s,_,_| {
                        s.launches.remove(&key);
                    });
                }
            ).danger());
        }
        if choices.is_empty() {
            self.success(launch.message.clone());
        } else {
            self.picker(
                format!("{} · {}", launch.plan.name, label(&launch.message, 60)),
                choices,
                w,
                cx,
            );
        }
    }

    fn start_workspace(&mut self, plan: WorkspacePlan, w: &mut Window, cx: &mut Cx) {
        let key = plan.key().to_owned();
        self.launches.entry(key.clone()).or_insert(Launch {
            plan,
            waiting: false,
            workspace: None,
            message: String::new(),
            unknown: false,
        });
        self.send_workspace(&key, false, w, cx);
    }

    fn send_workspace(&mut self, key: &str, lookup: bool, w: &mut Window, cx: &mut Cx) {
        let Some(launch) = self.launches.get(key) else {
            return;
        };
        if !lookup {
            let sandbox = launch.plan.params["source"]["sandbox"].as_str();
            if (sandbox == Some("read_only") && !self.feature("workspace-readonly-v1"))
                || (sandbox == Some("worktree_writes") && !self.feature("workspace-sandbox-v1"))
            {
                if let Some(launch) = self.launches.get_mut(key) {
                    launch.message =
                        "The connected host cannot apply the requested restrictions.".into();
                }
                self.fail(
                    "Workspace was not sent. This host cannot apply the requested restrictions.",
                );
                return;
            }
        }
        let launch = self.launches.get_mut(key).unwrap();
        if launch.waiting || (launch.unknown && !lookup) {
            return;
        }
        let (method, params, verb) = if lookup {
            ("creation.subscribe", launch.plan.lookup(), tr("Checking"))
        } else {
            (
                "workspace.create",
                launch.plan.params.clone(),
                tr("Creating"),
            )
        };
        let title = format!("{verb} · {}", launch.plan.name);
        launch.message = title.clone();
        launch.waiting = true;
        let progress = self.progress(
            title,
            "You can close this dialog to continue working. Check the result in New workspace.",
            w,
            cx,
        );
        let id = key.to_string();
        if !self.request(method, params, move |s, reply, w, cx| {
            let foreground = s.in_progress(progress);
            if foreground {
                s.dismiss(w, cx);
            }
            s.receive_workspace(&id, reply, lookup, foreground, w, cx);
        }) {
            self.dismiss(w, cx);
            if let Some(launch) = self.launches.get_mut(key) {
                launch.waiting = false;
                launch.message = "Request could not be sent".to_owned();
            }
        }
    }

    fn receive_workspace(
        &mut self,
        key: &str,
        reply: Reply,
        lookup: bool,
        foreground: bool,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        let Some(launch) = self.launches.get_mut(key) else {
            return;
        };
        launch.waiting = false;
        match launch.resolve(&mut self.dir, reply, lookup) {
            Ok((wid, agent)) => {
                let terminal = launch.plan.terminal;
                self.launches.remove(key);
                if foreground {
                    self.select_workspace_tab(wid.clone(), agent, w, cx);
                }
                if terminal {
                    self.spawn_shell(wid, json!({}), foreground.then_some(Pane::Main));
                } else if !foreground {
                    self.success(tr("Workspace created"));
                }
            }
            Err(message) => {
                launch.message = message.clone();
                self.fail(format!("{message} Check New workspace for this request."));
                if foreground && self.connection.online() {
                    self.launch_recovery(key, w, cx);
                }
            }
        }
    }
}

impl Launch {
    /// Keep a provisioned workspace even when starting its agent fails.
    /// A historical receipt can confirm a result, but must never overwrite
    /// a newer directory row or resurrect an archived resource.
    fn resolve(
        &mut self,
        dir: &mut Directory,
        reply: Reply,
        lookup: bool,
    ) -> Result<(String, Option<Tab>), String> {
        let data = if lookup {
            let mut response = checked(reply)?;
            let snapshot = response["snapshot"].take();
            if snapshot.is_null() {
                return Err("The host has no record of this request.".into());
            }
            if snapshot["idempotencyKey"] != self.plan.key() || snapshot["kind"] != "workspace" {
                return Err("The host returned a different request.".into());
            }
            snapshot
        } else {
            reply?
        };
        let snapshot = if lookup { &data } else { &data["creation"] };
        if snapshot.is_object() && snapshot["idempotencyKey"] != self.plan.key() {
            return Err("The host returned a different request.".into());
        }
        if let Some(id) = data["workspace"]["id"]
            .as_str()
            .or_else(|| snapshot["workspaceId"].as_str())
            .filter(|id| !id.is_empty())
        {
            if dir.workspaces.rows.contains_key(id) {
                self.workspace = Some(id.to_owned());
            } else if !lookup {
                self.workspace = dir.workspaces.put(&data["workspace"]);
            }
        }
        self.unknown = snapshot["outcomeUnknown"] == true;
        if self.unknown {
            return Err("The host could not confirm execution. Check the workspace before sending a message.".into());
        }
        match snapshot["phase"].as_str() {
            Some("failed") if data["error"].is_null() => {
                return Err("The host could not complete the request.".into());
            }
            Some("completed" | "failed") | None => {}
            Some(_) => return Err("The host is still creating this workspace.".into()),
        }
        let data = checked(Ok(data))?;
        let wid = self
            .workspace
            .clone()
            .filter(|id| dir.workspaces.rows.contains_key(id))
            .ok_or("Workspace unavailable. Check status again after reconnecting.")?;
        if self.plan.prompt().is_none() {
            return Ok((wid, None));
        }
        let id = data["agent"]["id"]
            .as_str()
            .or_else(|| data["agentId"].as_str())
            .ok_or("Check the new workspace for the initial agent.")?;
        if !dir.agents.rows.contains_key(id) && !lookup && data["agent"]["workspaceId"] == wid {
            dir.agents.put(&data["agent"]);
        }
        if !dir
            .agents
            .rows
            .get(id)
            .is_some_and(|a| a.workspace_id.as_deref() == Some(&wid))
        {
            return Err("Reconnect to see the initial agent in the workspace.".into());
        }
        Ok((wid, Some(Tab::Agent(id.to_owned()))))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn attempt() -> Launch {
        Launch {
            plan: WorkspacePlan::new(
                json!({"kind":"directory","path":"/ws"}),
                "Test",
                "/ws",
                "Project",
            )
            .with_prompt(
                &Selection {
                    provider: "codex".into(),
                    ..Default::default()
                },
                "Task",
            )
            .unwrap(),
            message: String::new(),
            waiting: false,
            workspace: None,
            unknown: false,
        }
    }

    #[test]
    fn an_agent_failure_retains_the_workspace_and_prompt() {
        let mut launch = attempt();
        let mut dir = Directory::default();
        let partial = json!({"workspace":{"id":"w","workspaceDirectory":"/ws"},"error":"provider offline",
            "creation":{"idempotencyKey":launch.plan.key(),"phase":"failed","outcomeUnknown":true}});
        assert!(launch.resolve(&mut dir, Ok(partial), false).is_err());
        assert!(launch.unknown);
        assert_eq!(launch.workspace.as_deref(), Some("w"));
        assert_eq!(launch.plan.prompt(), Some("Task"));
        assert!(dir.workspaces.rows.contains_key("w"));
    }

    #[test]
    fn lookup_does_not_undo_a_rename_or_recreate_an_archived_agent() {
        let mut dir = Directory::default();
        dir.workspaces.put(&json!({"id":"w","title":"Current"}));
        let mut launch = attempt();
        let result = json!({"snapshot":{"kind":"workspace","idempotencyKey":launch.plan.key(),"phase":"completed",
            "workspace":{"id":"w","title":"Old"},"agent":{"id":"a","workspaceId":"w"}}});
        assert!(launch.resolve(&mut dir, Ok(result.clone()), true).is_err());
        assert!(dir.agents.rows.is_empty());
        assert_eq!(dir.workspaces.rows["w"].title(), "Current");
        dir.agents.put(&json!({"id":"a","workspaceId":"other"}));
        assert!(launch.resolve(&mut dir, Ok(result.clone()), true).is_err());
        dir.agents.put(&json!({"id":"a","workspaceId":"w"}));
        assert_eq!(
            launch.resolve(&mut dir, Ok(result), true),
            Ok(("w".into(), Some(Tab::Agent("a".into()))))
        );
    }
}
