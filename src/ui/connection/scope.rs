//! A share is routed by the Hub and authorized by the host. Capability
//! negotiation alone does not imply that a guest can use every method.
use super::*;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(in crate::ui) enum Scope {
    Owner,
    Node,
    Project,
    Workspace,
}

impl Scope {
    pub fn host_access(self) -> bool {
        matches!(self, Self::Owner | Self::Node)
    }
    pub fn page(self, page: Page) -> bool {
        match page {
            Page::Host => self.host_access(),
            Page::Shares | Page::Schedules | Page::Usage => self == Self::Owner,
            _ => true,
        }
    }
    pub fn allows(self, method: &str) -> bool {
        if self == Self::Owner {
            return true;
        }
        if [
            "share.",
            "publication.",
            "provider.usage.",
            "provider.connection",
            "browser.",
            "schedule.",
            "voice.",
            "dictation.",
        ]
        .iter()
        .any(|p| method.starts_with(p))
        {
            return false;
        }
        if method.starts_with("bot.") {
            return self == Self::Node
                && matches!(
                    method,
                    "bot.get"
                        | "bot.conversation.list"
                        | "bot.history.get"
                        | "bot.turn.get"
                        | "bot.memory.get"
                        | "bot.notifications.list"
                        | "bot.ticket.list"
                        | "bot.ticket.get"
                        | "bot.channel.list"
                        | "bot.channel.types"
                        | "bot.channel.status"
                );
        }
        if self == Self::Node {
            return true;
        }
        if self == Self::Workspace
            && matches!(
                method,
                "project.list"
                    | "project.icon.get"
                    | "project.config.read"
                    | "workspace.create"
                    | "workspace.archive"
                    | "workspace.title.set"
                    | "workspace.open"
            )
        {
            return false;
        }
        !matches!(
            method,
            "project.add"
                | "project.remove"
                | "project.rename"
                | "project.icon.set"
                | "project.config.write"
                | "project.github.clone"
                | "workspace.github.search_repositories"
                | "project.create_directory"
                | "workspace.pin.set"
                | "workspace.setup.run"
                | "session.events.set_subscription"
                | "server.restart"
                | "agent.config.apply"
                | "agent.fork_context"
                | "agent.context.compact"
                | "agent.resume"
                | "agent.import"
                | "agent.detach"
                | "agent.subagents.list"
                | "provider.snapshot.refresh"
                | "provider.diagnostic"
                | "file.upload"
        ) && ![
            "daemon.",
            "agent.skills.",
            "agent.model_preset.",
            "workspace.label.",
            "workspace.recovery.",
            "provider.sessions.",
            "provider.presets.",
        ]
        .iter()
        .any(|prefix| method.starts_with(prefix))
    }
}

impl Desktop {
    pub(in crate::ui) fn scope(&self) -> Scope {
        let Target::Online(remote) = &self.connection.target else {
            return Scope::Owner;
        };
        match remote.share().map(|s| s.resource_kind.as_str()) {
            None => Scope::Owner,
            Some("node") => Scope::Node,
            Some("project") => Scope::Project,
            _ => Scope::Workspace,
        }
    }

    // Project and workspace guests receive paged private snapshots. A workspace
    // guest has no project.list privilege. Build its single sidebar group from
    // the workspace fields that were returned by the host.
    pub(super) fn guest_workspaces(
        &mut self,
        mut rows: Vec<Value>,
        cursor: Option<String>,
        first: bool,
    ) {
        let mut page = json!({"limit":200});
        if let Some(value) = &cursor {
            page["cursor"] = json!(value);
        }
        self.connection.loading_shared = self.request(
            "workspace.list",
            json!({"page":page}),
            move |s, reply, w, cx| {
                s.connection.loading_shared = false;
                let result = checked(reply).and_then(|data| {
                    rows.extend(
                        data["entries"]
                            .as_array()
                            .ok_or("Missing shared workspaces.")?
                            .iter()
                            .cloned(),
                    );
                    if data["pageInfo"]["hasMore"] == true {
                        let next = text(&data["pageInfo"], "nextCursor");
                        if next.is_empty()
                            || array(&data, "entries").is_empty()
                            || cursor.as_ref() == Some(&next)
                            || rows.len() >= 20_000
                        {
                            return Err("The shared workspace list is incomplete.".into());
                        }
                        s.guest_workspaces(rows, Some(next), first);
                        return Ok(());
                    }
                    let workspaces = json!({"entries":rows});
                    if first {
                        if s.scope() == Scope::Workspace {
                            let project = workspace_project(&workspaces)?;
                            s.directory_loaded(1, &project, w, cx);
                        }
                        s.directory_loaded(2, &workspaces, w, cx);
                    } else {
                        s.dir
                            .workspaces
                            .sync(&workspaces)
                            .map_err(|e| e.to_string())?;
                        cx.notify();
                    }
                    Ok(())
                });
                if let Err(error) = result {
                    if first {
                        s.connection.error = Some(error.clone());
                    }
                    s.fail(error);
                }
            },
        );
    }
}

fn workspace_project(data: &Value) -> Result<Value, String> {
    let ws = &data["entries"][0];
    if ws["projectId"].as_str().is_none_or(str::is_empty) {
        return Err("The shared workspace is no longer available.".into());
    }
    Ok(json!({"projects":[{
        "projectId":ws["projectId"],
        "projectKind":text(ws,"projectKind"),
        "projectDisplayName":text(ws,"projectDisplayName"),
        "projectRootPath":text(ws,"projectRootPath"),
    }]}))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn shared_capabilities_and_desktop_pages_follow_resource_kind() {
        for guest in [Scope::Node, Scope::Project, Scope::Workspace] {
            assert!(!guest.allows("share.list"));
            assert!(!guest.page(Page::Shares));
            assert!(!guest.page(Page::Usage));
            assert!(!guest.allows("bot.message.send"));
            assert!(!guest.allows("bot.setup"));
            assert!(!guest.allows("provider.connection"));
            assert!(!guest.allows("bot.channel.telegram.pair.start"));
            assert!(!guest.allows("bot.channel.feishu.connect"));
            assert!(!guest.allows("browser.tunnel.open"));
            assert!(!guest.allows("voice.mode.set"));
            assert!(!guest.allows("dictation.stream.start"));
            assert_eq!(guest.allows("bot.history.get"), guest == Scope::Node);
            assert!(guest.page(Page::Board));
            assert!(guest.allows("workspace.list"));
        }
        assert!(Scope::Node.page(Page::Host));
        assert!(Scope::Owner.allows("publication.authorize"));
        for scope in [Scope::Project, Scope::Workspace] {
            assert!(!scope.allows("workspace.github.search_repositories"));
            assert!(!scope.allows("project.github.clone"));
        }
        assert!(!Scope::Workspace.allows("project.list"));
        assert!(Scope::Project.allows("project.list"));
        assert!(Scope::Project.allows("project.icon.get"));
        assert!(!Scope::Workspace.allows("project.icon.get"));
        assert!(!Scope::Project.allows("project.icon.set"));
        assert!(!Scope::Project.allows("session.events.set_subscription"));
        assert!(!Scope::Project.allows("daemon.config.get"));
    }
    #[test]
    fn workspace_sidebar_uses_only_its_own_project() {
        let mut d = Directory::default();
        let input = json!({"entries":[{"id":"workspace","projectId":"project","projectDisplayName":"Demo"}]});
        d.projects
            .sync(&workspace_project(&input).unwrap())
            .unwrap();
        assert_eq!(d.projects.rows["project"].name(), "Demo");
        assert!(workspace_project(&json!({"entries":[]})).is_err());
    }
}
