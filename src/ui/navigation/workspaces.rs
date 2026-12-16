//! Flat rows keep the keyboard index and scroll target aligned even with
//! nested or collapsed groups and optional subtitle lines.
use super::*;

#[derive(Default)]
pub(in crate::ui) struct SidebarState {
    pub(super) filters: WorkspaceFilter,
    pub(super) scroll: ScrollHandle,
    reveal: Cell<bool>,
}

impl Desktop {
    fn sidebar_groups(&self, filter: &str) -> Vec<WorkspaceGroup<'_>> {
        self.dir.workspace_groups(
            self.services.prefs.borrow().workspace_list,
            &self.sidebar_state.filters,
            filter,
            &self.collapsed,
        )
    }

    pub(in crate::ui) fn visible_workspaces(&self, cx: &Cx) -> Vec<&Workspace> {
        self.sidebar_groups(&self.filter.read(cx).value())
            .into_iter()
            .filter(|g| !g.collapsed)
            .flat_map(|g| g.rows.into_iter().map(|row| row.workspace))
            .collect()
    }

    pub(in crate::ui) fn reveal_sidebar_workspace(&mut self, ws: &Workspace) {
        self.collapsed.remove(&ws.project_id);
        if ws.pinned_at.is_some() {
            self.collapsed.remove(&GroupKind::Pinned.key());
        } else if self.services.prefs.borrow().workspace_list.by_status {
            let key = self
                .sidebar_groups("")
                .into_iter()
                .find(|g| g.rows.iter().any(|r| r.workspace.id == ws.id))
                .map(|g| g.kind.key());
            if let Some(key) = key {
                self.collapsed.remove(&key);
            }
        }
        self.sidebar_state.reveal.set(true);
    }

    pub(super) fn workspace_rows(&self, filter: &str, p: Palette, cx: &mut Cx) -> Vec<Div> {
        let mut elements = Vec::new();
        let options = self.services.prefs.borrow().workspace_list;
        let search = !filter.is_empty() || self.sidebar_state.filters.active();
        for group in self.sidebar_groups(filter) {
            let project = matches!(group.kind, GroupKind::Project(_));
            let header = self.workspace_header(&group, search, p, cx);
            elements.push(header.when(!elements.is_empty(), |s| s.mt(px(7.))));
            if group.collapsed {
                continue;
            }
            for item in group.rows {
                if item.workspace.id == self.workspace && self.sidebar_state.reveal.replace(false) {
                    self.sidebar_state.scroll.scroll_to_item(elements.len());
                }
                elements.push(self.workspace_row(item, options, project, p, cx));
            }
        }
        elements
    }

    fn project_mark(&self, project: &Project) -> AnyElement {
        if let Some(image) = self.project_icons.get(&project.id) {
            gpui::img(image)
                .size(px(17.))
                .flex_shrink_0()
                .rounded(px(4.))
                .object_fit(gpui::ObjectFit::Contain)
                .into_any_element()
        } else {
            let tone = [
                0x987545, 0x5979af, 0x8b64b6, 0x4e8b79, 0xb16556, 0x627898, 0xa56389,
            ];
            let color = tone[project.name().bytes().map(usize::from).sum::<usize>() % tone.len()];
            let initial = project
                .name()
                .chars()
                .next()
                .map(|c| c.to_uppercase().to_string())
                .unwrap_or_default();
            row()
                .size(px(16.))
                .justify_center()
                .flex_shrink_0()
                .rounded(px(4.))
                .bg(rgb(color))
                .text_color(rgb(0xffffff))
                .font_weight(FontWeight::SEMIBOLD)
                .text_size(px(10.))
                .child(initial)
                .into_any_element()
        }
    }

    fn toggle_workspace_group(&mut self, key: &str, cx: &mut Cx) {
        if !self.collapsed.remove(key) {
            self.collapsed.insert(key.to_string());
        }
        if let Some(layout) = self
            .services
            .prefs
            .borrow_mut()
            .host_layouts
            .get_mut(self.host_id())
        {
            layout.collapsed.clone_from(&self.collapsed);
        }
        self.persist(cx);
    }

    fn workspace_header(
        &self,
        group: &WorkspaceGroup<'_>,
        search: bool,
        p: Palette,
        cx: &mut Cx,
    ) -> Div {
        let key = group.kind.key();
        let project = if let GroupKind::Project(project) = group.kind {
            Some(project.id.clone())
        } else {
            None
        };
        let (mark, name) = match group.kind {
            GroupKind::Pinned => (
                icon("pin", 14.).text_color(p.sub).into_any_element(),
                tr("Pinned"),
            ),
            GroupKind::Project(project) => (self.project_mark(project), project.name()),
            GroupKind::Status(bucket) => {
                let name = if bucket == Bucket::Review {
                    tr("Ready for review")
                } else {
                    status_name(bucket.status())
                };
                (dot(p.state(bucket.status())).into_any_element(), name)
            }
        };
        let signal = group
            .rows
            .iter()
            .map(|item| item.bucket)
            .min()
            .filter(|b| *b != Bucket::Done && group.collapsed && project.is_some());
        let active = group.collapsed && group.rows.iter().any(|r| r.workspace.id == self.workspace);
        let content = row()
            .h_full()
            .w_full()
            .gap(px(7.))
            .pl(px(6.))
            .when(!search, |s| {
                s.child(
                    icon(
                        if group.collapsed {
                            "chevron-right"
                        } else {
                            "chevron-down"
                        },
                        12.,
                    )
                    .text_color(p.faint),
                )
            })
            .child(mark)
            .child(title(name.to_owned()).text_size(px(12.5)).flex_1())
            .when_some(signal, |s, b| s.child(dot(p.state(b.status()))))
            .when(group.collapsed || project.is_none(), |s| {
                s.child(muted(p, group.rows.len().to_string()).pr(px(6.)))
            });
        let header = if search {
            div()
                .flex_1()
                .min_w_0()
                .h_full()
                .child(content)
                .into_any_element()
        } else {
            clickable(
                format!("project-{key}"),
                name.to_owned(),
                cx,
                move |s, _, cx| s.toggle_workspace_group(&key, cx),
            )
            .aria_expanded(!group.collapsed)
            .h_full()
            .flex_1()
            .when(active, |s| s.bg(p.selected))
            .hover(move |s| s.bg(p.hover))
            .child(content)
            .into_any_element()
        };
        row()
            .w_full()
            .gap(px(2.))
            .h(px(29.))
            .flex_shrink_0()
            .child(header)
            .when_some(
                project.filter(|_| self.scope() != Scope::Workspace),
                |s, add| {
                    s.child(
                        tool(
                            format!("add-{add}"),
                            "plus",
                            tr("Workspace and project options"),
                            cx,
                            move |s, w, cx| s.workspace_options(&add, w, cx),
                        )
                        .text_color(p.faint)
                        .size(px(24.)),
                    )
                },
            )
    }

    fn workspace_row(
        &self,
        item: WorkspaceRow<'_>,
        options: WorkspaceList,
        in_project: bool,
        p: Palette,
        cx: &mut Cx,
    ) -> Div {
        let ws = item.workspace;
        let id = ws.id.clone();
        let menu = id.clone();
        let right = id.clone();
        let active = self.workspace == id && self.page == Page::Workspace;
        let additions = ws.diff_stat["additions"].as_u64().unwrap_or_default();
        let deletions = ws.diff_stat["deletions"].as_u64().unwrap_or_default();
        let (name, detail) = item.caption(options, in_project);
        let second = !detail.is_empty();
        let time = if options.activity {
            ws.activity_at
                .as_deref()
                .or(ws.status_entered_at.as_deref())
                .map(ago)
                .unwrap_or_default()
        } else {
            String::new()
        };
        let name = col()
            .flex_1()
            .gap(px(2.))
            .child(
                line(name.to_string())
                    .text_size(px(13.))
                    .text_color(if active { p.ink } else { p.sub })
                    .when(
                        active
                            || matches!(
                                item.bucket,
                                Bucket::Review | Bucket::Input | Bucket::Failed
                            ),
                        |s| s.font_weight(FontWeight::MEDIUM).text_color(p.ink),
                    ),
            )
            .when(second, |s| s.child(muted(p, detail).text_size(px(11.))));
        let pr = &ws.github_runtime["pullRequest"];
        let accent = if pr["checksStatus"] == "failure" {
            p.danger
        } else if pr["checksStatus"] == "pending" {
            p.orange
        } else if pr["isMerged"] == true {
            rgb(0x9865bb).into()
        } else if pr["isDraft"] == true {
            p.faint
        } else {
            p.accent
        };
        let running = options.services
            && ws
                .scripts
                .iter()
                .any(|script| script["lifecycle"] == "running");
        row()
            .w_full()
            .flex_shrink_0()
            .rounded(px(7.))
            .h(px(if second { 45. } else { 31. }))
            .when(active, |s| s.bg(p.selected))
            .hover(move |s| s.bg(p.hover))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |s, _, w, cx| s.workspace_menu(&right, w, cx)),
            )
            .child(
                clickable(
                    format!("ws-{id}"),
                    ws.title().to_owned(),
                    cx,
                    move |s, w, cx| s.select_workspace(id.clone(), w, cx),
                )
                .aria_selected(active)
                .h_full()
                .pl(px(15.))
                .flex_1()
                .gap(px(7.))
                .child(dot(p.state(item.bucket.status())).size(px(6.)))
                .child(name)
                .when_some(ws.labels.first().filter(|_| options.labels), |s, label| {
                    s.child(icon("tag", 12.).text_color(self.label_color(label)))
                })
                .when(running, |s| s.child(icon("play", 12.).text_color(p.accent)))
                .when(options.requests && pr.is_object(), |s| {
                    s.child(
                        icon(
                            if pr["isMerged"] == true {
                                "git-merge"
                            } else {
                                "git-pull-request"
                            },
                            13.,
                        )
                        .text_color(accent),
                    )
                })
                .when(options.diff && (additions != 0 || deletions != 0), |s| {
                    s.child(
                        row()
                            .gap(px(3.))
                            .text_size(px(10.5))
                            .flex_shrink_0()
                            .child(div().text_color(p.accent).child(format!("+{additions}")))
                            .child(div().text_color(p.danger).child(format!("−{deletions}"))),
                    )
                })
                .when(!time.is_empty(), |s| {
                    s.child(muted(p, time).text_size(px(10.5)))
                }),
            )
            .child(
                tool(
                    format!("more-{menu}"),
                    "ellipsis",
                    tr("Workspace actions"),
                    cx,
                    move |s, w, cx| s.workspace_menu(&menu, w, cx),
                )
                .size(px(24.))
                .text_color(p.faint),
            )
    }
}

impl Desktop {
    pub(super) fn clear_workspace_filter(&mut self, w: &mut Window, cx: &mut Cx) {
        self.sidebar_state.filters = Default::default();
        self.sidebar_state.reveal.set(true);
        self.filter
            .update(cx, |input, cx| input.set_value("", w, cx));
        cx.notify();
    }
    pub(super) fn choose_workspace_view(&mut self, w: &mut Window, cx: &mut Cx) {
        let options = self.services.prefs.borrow().workspace_list;
        let flag = |icon, label, enabled, change: fn(&mut WorkspaceList)| {
            Choice::new(
                icon,
                label,
                if enabled { tr("On") } else { tr("Off") },
                move |s, w, cx| {
                    change(&mut s.services.prefs.borrow_mut().workspace_list);
                    s.sidebar_state.reveal.set(true);
                    s.persist(cx);
                    cx.refresh_windows();
                    s.choose_workspace_view(w, cx);
                },
            )
            .selected(enabled)
        };
        let mut choices = vec![
            flag("layers", tr("Group by status"), options.by_status, |o| {
                o.by_status = !o.by_status
            }),
            flag(
                "git-branch",
                tr("Use branch name as title"),
                options.branch_title,
                |o| o.branch_title = !o.branch_title,
            ),
            flag("type", tr("Show title and branch"), options.branch, |o| {
                o.branch = !o.branch
            }),
            flag("clock", tr("Last activity"), options.activity, |o| {
                o.activity = !o.activity
            }),
            flag("tags", tr("Labels"), options.labels, |o| {
                o.labels = !o.labels
            }),
            flag("git-compare", tr("Diff stats"), options.diff, |o| {
                o.diff = !o.diff
            }),
            flag(
                "git-pull-request",
                tr("Pull request"),
                options.requests,
                |o| o.requests = !o.requests,
            ),
            flag("play", tr("Services"), options.services, |o| {
                o.services = !o.services
            }),
        ];
        let filters = &self.sidebar_state.filters;
        choices.insert(
            0,
            Choice::new(
                "folder",
                tr("Filter by project"),
                filters
                    .project
                    .as_ref()
                    .and_then(|id| self.dir.projects.rows.get(id))
                    .map_or_else(|| tr("All projects"), Project::name),
                Self::sidebar_project_filter,
            )
            .selected(filters.project.is_some()),
        );
        if !self.dir.labels.is_empty()
            || filters.label.is_some()
            || self
                .dir
                .workspaces
                .rows
                .values()
                .any(|ws| !ws.labels.is_empty())
        {
            choices.insert(
                1,
                Choice::new(
                    "tag",
                    tr("Filter by label"),
                    filters.label.as_deref().unwrap_or(tr("All labels")),
                    Self::sidebar_label_filter,
                )
                .selected(filters.label.is_some()),
            );
        }
        if filters.active() || !self.filter.read(cx).value().is_empty() {
            choices.insert(
                0,
                Choice::new(
                    "funnel-x",
                    tr("Clear filters"),
                    "",
                    Self::clear_workspace_filter,
                ),
            );
        }
        choices.push(Choice::new(
            "rotate-ccw",
            tr("Restore defaults"),
            "",
            |s, w, cx| {
                s.services.prefs.borrow_mut().workspace_list = WorkspaceList::default();
                s.clear_workspace_filter(w, cx);
                s.persist(cx);
                cx.refresh_windows();
            },
        ));
        self.picker(tr("Display preferences"), choices, w, cx);
    }

    fn sidebar_project_filter(&mut self, w: &mut Window, cx: &mut Cx) {
        let filters = &self.sidebar_state.filters;
        let mut choices = vec![
            Choice::new("layers", tr("All projects"), "", |s, _, _| {
                s.sidebar_state.filters.project = None;
            })
            .selected(filters.project.is_none()),
        ];
        let mut projects = self.dir.projects.rows.values().collect::<Vec<_>>();
        projects.sort_by_cached_key(|project| project.name().to_lowercase());
        for project in projects {
            let id = project.id.clone();
            choices.push(
                Choice::new(
                    "folder",
                    project.name(),
                    &project.project_root_path,
                    move |s, _, _| {
                        s.sidebar_state.filters.project = Some(id.clone());
                        s.sidebar_state.scroll.scroll_to_item(0);
                    },
                )
                .selected(filters.project.as_ref() == Some(&project.id)),
            );
        }
        self.picker(tr("Filter by project"), choices, w, cx);
    }
    fn sidebar_label_filter(&mut self, w: &mut Window, cx: &mut Cx) {
        let labels = self
            .dir
            .labels
            .keys()
            .chain(
                self.dir
                    .workspaces
                    .rows
                    .values()
                    .flat_map(|ws| ws.labels.iter()),
            )
            .collect::<BTreeSet<_>>();
        let filters = &self.sidebar_state.filters;
        let mut choices = vec![
            Choice::new("tags", tr("All labels"), "", |s, _, _| {
                s.sidebar_state.filters.label = None;
            })
            .selected(filters.label.is_none()),
        ];
        for label in labels {
            let value = label.clone();
            choices.push(
                Choice::new("tag", label, "", move |s, _, _| {
                    s.sidebar_state.filters.label = Some(value.clone());
                    s.sidebar_state.scroll.scroll_to_item(0);
                })
                .selected(filters.label.as_ref() == Some(label)),
            );
        }
        self.picker(tr("Filter by label"), choices, w, cx);
    }
}
