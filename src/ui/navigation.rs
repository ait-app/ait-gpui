use super::*;
mod tabs;
mod workspaces;
use gpui::{Div, MouseMoveEvent};
pub(super) use workspaces::SidebarState;

pub(super) const PAGES: &[(Page, &str, &str)] = &[
    (Page::Board, "Task board", "layout-dashboard"),
    (Page::History, "History", "rotate-ccw-clock"),
    (Page::Search, "Search", "search"),
    (Page::Shares, "Sharing", "users"),
    (Page::Schedules, "Schedules", "calendar-clock"),
    (Page::Usage, "Usage", "chart-no-axes-column"),
    (Page::Host, "Host monitor", "activity"),
    (Page::Settings, "Settings", "settings"),
    (Page::Online, "Online service", "cloud"),
];

fn status_name(status: &str) -> &str {
    match status {
        "running" => tr("Running"),
        "initializing" => tr("Starting"),
        "needs_input" => tr("Needs input"),
        "failed" | "error" => tr("Failed"),
        "attention" => tr("Unread"),
        "done" => tr("Done"),
        "closed" => tr("Closed"),
        _ => tr("Idle"),
    }
}

pub(super) fn status(p: Palette, state: &str) -> Div {
    row()
        .gap(px(6.))
        .flex_shrink_0()
        .child(dot(p.state(state)))
        .child(muted(p, status_name(state)))
}

#[derive(Debug)]
pub(super) struct Layout {
    pub left: f32,
    pub center: f32,
    pub right: f32,
}
impl Layout {
    fn fit(width: f32, left: Option<f32>, right: Option<f32>, priority: Side) -> Self {
        let compact = width < 846. && left.is_some() && right.is_some();
        let left = left.filter(|_| !compact || priority == Side::Left);
        let right = right.filter(|_| !compact || priority == Side::Right);
        let left = left.map_or(0., |size| {
            size.min((width - if right.is_some() { 626. } else { 418. }).max(195.))
        });
        let right = right.map_or(0., |size| size.min((width - left - 396.).max(230.)));
        let center = width - left - right - f32::from(left > 0.) - f32::from(right > 0.);
        Self {
            left,
            center,
            right,
        }
    }
}

impl Desktop {
    pub(super) fn layout(&self, window: &Window) -> Layout {
        if self.focus_mode.is_some() && self.page == Page::Workspace && self.workspace().is_some() {
            return Layout::fit(
                f32::from(window.viewport_size().width),
                None,
                None,
                self.compact_side,
            );
        }
        let prefs = self.services.prefs.borrow();
        Layout::fit(
            f32::from(window.viewport_size().width),
            self.sidebar_open.then_some(prefs.sidebar),
            (self.page == Page::Workspace && self.panel_open && self.workspace().is_some())
                .then_some(prefs.panel),
            self.compact_side,
        )
    }
    fn side_navigation(&self, p: Palette, cx: &mut Cx) -> Div {
        let count = self.dir.attention_count();
        col()
            .px(px(9.))
            .pb(px(10.))
            .gap(px(1.))
            .flex_shrink_0()
            .when(self.scope() != Scope::Workspace, |s| {
                s.child(
                    clickable(
                        "new-workspace",
                        tr("New workspace"),
                        cx,
                        Self::new_workspace,
                    )
                    .h(px(32.))
                    .px(px(10.))
                    .gap(px(10.))
                    .hover(move |s| s.bg(p.hover))
                    .child(icon("plus", 16.))
                    .child(title(tr("New workspace")).flex_1())
                    .child(
                        muted(p, self.key_hint(Binding::NewWorkspace))
                            .text_size(px(11.))
                            .text_color(p.faint),
                    ),
                )
            })
            .children(
                PAGES
                    .iter()
                    .take(6)
                    .filter(|(page, _, _)| self.scope().page(*page))
                    .map(|&(page, name, symbol)| {
                        let selected = self.page == page;
                        clickable(("nav", page as usize), tr(name), cx, move |s, w, cx| {
                            s.show_page(page, w, cx)
                        })
                        .h(px(30.))
                        .gap(px(10.))
                        .px(px(10.))
                        .text_color(p.sub)
                        .hover(move |s| s.bg(p.hover).text_color(p.ink))
                        .aria_selected(selected)
                        .when(selected, |s| {
                            s.bg(p.selected)
                                .text_color(p.ink)
                                .font_weight(FontWeight::MEDIUM)
                        })
                        .child(icon(symbol, 15.))
                        .child(line(tr(name)))
                        .child(spacer())
                        .when(page == Page::Board && count > 0, |s| {
                            s.child(
                                div()
                                    .rounded(px(5.))
                                    .px(px(6.))
                                    .text_size(px(11.))
                                    .text_color(p.accent)
                                    .bg(p.tinted)
                                    .child(count.to_string()),
                            )
                        })
                    }),
            )
    }

    fn sidebar(&self, width: f32, p: Palette, cx: &mut Cx) -> Div {
        let filter = self.filter.read(cx).value().trim().to_lowercase();
        let filtered = !filter.is_empty() || self.sidebar_state.filters.active();
        let rows = self.workspace_rows(&filter, p, cx);
        let blank = rows.is_empty();
        let online = self.connection.online();
        col()
            .h_full()
            .w(px(width))
            .flex_shrink_0()
            .overflow_hidden()
            .bg(p.sidebar)
            .child(
                row()
                    .h(px(49.))
                    .flex_shrink_0()
                    .pl(px(if cfg!(target_os = "macos") { 88. } else { 18. }))
                    .pr(px(12.))
                    .gap(px(6.))
                    .on_mouse_down(MouseButton::Left, |e, w, _| {
                        if e.click_count == 2 {
                            w.zoom_window()
                        } else {
                            w.start_window_move()
                        }
                    })
                    .child(brand(p, 24.))
                    .child(title("Ait").text_size(px(16.)))
                    .child(spacer())
                    .child(tool(
                        "palette",
                        "command",
                        tr("Command palette"),
                        cx,
                        Self::command_palette,
                    )),
            )
            .child(self.side_navigation(p, cx))
            .child(rule(p))
            .child(
                row()
                    .px(px(16.))
                    .mt(px(13.))
                    .mb(px(6.))
                    .flex_shrink_0()
                    .child(
                        title(tr("Workspaces"))
                            .flex_1()
                            .text_color(p.sub)
                            .text_size(px(12.)),
                    )
                    .child(
                        tool(
                            "workspace-display",
                            "sliders-horizontal",
                            tr("Display preferences"),
                            cx,
                            Self::choose_workspace_view,
                        )
                        .size(px(23.))
                        .when(self.sidebar_state.filters.active(), |s| {
                            s.bg(p.tinted).text_color(p.accent)
                        }),
                    )
                    .when(self.scope().host_access(), |s| {
                        s.child(
                            tool(
                                "add-project",
                                "folder-plus",
                                tr("Add project"),
                                cx,
                                Self::add_project,
                            )
                            .size(px(23.)),
                        )
                    }),
            )
            .child(
                row()
                    .mx(px(12.))
                    .mb(px(8.))
                    .px(px(8.))
                    .h(px(29.))
                    .rounded(px(7.))
                    .border_1()
                    .border_color(p.edge)
                    .bg(p.bg.opacity(0.65))
                    .gap(px(4.))
                    .flex_shrink_0()
                    .child(icon("search", 13.).text_color(p.faint))
                    .child(
                        div().flex_1().min_w_0().child(
                            Input::new(&self.filter)
                                .appearance(false)
                                .px_0()
                                .text_size(px(12.)),
                        ),
                    )
                    .when(filtered, |s| {
                        s.child(
                            tool(
                                "clear-filter",
                                "x",
                                tr("Clear filters"),
                                cx,
                                Self::clear_workspace_filter,
                            )
                            .size(px(18.)),
                        )
                    }),
            )
            .child(
                col()
                    .id("workspace-list")
                    .track_scroll(&self.sidebar_state.scroll)
                    .overflow_y_scroll()
                    .flex_1()
                    .px(px(8.))
                    .pb(px(8.))
                    .children(rows)
                    .when(blank, |s| {
                        s.child(
                            muted(
                                p,
                                if !filtered {
                                    tr("No projects yet")
                                } else {
                                    tr("No matching workspaces")
                                },
                            )
                            .p(px(10.)),
                        )
                    }),
            )
            .child(rule(p))
            .child(
                row()
                    .px(px(11.))
                    .py(px(9.))
                    .gap(px(2.))
                    .flex_shrink_0()
                    .child(
                        clickable("hosts", self.connection.host(), cx, Self::host_picker)
                            .flex_1()
                            .px(px(7.))
                            .h(px(32.))
                            .gap(px(8.))
                            .hover(move |s| s.bg(p.hover))
                            .child(dot(if online { p.accent } else { p.danger }))
                            .child(title(self.connection.host()).text_size(px(12.)))
                            .child(icon("chevrons-up-down", 12.).text_color(p.faint)),
                    )
                    .when(self.scope().page(Page::Host), |s| {
                        s.child(tool(
                            "host-monitor",
                            "activity",
                            tr("Host monitor"),
                            cx,
                            |s, w, cx| s.show_page(Page::Host, w, cx),
                        ))
                    })
                    .child(tool(
                        "sidebar-shortcuts",
                        "keyboard",
                        tr("Keyboard shortcuts"),
                        cx,
                        Self::show_shortcuts,
                    ))
                    .child(tool(
                        "settings",
                        "settings",
                        tr("Settings"),
                        cx,
                        |s, w, cx| s.show_page(Page::Settings, w, cx),
                    )),
            )
    }

    fn topbar(&self, sidebar: bool, panel: bool, p: Palette, cx: &mut Cx) -> Div {
        let in_work = self.page == Page::Workspace;
        row()
            .h(px(47.))
            .px(px(12.))
            .gap(px(8.))
            .flex_shrink_0()
            .border_b_1()
            .border_color(p.edge)
            .when(!sidebar && cfg!(target_os = "macos"), |s| s.pl(px(86.)))
            .when(self.focus_mode.is_some(), |s| {
                s.child(
                    tool(
                        "exit-focus",
                        "panels-top-left",
                        tr("Exit focus mode"),
                        cx,
                        Self::toggle_focus,
                    )
                    .bg(p.hover),
                )
            })
            .child(tool(
                "sidebar",
                "panel-left",
                tr("Toggle sidebar"),
                cx,
                Self::toggle_sidebar,
            ))
            .child(
                row()
                    .flex_1()
                    .gap(px(8.))
                    .h_full()
                    .on_mouse_down(MouseButton::Left, |event, w, _| {
                        if event.click_count == 2 {
                            w.zoom_window()
                        } else {
                            w.start_window_move()
                        }
                    })
                    .when_some(self.workspace().filter(|_| in_work), |s, ws| {
                        s.child(title(ws.title().to_owned()).text_size(px(14.)))
                            .child(muted(p, ws.project_display_name.clone()))
                            .when(self.previous_width > 620., |s| {
                                s.children(
                                    ws.labels.iter().take(2).map(|label| self.label_chip(label)),
                                )
                            })
                            .child(tool(
                                "menu",
                                "ellipsis",
                                tr("Workspace actions"),
                                cx,
                                |s, w, cx| s.workspace_menu(&s.workspace.clone(), w, cx),
                            ))
                    })
                    .when(!in_work, |s| {
                        s.child(title(
                            PAGES
                                .iter()
                                .find(|(page, _, _)| *page == self.page)
                                .map_or("Ait", |(_, name, _)| tr(name)),
                        ))
                    }),
            )
            .when(in_work && self.workspace().is_some(), |s| {
                s.when_some(
                    self.workspace().filter(|ws| ws.project_kind == "git"),
                    |s, ws| {
                        s.child(
                            clickable(
                                "branch",
                                format!("{} · {}", tr("Git actions"), ws.branch()),
                                cx,
                                Self::git_menu,
                            )
                            .h(px(28.))
                            .max_w(px(210.))
                            .px(px(8.))
                            .gap(px(6.))
                            .text_size(px(12.))
                            .text_color(p.sub)
                            .border_1()
                            .border_color(p.edge)
                            .hover(move |s| s.bg(p.hover))
                            .child(icon("git-branch", 14.))
                            .child(line(if ws.branch().is_empty() {
                                "Git".into()
                            } else {
                                ws.branch().to_owned()
                            }))
                            .child(icon("chevron-down", 12.)),
                        )
                    },
                )
                .when(
                    self.browser_available() && self.previous_width > 575.,
                    |s| {
                        s.child(tool(
                            "browser",
                            "globe",
                            tr("New browser tab"),
                            cx,
                            Self::new_browser,
                        ))
                    },
                )
                .child(tool(
                    "new-terminal",
                    "terminal",
                    tr("New terminal"),
                    cx,
                    Self::new_terminal,
                ))
                .child(tool(
                    "notepad",
                    "notebook-pen",
                    tr("Shared notepad"),
                    cx,
                    |s, w, cx| s.open_tab(Tab::Note, w, cx),
                ))
                .child(
                    tool(
                        "panel",
                        "panel-right",
                        tr("Toggle workspace panel"),
                        cx,
                        |s, w, cx| s.toggle_panel(s.panel, w, cx),
                    )
                    .when(panel, |s| s.bg(p.sidebar).text_color(p.ink)),
                )
            })
            .when(!in_work, |s| {
                s.child(tool(
                    "header-refresh",
                    "refresh-cw",
                    tr("Refresh"),
                    cx,
                    Self::refresh,
                ))
                .when(
                    self.workspace().is_some() || self.page == Page::Online,
                    |s| {
                        s.child(tool(
                            "back",
                            "x",
                            tr("Return to workspace"),
                            cx,
                            |s, w, cx| {
                                if s.workspace().is_none() && !s.dir.workspaces.rows.is_empty() {
                                    s.show_page(Page::Board, w, cx);
                                } else {
                                    s.show_page(Page::Workspace, w, cx);
                                }
                            },
                        ))
                    },
                )
            })
    }

    fn welcome(&self, p: Palette, cx: &mut Cx) -> Div {
        let online = self.connection.ready && self.connection.online();
        // Rechecking a missing host in the background must not move buttons
        // under the pointer or focus a different field.
        let needs_host = self.missing_local_host();
        let connecting = (self.connection.connecting && !needs_host)
            || (self.connection.online()
                && self.connection.error.is_none()
                && !self.connection.ready);
        col()
            .size_full()
            .items_center()
            .justify_center()
            .p(px(36.))
            .gap(px(12.))
            .child(brand(p, 74.))
            .child(
                title(if online {
                    tr("Add your first project")
                } else if connecting {
                    tr("Connecting to Ait…")
                } else {
                    tr("Welcome to Ait")
                })
                .text_size(px(24.)),
            )
            .child(
                div()
                    .max_w(px(420.))
                    .text_size(px(14.))
                    .text_color(p.sub)
                    .text_center()
                    .line_height(px(22.))
                    .child(if online {
                        tr("Choose a folder to start a workspace and run your first agent.").into()
                    } else if connecting {
                        self.connection.host()
                    } else if needs_host && cfg!(windows) {
                        tr("Connect to a computer running Ait.").into()
                    } else if needs_host
                        && self.connection.error.as_deref() == Some(crate::host::NO_DAEMON)
                    {
                        tr(crate::host::NO_DAEMON).into()
                    } else if needs_host {
                        tr(crate::host::NO_TOKEN).into()
                    } else {
                        self.connection
                            .error
                            .clone()
                            .unwrap_or_else(|| tr("Connect to a computer running Ait.").into())
                    }),
            )
            .child(
                col()
                    .w(px(304.))
                    .gap(px(9.))
                    .mt(px(12.))
                    .when(online, |s| {
                        s.child(
                            primary("welcome-folder", tr("Open folder"), cx, Self::add_project)
                                .h(px(40.)),
                        )
                        .child(
                            button(
                                "welcome-project",
                                tr("More project options"),
                                cx,
                                Self::new_workspace,
                            )
                            .h(px(38.)),
                        )
                    })
                    .child(
                        button(
                            "welcome-online",
                            tr("Online service"),
                            cx,
                            Self::show_online,
                        )
                        .h(px(38.)),
                    )
                    .when(!online, |s| {
                        s.when(!connecting && needs_host, |s| {
                            s.child(
                                primary("direct", tr("Connect to host"), cx, Self::direct_host)
                                    .h(px(40.)),
                            )
                            .when(!cfg!(windows), |s| {
                                s.child(
                                    button("retry", tr("Retry connection"), cx, Self::connect)
                                        .h(px(38.)),
                                )
                            })
                        })
                        .when(connecting || !needs_host, |s| {
                            s.when(!connecting, |s| {
                                s.child(
                                    primary("retry", tr("Retry connection"), cx, Self::connect)
                                        .h(px(40.)),
                                )
                            })
                            .child(
                                button("direct", tr("Connect to host"), cx, Self::direct_host)
                                    .h(px(38.)),
                            )
                        })
                        .when(
                            self.local()
                                && !cfg!(windows)
                                && std::env::var_os("AIT_SERVER_LISTEN").is_none(),
                            |s| {
                                s.child(button(
                                    "welcome-listen",
                                    tr("Daemon listen settings…"),
                                    cx,
                                    Self::listen_settings,
                                ))
                            },
                        )
                        .when(
                            !self.local() && std::env::var_os("AIT_GPUI_URL").is_none(),
                            |s| {
                                s.child(button("local", tr("Use local host"), cx, |s, w, cx| {
                                    s.change_host(Target::Local, w, cx)
                                }))
                            },
                        )
                    }),
            )
    }

    fn drag_bar(&self, side: Side, p: Palette, cx: &mut Cx) -> impl IntoElement {
        row()
            .id(("divider", side as usize))
            .w(px(5.))
            .mx(px(-2.))
            .h_full()
            .flex_shrink_0()
            .justify_center()
            .cursor(gpui::CursorStyle::ResizeLeftRight)
            .child(div().w_px().h_full().bg(p.edge))
            .when(self.dragging == Some(side), |s| s.bg(p.accent.opacity(0.2)))
            .hover(move |s| s.bg(p.accent.opacity(0.25)))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |s, _, _, cx| {
                    s.dragging = Some(side);
                    cx.stop_propagation();
                    cx.notify();
                }),
            )
    }

    fn drag(&mut self, event: &MouseMoveEvent, window: &mut Window, cx: &mut Cx) {
        if let Some(side) = self.dragging {
            let layout = self.layout(window);
            let mut prefs = self.services.prefs.borrow_mut();
            match side {
                Side::Between => {
                    let right_edge = layout.left + f32::from(layout.left > 0.) + layout.center;
                    prefs.split_width = (right_edge - f32::from(event.position.x) - 3.)
                        .clamp(310., (layout.center - 406.).clamp(310., 2400.));
                }
                Side::Left => prefs.sidebar = f32::from(event.position.x).clamp(195., 480.),
                Side::Bottom => {
                    prefs.split_height =
                        f32::from(window.viewport_size().height - event.position.y - px(28.))
                            .clamp(130., Self::max_split_height(window));
                }
                Side::Right => {
                    prefs.panel =
                        f32::from(window.viewport_size().width - event.position.x).clamp(230., 620.)
                }
            }
            cx.notify();
        }
    }

    fn max_split_height(window: &Window) -> f32 {
        (f32::from(window.viewport_size().height) - 385.).clamp(130., 1600.)
    }
    /// Keep the editor usable on narrower windows. Remember the requested
    /// orientation so that widening the window restores a side-by-side split.
    fn right_split_width(&self, center: f32) -> Option<f32> {
        self.preferred_split_width(center)
            .filter(|_| self.split_id().is_some())
    }
    fn preferred_split_width(&self, center: f32) -> Option<f32> {
        (self.page == Page::Workspace
            && self.focus_mode.is_none()
            && self.view().is_some_and(|v| v.split_right)
            && center >= 716.)
            .then(|| self.services.prefs.borrow().split_width.min(center - 406.))
    }
    fn split_bar(&self, right: bool, p: Palette, cx: &mut Cx) -> impl IntoElement {
        let side = if right { Side::Between } else { Side::Bottom };
        row()
            .id("terminal-divider")
            .test_support()
            .flex_shrink_0()
            .when(right, |s| {
                s.h_full()
                    .w(px(6.))
                    .cursor(gpui::CursorStyle::ResizeLeftRight)
            })
            .when(!right, |s| {
                s.w_full().h(px(6.)).cursor(gpui::CursorStyle::ResizeUpDown)
            })
            .bg(if self.dragging == Some(side) {
                p.accent
            } else {
                p.edge
            })
            .hover(move |s| s.bg(p.accent.opacity(0.65)))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |s, _, _, cx| {
                    s.dragging = Some(side);
                    cx.stop_propagation();
                    cx.notify();
                }),
            )
    }

    fn body(&self, window: &mut Window, cx: &mut Cx) -> AnyElement {
        let p = Palette::new(cx);
        if self.page != Page::Workspace {
            return self.page_view(window, cx);
        }
        if self.workspace().is_none() {
            return self.welcome(p, cx).into_any_element();
        }
        if self.focus_mode == Some(Pane::Split) && self.split_id().is_some() {
            return self.terminal_view(Pane::Split, window, cx);
        }
        let content = match self.tab() {
            Tab::New | Tab::Draft(_) | Tab::Agent(_) => self.chat_view(window, cx),
            Tab::Bot => self.bot_view(p, cx).into_any_element(),
            Tab::WorkspaceSettings => self.workspace_settings_view(p, cx),
            Tab::Terminal(_) => self.terminal_view(Pane::Main, window, cx),
            Tab::File(_) | Tab::Note => self.document_view(cx),
            Tab::Changes(path) => self.diff_view(path, cx),
            Tab::Browser(_) => self.browser_view(p, cx),
            Tab::Script(name) => self.script_view(name, cx),
        };
        let preferred = self.preferred_split_width(self.layout(window).center);
        let width = preferred.filter(|_| self.split_id().is_some());
        let height = self
            .services
            .prefs
            .borrow()
            .split_height
            .min(Self::max_split_height(window));
        let font_size = px(self.services.prefs.borrow().code_size);
        let mut panes = div()
            .flex()
            .w_full()
            .flex_1()
            .min_h(px(0.))
            .overflow_hidden()
            .when(width.is_none(), |s| s.flex_col())
            .child(
                col()
                    .flex_1()
                    .min_h(px(0.))
                    .min_w(px(0.))
                    .overflow_hidden()
                    .child(self.terminal_grids.measure(preferred, height, font_size))
                    .child(content),
            );
        if self.split_id().is_some() && self.focus_mode.is_none() {
            let shell = col()
                .overflow_hidden()
                .flex_shrink_0()
                .child(self.terminal_view(Pane::Split, window, cx));
            let shell = if let Some(width) = width {
                shell.h_full().w(px(width))
            } else {
                shell.w_full().h(px(height))
            };
            panes = panes
                .child(self.split_bar(width.is_some(), p, cx))
                .child(shell);
        }
        col()
            .size_full()
            .overflow_hidden()
            .child(self.tab_view(p, cx))
            .child(panes)
            .into_any_element()
    }

    fn status_bar(&self, p: Palette, cx: &mut Cx) -> Div {
        let online = self.connection.online();
        row()
            .h(px(25.))
            .px(px(12.))
            .gap(px(12.))
            .bg(p.raised)
            .text_size(px(11.5))
            .text_color(p.sub)
            .border_t_1()
            .border_color(p.edge)
            .flex_shrink_0()
            .child(
                clickable(
                    "connection-info",
                    if online {
                        self.connection.host()
                    } else {
                        tr("Offline").to_owned()
                    },
                    cx,
                    Self::host_picker,
                )
                .gap(px(6.))
                .h_full()
                .child(
                    icon(if online { "wifi" } else { "wifi-off" }, 12.).text_color(if online {
                        p.accent
                    } else {
                        p.orange
                    }),
                )
                .child(line(if !online {
                    tr("Offline").into()
                } else {
                    self.connection.host()
                })),
            )
            .when_some(self.connection.latency.filter(|_| online), |s, ms| {
                s.child(format!("{ms} ms"))
            })
            .when_some(
                self.workspace().filter(|_| self.page == Page::Workspace),
                |s, ws| s.child(line(ws.cwd.clone()).flex_1().text_color(p.faint)),
            )
            .child(spacer())
            .children(self.download_progress(p, cx))
            .when_some(self.document_location(cx), |s, (line, column)| {
                s.child(
                    clickable(
                        "goto-line",
                        format!("{} · {line}, {column}", tr("Go to line")),
                        cx,
                        Self::go_to_line,
                    )
                    .px(px(5.))
                    .h_full()
                    .hover(move |b| b.bg(p.hover))
                    .child(format!("Ln {line}, Col {column}")),
                )
            })
            .when_some(
                self.agent().filter(|_| self.page == Page::Workspace),
                |s, agent| {
                    s.child(line(provider_label(&agent.provider).to_string()))
                        .child(status(p, agent.status()))
                },
            )
            .child(
                clickable(
                    "version",
                    if self.scope().host_access() {
                        tr("Host monitor")
                    } else {
                        tr("Online service")
                    },
                    cx,
                    |s, w, cx| {
                        if s.scope().host_access() {
                            s.show_page(Page::Host, w, cx)
                        } else {
                            s.show_online(w, cx)
                        }
                    },
                )
                .h_full()
                .gap(px(5.))
                .child(icon("server", 12.))
                .child(line(
                    self.connection
                        .server
                        .as_ref()
                        .map(|s| format!("aitd {}", s.version))
                        .unwrap_or_default(),
                )),
            )
    }
}

impl Render for Desktop {
    fn render(&mut self, window: &mut Window, cx: &mut Cx) -> impl IntoElement {
        let p = Palette::new(cx);
        self.sync_terminal_theme(p.dark, window);
        let Layout {
            left,
            right,
            center,
        } = self.layout(window);
        let show_left = left > 0.;
        let show_right = right > 0.;
        let main = self
            .right_split_width(center)
            .map_or(center, |offset| center - offset - 6.);
        if main != self.previous_width {
            self.previous_width = main;
            if let Some(view) = self.view()
                && let Some(ix) = view.tabs.iter().position(|t| t == self.tab())
            {
                view.tab_scroll.scroll_to_item(ix);
            }
        }
        #[cfg(target_os = "macos")]
        self.sync_browser_layers();
        let loaded = self.connection.ready || self.page == Page::Online;
        let overlay = self.modal_view(window, cx);
        self.root(cx)
            .relative()
            .size_full()
            .flex()
            .flex_row()
            .overflow_hidden()
            .bg(p.bg)
            .text_color(p.ink)
            .text_size(px(13.5))
            .line_height(px(19.))
            .on_mouse_move(cx.listener(Self::drag))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|s, _, _, cx| {
                    if s.dragging.take().is_some() {
                        s.persist(cx);
                        cx.notify();
                    }
                }),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|s, _, _, _| s.connection.activity()),
            )
            .when(show_left && loaded, |s| {
                s.child(self.sidebar(left, p, cx))
                    .child(self.drag_bar(Side::Left, p, cx))
            })
            .child(
                col()
                    .h_full()
                    .flex_1()
                    .overflow_hidden()
                    .when(loaded, |s| {
                        s.child(self.topbar(show_left, show_right, p, cx))
                    })
                    .when(
                        loaded && !self.connection.online() && self.page != Page::Online,
                        |s| {
                            s.child(
                                row()
                                    .gap(px(12.))
                                    .px(px(14.))
                                    .py(px(6.))
                                    .bg(p.raised)
                                    .flex_shrink_0()
                                    .child(
                                        line(
                                            self.connection
                                                .error
                                                .clone()
                                                .unwrap_or_else(|| tr("Reconnecting…").into()),
                                        )
                                        .text_color(p.orange)
                                        .flex_1(),
                                    )
                                    .child(button("retry-offline", tr("Retry"), cx, Self::connect))
                                    .child(button(
                                        "switch-host",
                                        tr("Hosts"),
                                        cx,
                                        Self::host_picker,
                                    )),
                            )
                        },
                    )
                    .child(
                        row()
                            .w_full()
                            .flex_1()
                            .min_h_0()
                            .items_stretch()
                            .overflow_hidden()
                            .child(col().flex_1().overflow_hidden().child(if loaded {
                                self.body(window, cx)
                            } else {
                                self.welcome(p, cx).into_any_element()
                            }))
                            .when(loaded && show_right, |s| {
                                s.child(self.drag_bar(Side::Right, p, cx))
                                    .child(self.panel_view(right, cx))
                            }),
                    )
                    .when(loaded, |s| s.child(self.status_bar(p, cx))),
            )
            .when_some(self.notice.clone(), |s, (message, error, _)| {
                s.child(
                    row()
                        .absolute()
                        .bottom(px(if show_right { 90. } else { 35. }))
                        .left(px(left + 12.))
                        .right(px(12.))
                        .when(self.page == Page::Workspace, |s| s.justify_end())
                        .when(self.page != Page::Workspace, |s| s.justify_center())
                        .child(
                            row()
                                .occlude()
                                .bg(p.bg)
                                .rounded(px(9.))
                                .shadow_lg()
                                .border_1()
                                .border_color(p.edge)
                                .py(px(9.))
                                .pl(px(13.))
                                .pr(px(7.))
                                .max_w(px(460.))
                                .gap(px(9.))
                                .child(
                                    icon(
                                        if error {
                                            "circle-alert"
                                        } else {
                                            "circle-check"
                                        },
                                        16.,
                                    )
                                    .text_color(if error {
                                        p.danger
                                    } else {
                                        p.accent
                                    }),
                                )
                                .child(
                                    div()
                                        .min_w_0()
                                        .text_size(px(13.))
                                        .whitespace_normal()
                                        .id("notice-label")
                                        .role(if error {
                                            gpui::Role::Alert
                                        } else {
                                            gpui::Role::Status
                                        })
                                        .aria_label(label(&message, 360))
                                        .child(label(&message, 360)),
                                )
                                .child(
                                    tool("clear-notice", "x", tr("Dismiss"), cx, |s, _, _| {
                                        s.notice = None
                                    })
                                    .size(px(20.)),
                                ),
                        ),
                )
            })
            .children(overlay)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn width_budget_keeps_controls_reachable() {
        for width in [760., 800., 845., 846., 880., 900., 992., 1250., 2000.] {
            for side in [Side::Left, Side::Right] {
                let layout = Layout::fit(width, Some(480.), Some(620.), side);
                assert!(layout.center >= 390., "{layout:?}");
                assert!(layout.left > 0. || layout.right > 0.);
                assert_eq!(layout.left > 0., width >= 846. || side == Side::Left);
                assert_eq!(layout.right > 0., width >= 846. || side == Side::Right);
            }
        }
    }
}
