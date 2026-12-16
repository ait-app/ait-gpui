//! A single projection drives the sidebar and workspace keyboard shortcuts.
//! Grouping must never duplicate a pinned row or omit a filtered keyboard target.
use super::*;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, HashMap};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default)]
pub struct WorkspaceList {
    pub by_status: bool,
    pub branch_title: bool,
    pub branch: bool,
    pub activity: bool,
    pub diff: bool,
    pub labels: bool,
    pub requests: bool,
    pub services: bool,
}

impl Default for WorkspaceList {
    fn default() -> Self {
        Self {
            by_status: false,
            branch_title: false,
            branch: false,
            activity: false,
            diff: true,
            labels: true,
            requests: true,
            services: true,
        }
    }
}

/// Filters belong to the current host in a window. A stale saved filter
/// must never make a different server look like an empty installation.
#[derive(Default)]
pub struct WorkspaceFilter {
    pub project: Option<String>,
    pub label: Option<String>,
}

impl WorkspaceFilter {
    pub fn active(&self) -> bool {
        self.project.is_some() || self.label.is_some()
    }
    fn matches(&self, ws: &Workspace) -> bool {
        self.project.as_ref().is_none_or(|p| *p == ws.project_id)
            && self.label.as_ref().is_none_or(|l| ws.labels.contains(l))
    }
}

#[derive(Clone, Copy)]
pub struct WorkspaceRow<'a> {
    pub workspace: &'a Workspace,
    pub project_name: &'a str,
    pub bucket: Bucket,
}
impl<'a> WorkspaceRow<'a> {
    fn matches(self, search: &str) -> bool {
        let ws = self.workspace;
        search.is_empty()
            || [self.project_name, ws.title(), ws.branch(), &ws.name]
                .into_iter()
                .chain(ws.labels.iter().map(String::as_str))
                .any(|s| s.to_lowercase().contains(search))
    }

    pub fn caption(self, options: WorkspaceList, in_project: bool) -> (&'a str, String) {
        let ws = self.workspace;
        let branch = ws.branch();
        let branch_title = options.branch_title && !branch.is_empty();
        let title = if branch_title { branch } else { ws.title() };
        let mut detail = Vec::new();
        if !in_project && !self.project_name.is_empty() {
            detail.push(self.project_name)
        }
        if options.branch {
            let second = if branch_title { ws.title() } else { branch };
            if !second.is_empty() && title != second {
                detail.push(second);
            }
        }
        (title, detail.join("  ·  "))
    }
}

#[derive(Clone, Copy)]
pub enum GroupKind<'a> {
    Pinned,
    Status(Bucket),
    Project(&'a Project),
}

impl GroupKind<'_> {
    pub fn key(self) -> String {
        match self {
            Self::Pinned => "group:pinned".into(),
            Self::Status(b) => format!("group:{}", b.status()),
            Self::Project(p) => p.id.clone(),
        }
    }
}

pub struct WorkspaceGroup<'a> {
    pub kind: GroupKind<'a>,
    pub collapsed: bool,
    pub rows: Vec<WorkspaceRow<'a>>,
}

fn stored_bucket(status: &str) -> Bucket {
    match status {
        "needs_input" => Bucket::Input,
        "failed" | "error" => Bucket::Failed,
        "running" | "initializing" => Bucket::Running,
        "attention" => Bucket::Review,
        _ => Bucket::Done,
    }
}

impl Directory {
    /// The agent update can arrive before the corresponding workspace
    /// update. Only use a fresh root signal to bridge a completed state.
    fn recent_activity(&self) -> HashMap<&str, Bucket> {
        let mut activity = HashMap::<&str, Bucket>::new();
        for agent in self.agents.rows.values() {
            if agent.archived_at.is_some() || agent.parent_agent_id.is_some() {
                continue;
            }
            let Some(ws) = agent
                .workspace_id
                .as_ref()
                .and_then(|id| self.workspaces.rows.get(id))
            else {
                continue;
            };
            if ws.status != "done"
                || ws
                    .status_entered_at
                    .as_ref()
                    .is_some_and(|at| !agent.updated_at.is_empty() && agent.updated_at <= *at)
            {
                continue;
            }
            let bucket = agent.bucket();
            if bucket != Bucket::Done {
                activity
                    .entry(&ws.id)
                    .and_modify(|v| *v = (*v).min(bucket))
                    .or_insert(bucket);
            }
        }
        activity
    }

    pub fn workspace_groups<'a>(
        &'a self,
        options: WorkspaceList,
        filters: &WorkspaceFilter,
        query: &str,
        collapsed: &BTreeSet<String>,
    ) -> Vec<WorkspaceGroup<'a>> {
        let search = query.trim().to_lowercase();
        let activity = self.recent_activity();
        let mut pinned = vec![];
        let mut statuses = BTreeMap::new();
        let mut projects = BTreeMap::new();
        let mut project_order = vec![];
        let mut occupied = BTreeSet::new();
        for ws in self.sorted() {
            let project = self.projects.rows.get(&ws.project_id);
            occupied.insert(&ws.project_id);
            if !filters.matches(ws) {
                continue;
            }
            let item = WorkspaceRow {
                workspace: ws,
                project_name: project.map_or(&ws.project_display_name[..], Project::name),
                bucket: activity
                    .get(ws.id.as_str())
                    .copied()
                    .unwrap_or_else(|| stored_bucket(&ws.status)),
            };
            if !item.matches(&search) {
                continue;
            }
            if ws.pinned_at.is_some() {
                pinned.push(item);
            } else if options.by_status || project.is_none() {
                statuses
                    .entry(item.bucket)
                    .or_insert_with(Vec::new)
                    .push(item);
            } else if let Some(project) = project {
                projects
                    .entry(&project.id)
                    .or_insert_with(|| {
                        project_order.push(project);
                        Vec::new()
                    })
                    .push(item);
            }
        }
        let mut groups = vec![];
        let mut add = |kind: GroupKind<'a>, rows: Vec<WorkspaceRow<'a>>| {
            let collapsed =
                search.is_empty() && !filters.active() && collapsed.contains(&kind.key());
            groups.push(WorkspaceGroup {
                kind,
                rows,
                collapsed,
            });
        };
        if !pinned.is_empty() {
            add(GroupKind::Pinned, pinned);
        }
        for p in project_order {
            if let Some(rows) = projects.remove(&p.id) {
                add(GroupKind::Project(p), rows)
            }
        }
        // Work that needs review comes before running work when grouped,
        // though a collapsed project's dot prefers running work to unread.
        for bucket in [
            Bucket::Input,
            Bucket::Failed,
            Bucket::Review,
            Bucket::Running,
            Bucket::Done,
        ] {
            if let Some(rows) = statuses.remove(&bucket) {
                add(GroupKind::Status(bucket), rows);
            }
        }
        if !options.by_status && filters.label.is_none() {
            let mut empty = self
                .projects
                .rows
                .values()
                .filter(|p| {
                    !occupied.contains(&p.id)
                        && filters.project.as_ref().is_none_or(|id| *id == p.id)
                        && (search.is_empty() || p.name().to_lowercase().contains(&search))
                })
                .collect::<Vec<_>>();
            empty.sort_by_cached_key(|p| p.name().to_lowercase());
            for p in empty {
                add(GroupKind::Project(p), vec![]);
            }
        }
        groups
    }

    pub fn attention_count(&self) -> usize {
        let activity = self.recent_activity();
        self.workspaces
            .rows
            .values()
            .filter(|ws| {
                matches!(
                    activity
                        .get(ws.id.as_str())
                        .copied()
                        .unwrap_or_else(|| stored_bucket(&ws.status)),
                    Bucket::Review | Bucket::Input
                )
            })
            .count()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Directory {
        let mut dir = Directory::default();
        for id in ["p1", "p2", "empty"] {
            dir.projects.rows.insert(
                id.into(),
                Project {
                    id: id.into(),
                    project_display_name: format!("Project {id}"),
                    ..Default::default()
                },
            );
        }
        for (id, project, status) in [
            ("first", "p1", "done"),
            ("second", "p2", "running"),
            ("third", "p2", "failed"),
            ("fourth", "p1", "needs_input"),
            ("fifth", "p1", "attention"),
            ("sixth", "p1", "done"),
        ] {
            dir.workspaces.rows.insert(
                id.into(),
                Workspace {
                    id: id.into(),
                    project_id: project.into(),
                    status: status.into(),
                    name: id.into(),
                    status_entered_at: Some("2026-11-10T11:00:00Z".into()),
                    pinned_at: (id == "first").then(|| "2026-11-10T12:00:00Z".into()),
                    ..Default::default()
                },
            );
        }
        let w = dir.workspaces.rows.get_mut("fourth").unwrap();
        w.git_runtime = serde_json::json!({"currentBranch":"test/BRANCH"});
        w.labels.push("Ready".to_owned());
        dir
    }

    fn visible(groups: &[WorkspaceGroup<'_>]) -> Vec<String> {
        groups
            .iter()
            .filter(|g| !g.collapsed)
            .flat_map(|g| g.rows.iter().map(|r| r.workspace.id.clone()))
            .collect()
    }

    #[test]
    fn pinned_status_order_and_collapse_do_not_duplicate_slots() {
        let dir = sample();
        let filters = WorkspaceFilter::default();
        let opts = WorkspaceList {
            by_status: true,
            ..Default::default()
        };
        let closed = BTreeSet::from([GroupKind::Status(Bucket::Failed).key()]);
        let groups = dir.workspace_groups(opts, &filters, "", &closed);
        assert_eq!(
            visible(&groups),
            ["first", "fourth", "fifth", "second", "sixth"]
        );
        assert_eq!(groups.len(), 6);
        let filtered = dir.workspace_groups(opts, &filters, "third", &closed);
        assert_eq!(visible(&filtered), ["third"]);
        let projects = dir.workspace_groups(WorkspaceList::default(), &filters, "", &closed);
        assert_eq!(projects.len(), 4);
        assert_eq!(visible(&projects).len(), 6);
        assert!(projects.last().unwrap().rows.is_empty());
        assert_eq!(dir.attention_count(), 2);
    }
    #[test]
    fn combine_project_label_and_text_without_changing_identity() {
        let dir = sample();
        let opts = WorkspaceList {
            branch_title: true,
            branch: true,
            ..Default::default()
        };
        let mut filters = WorkspaceFilter {
            project: Some("p1".to_owned()),
            label: Some("Ready".to_owned()),
        };
        for query in ["branch", "READY", "Fourth", "P1", " "] {
            let groups = dir.workspace_groups(opts, &filters, query, &BTreeSet::new());
            assert_eq!(visible(&groups), ["fourth"]);
            let item = groups[0].rows[0];
            assert_eq!(item.caption(opts, true), ("test/BRANCH", "fourth".into()));
            assert_eq!(
                item.caption(opts, false),
                ("test/BRANCH", "Project p1  ·  fourth".into())
            );
        }
        filters.project = Some("p2".to_owned());
        assert!(
            dir.workspace_groups(opts, &filters, "", &BTreeSet::new())
                .is_empty()
        );
    }

    #[test]
    fn status_bridge_ignores_old_archived_and_child_activity() {
        let mut dir = sample();
        let root = Agent {
            id: "root".into(),
            workspace_id: Some("sixth".into()),
            status: "running".into(),
            pending_permissions: vec![serde_json::json!({"id":"allow"})],
            updated_at: "2026-11-10T12:00:00Z".into(),
            ..Default::default()
        };
        dir.agents.rows.insert(root.id.clone(), root);
        assert_eq!(dir.attention_count(), 3);
        let agent = dir.agents.rows.get_mut("root").unwrap();
        agent.updated_at = "2026-11-10T09:00:00Z".into();
        assert_eq!(dir.attention_count(), 2);
        let agent = dir.agents.rows.get_mut("root").unwrap();
        agent.updated_at = "2026-11-10T12:00:00Z".into();
        agent.archived_at = Some(agent.updated_at.clone());
        assert_eq!(dir.attention_count(), 2);
        let agent = dir.agents.rows.get_mut("root").unwrap();
        agent.archived_at = None;
        agent.parent_agent_id = Some("another".into());
        assert_eq!(dir.attention_count(), 2);
    }

    #[test]
    fn unhydrated_project_never_hides_a_guest_workspace() {
        let mut dir = sample();
        dir.projects.rows.clear();
        let groups = dir.workspace_groups(
            WorkspaceList::default(),
            &Default::default(),
            "",
            &BTreeSet::new(),
        );
        assert_eq!(visible(&groups).len(), 6);
    }
}
