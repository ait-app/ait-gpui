mod keys;
mod layout;
use super::*;
use gpui::{
    Div, Focusable,
    component::input::{Copy, Cut, Paste, Redo, Replace, Search, SelectAll, Undo},
};
pub(super) use keys::Binding;

gpui::actions!(
    ait,
    [
        Quit,
        ShowShortcuts,
        Settings,
        NewWindow,
        OpenFolder,
        OpenInEditor,
        FindFile,
        NewWorkspace,
        NewAgent,
        NewBrowser,
        NewTerminal,
        SplitTerminal,
        SplitRight,
        CycleTheme,
        FocusMode,
        ToggleBoth,
        ShowFiles,
        ShowChanges,
        NextWorkspace,
        PreviousWorkspace,
        PinWorkspace,
        ArchiveWorkspace,
        CommandPalette,
        ToggleSidebar,
        TogglePanel,
        GoToLine,
        Save,
        CloseTab,
        Find,
        NextTab,
        PreviousTab,
        MoveTabLeft,
        MoveTabRight,
        Reload,
        TaskBoard,
        ShowAit,
        AccountUsage,
        Submit,
        NewTab,
        CloseWindow
    ]
);

pub(super) fn install(cx: &mut App, prefs: &Preferences) {
    macro_rules! key {
        ($binding:literal) => {
            if cfg!(target_os = "macos") {
                concat!("cmd-", $binding)
            } else {
                concat!("ctrl-", $binding)
            }
        };
    }
    cx.bind_keys([
        KeyBinding::new(key!("q"), Quit, None),
        KeyBinding::new(key!("f"), Search, Some("Ait")),
        KeyBinding::new(key!("alt-f"), Replace, Some("Ait")),
        KeyBinding::new(key!("enter"), Submit, Some("Ait")),
    ]);
    keys::install(cx, prefs);
}

pub(super) fn menus(cx: &mut App) {
    cx.set_menus([
        Menu::new("Ait").items([
            MenuItem::action(tr("Show Ait"), ShowAit),
            MenuItem::action(tr("Settings…"), Settings),
            MenuItem::action(tr("Keyboard Shortcuts…"), ShowShortcuts),
            MenuItem::separator(),
            MenuItem::action(tr("Quit Ait"), Quit),
        ]),
        Menu::new(tr("File")).items([
            MenuItem::action(tr("New Window"), NewWindow),
            MenuItem::action(tr("Open Folder…"), OpenFolder),
            MenuItem::action(tr("Open File…"), FindFile),
            MenuItem::action(tr("Open in Editor…"), OpenInEditor),
            MenuItem::action(tr("New Workspace…"), NewWorkspace),
            MenuItem::separator(),
            MenuItem::action(tr("New Tab"), NewTab),
            MenuItem::action(tr("New Agent"), NewAgent),
            MenuItem::action(tr("New Browser Tab"), NewBrowser),
            MenuItem::action(tr("New Terminal"), NewTerminal),
            MenuItem::action(tr("Split Terminal Down"), SplitTerminal),
            MenuItem::action(tr("Split Terminal Right"), SplitRight),
            MenuItem::separator(),
            MenuItem::action(tr("Save"), Save),
            MenuItem::action(tr("Close Tab"), CloseTab),
            MenuItem::action(tr("Close Window"), CloseWindow),
        ]),
        Menu::new(tr("Edit")).items([
            MenuItem::action(tr("Undo"), Undo),
            MenuItem::action(tr("Redo"), Redo),
            MenuItem::separator(),
            MenuItem::action(tr("Cut"), Cut),
            MenuItem::action(tr("Copy"), Copy),
            MenuItem::action(tr("Paste"), Paste),
            MenuItem::action(tr("Select All"), SelectAll),
            MenuItem::separator(),
            MenuItem::action(tr("Find…"), Search),
            MenuItem::action(tr("Replace in File…"), Replace),
            MenuItem::action(tr("Go to Line…"), GoToLine),
            MenuItem::action(tr("Search Conversations…"), Find),
        ]),
        Menu::new(tr("View")).items([
            MenuItem::action(tr("Command Palette…"), CommandPalette),
            MenuItem::action(tr("Task Board"), TaskBoard),
            MenuItem::action(tr("Account Usage"), AccountUsage),
            MenuItem::action(tr("Toggle Sidebar"), ToggleSidebar),
            MenuItem::action(tr("Toggle Workspace Panel"), TogglePanel),
            MenuItem::action(tr("Toggle Both Sidebars"), ToggleBoth),
            MenuItem::action(tr("Toggle Focus Mode"), FocusMode),
            MenuItem::action(tr("Cycle Theme"), CycleTheme),
            MenuItem::separator(),
            MenuItem::action(tr("Show Files"), ShowFiles),
            MenuItem::action(tr("Show Changes"), ShowChanges),
            MenuItem::action(tr("Previous Workspace"), PreviousWorkspace),
            MenuItem::action(tr("Next Workspace"), NextWorkspace),
            MenuItem::action(tr("Pin or Unpin Workspace"), PinWorkspace),
            MenuItem::action(tr("Archive Workspace…"), ArchiveWorkspace),
            MenuItem::separator(),
            MenuItem::action(tr("Next Tab"), NextTab),
            MenuItem::action(tr("Previous Tab"), PreviousTab),
            MenuItem::action(tr("Move Tab Left"), MoveTabLeft),
            MenuItem::action(tr("Move Tab Right"), MoveTabRight),
            MenuItem::action(tr("Refresh"), Reload),
        ]),
    ]);
}

impl Desktop {
    pub(super) fn root(&self, cx: &mut Cx) -> Div {
        div()
            .key_context("Ait")
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &Quit, window, cx| this.quit(true, window, cx)))
            .on_action(
                cx.listener(|this, _: &CloseWindow, window, cx| this.quit(false, window, cx)),
            )
            .when(self.modal.is_none(), |root| {
                root.on_action(
                    cx.listener(|this, _: &Settings, w, cx| this.show_page(Page::Settings, w, cx)),
                )
                .on_action(cx.listener(|this, _: &ShowShortcuts, w, cx| this.show_shortcuts(w, cx)))
                .on_action(cx.listener(|this, _: &NewWindow, _, cx| this.new_window(None, cx)))
                .on_action(cx.listener(|_, _: &ShowAit, w, cx| {
                    cx.activate(true);
                    w.activate_window();
                }))
                .on_action(cx.listener(|this, _: &AccountUsage, w, cx| {
                    cx.activate(true);
                    w.activate_window();
                    this.show_page(Page::Usage, w, cx);
                }))
                .on_action(cx.listener(|this, _: &OpenFolder, w, cx| this.add_project(w, cx)))
                .on_action(cx.listener(|this, _: &FindFile, w, cx| this.find_file(w, cx)))
                .on_action(cx.listener(|this, _: &OpenInEditor, w, cx| this.open_external(w, cx)))
                .on_action(cx.listener(|this, _: &NewWorkspace, w, cx| this.new_workspace(w, cx)))
                .on_action(cx.listener(|this, _: &NewAgent, w, cx| this.new_agent(w, cx)))
                .on_action(cx.listener(|this, _: &NewBrowser, w, cx| {
                    this.new_browser(w, cx);
                }))
                .on_action(
                    cx.listener(|this, _: &SplitTerminal, w, cx| this.arrange_split(false, w, cx)),
                )
                .on_action(
                    cx.listener(|this, _: &SplitRight, w, cx| this.arrange_split(true, w, cx)),
                )
                .on_action(cx.listener(|this, _: &CycleTheme, w, cx| this.cycle_theme(w, cx)))
                .on_action(cx.listener(|this, _: &FocusMode, w, cx| this.toggle_focus(w, cx)))
                .on_action(cx.listener(|this, _: &ToggleBoth, w, cx| this.toggle_both(w, cx)))
                .on_action(
                    cx.listener(|this, _: &ShowFiles, w, cx| {
                        this.reveal_panel(Panel::Files, w, cx)
                    }),
                )
                .on_action(cx.listener(|this, _: &ShowChanges, w, cx| {
                    this.reveal_panel(Panel::Changes, w, cx)
                }))
                .on_action(
                    cx.listener(|this, _: &NextWorkspace, w, cx| this.cycle_workspace(1, w, cx)),
                )
                .on_action(
                    cx.listener(|this, _: &PreviousWorkspace, w, cx| {
                        this.cycle_workspace(-1, w, cx)
                    }),
                )
                .on_action(cx.listener(|this, _: &PinWorkspace, _, _| {
                    this.toggle_pin(&this.workspace.clone())
                }))
                .on_action(cx.listener(|this, _: &ArchiveWorkspace, w, cx| {
                    this.ask_archive(&this.workspace.clone(), w, cx)
                }))
                .on_action(cx.listener(|this, _: &NewTerminal, w, cx| this.new_terminal(w, cx)))
                .on_action(cx.listener(|this, _: &NewTab, w, cx| this.tab_picker(w, cx)))
                .on_action(
                    cx.listener(|this, _: &CommandPalette, w, cx| this.command_palette(w, cx)),
                )
                .on_action(cx.listener(|this, _: &ToggleSidebar, w, cx| this.toggle_sidebar(w, cx)))
                .on_action(
                    cx.listener(|this, _: &TogglePanel, w, cx| {
                        this.toggle_panel(this.panel, w, cx)
                    }),
                )
                .on_action(cx.listener(|this, _: &GoToLine, w, cx| {
                    if !this.split_focused(w, cx) {
                        this.go_to_line(w, cx);
                    }
                }))
                .on_action(cx.listener(|this, _: &Save, w, cx| {
                    this.save_document(w, cx);
                }))
                .when(self.page == Page::Workspace, |root| {
                    root.capture_action(cx.listener(|this, _: &Search, w, cx| {
                        if this.split_focused(w, cx) {
                            this.find_terminal(Pane::Split, w, cx);
                        } else if matches!(this.tab(), Tab::Terminal(_)) {
                            this.find_terminal(Pane::Main, w, cx);
                        } else if matches!(this.tab(), Tab::Agent(_)) {
                            this.find_message(w, cx);
                        } else if matches!(this.tab(), Tab::Changes(_)) {
                            this.find_diff(w, cx);
                        } else if this.find_in_preview(cx) {
                            // Search stays in the read-only response.
                        } else {
                            cx.propagate();
                            return;
                        }
                        cx.stop_propagation();
                    }))
                })
                .on_action(cx.listener(|this, _: &Find, w, cx| this.show_page(Page::Search, w, cx)))
                .on_action(cx.listener(|this, _: &NextTab, w, cx| this.cycle_tab(1, w, cx)))
                .on_action(cx.listener(|this, _: &PreviousTab, w, cx| this.cycle_tab(-1, w, cx)))
                .on_action(cx.listener(|this, _: &MoveTabLeft, _, cx| {
                    this.move_tab(this.tab().clone(), -1, cx)
                }))
                .on_action(cx.listener(|this, _: &MoveTabRight, _, cx| {
                    this.move_tab(this.tab().clone(), 1, cx)
                }))
                .on_action(cx.listener(|this, _: &Reload, w, cx| this.refresh(w, cx)))
                .on_action(
                    cx.listener(|this, _: &TaskBoard, w, cx| this.show_page(Page::Board, w, cx)),
                )
            })
            .on_action(cx.listener(|this, _: &CloseTab, w, cx| {
                if this.modal.is_some() {
                    this.dismiss(w, cx);
                } else if this.split_focused(w, cx) {
                    this.close_split(w, cx);
                } else if this.page != Page::Workspace && this.workspace().is_some() {
                    this.show_page(Page::Workspace, w, cx);
                } else if this.page == Page::Workspace && this.workspace().is_some() {
                    this.close_tab(this.tab().clone(), w, cx);
                } else {
                    this.quit(false, w, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &Submit, w, cx| {
                if this.modal.is_some() {
                    this.accept_modal(w, cx);
                } else if this.page == Page::Workspace
                    && !this.split_focused(w, cx)
                    && matches!(
                        this.tab(),
                        Tab::Agent(_) | Tab::New | Tab::Draft(_) | Tab::Bot
                    )
                {
                    this.submit(w, cx);
                }
            }))
            .capture_key_down(cx.listener(|this, e: &KeyDownEvent, window, cx| {
                this.connection.activity();
                if this.modal.is_none() && this.navigation_key(&e.keystroke, window, cx) {
                    cx.stop_propagation();
                    window.prevent_default();
                    return;
                }
                if e.keystroke.modifiers == Default::default()
                    && this.composer.read(cx).focus_handle(cx).is_focused(window)
                    && this.completion_key(&e.keystroke.key, window, cx)
                {
                    cx.stop_propagation();
                    window.prevent_default();
                    return;
                }
                if e.keystroke.key == "tab"
                    && e.keystroke.modifiers == Default::default()
                    && this.composer.read(cx).focus_handle(cx).is_focused(window)
                    && this.accept_suggestion(window, cx)
                {
                    cx.stop_propagation();
                    window.prevent_default();
                    return;
                }
                if this.modal.is_none() {
                    if e.keystroke.modifiers == Default::default()
                        && this.terminal_find_key(&e.keystroke.key, window, cx)
                    {
                        cx.stop_propagation();
                        window.prevent_default();
                    }
                    return;
                }
                let handled = match e.keystroke.key.as_str() {
                    "escape" => {
                        this.dismiss(window, cx);
                        true
                    }
                    "tab"
                        if e.keystroke.modifiers
                            == (gpui::Modifiers {
                                shift: e.keystroke.modifiers.shift,
                                ..Default::default()
                            }) =>
                    {
                        this.move_form_focus(e.keystroke.modifiers.shift, window, cx)
                    }
                    "up" => this.move_modal(true, cx),
                    "down" => this.move_modal(false, cx),
                    "enter" if this.focus.is_focused(window) => {
                        this.accept_modal(window, cx);
                        true
                    }
                    _ => false,
                };
                if handled {
                    cx.stop_propagation();
                    window.prevent_default();
                }
            }))
    }

    pub(super) fn hide_on_close(&self, cx: &Cx) -> bool {
        #[cfg(target_os = "macos")]
        {
            self.services.tray.borrow().is_some() && cx.windows().len() == 1
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = cx;
            false
        }
    }

    pub(super) fn check_on_exit(&self, app: bool, cx: &mut Cx) -> bool {
        (app || cx.windows().len() == 1)
            && !self.services.prefs.borrow().keep_daemon
            && self.services.daemon.owned_pid().is_some()
    }

    pub(super) fn quit(&mut self, app: bool, w: &mut Window, cx: &mut Cx) {
        if self.checking_exit.is_some() {
            return;
        }
        self.save_preferences();
        if !app && self.hide_on_close(cx) {
            cx.hide();
            return;
        }
        if self.check_on_exit(app, cx)
            && let Some((pid, endpoint)) = self.services.daemon.owned_endpoint()
        {
            self.checking_exit = Some(pid);
            self.reader(
                "Checking local activity…",
                "Checking agents and terminals before closing.",
                vec![],
                w,
                cx,
            );
            let task = self
                .services
                .runtime
                .spawn(crate::transport::busy(endpoint));
            cx.spawn_in(w, async move |view, cx| {
                let busy = task.await.map_err(anyhow::Error::from).and_then(|r| r);
                let _ = view.update_in(cx, |s, w, cx| {
                    if s.checking_exit != Some(pid) {
                        return;
                    }
                    s.dismiss(w, cx);
                    if s.services.daemon.owned_pid() != Some(pid) {
                        s.fail("The daemon changed while checking for work. Try closing again.");
                    } else if matches!(busy, Ok(false)) || !s.check_on_exit(app, cx) {
                        s.confirm_close(app, None, w, cx);
                    } else {
                        s.busy_exit(app, busy.is_err(), w, cx);
                    }
                });
            })
            .detach();
        } else {
            self.confirm_close(app, None, w, cx);
        }
    }

    pub(super) fn busy_exit(&mut self, app: bool, unknown: bool, window: &mut Window, cx: &mut Cx) {
        let title = if unknown {
            "Local activity could not be checked"
        } else {
            "Work is still running"
        };
        self.reader(
            title,
            "Stopping the local daemon may interrupt agents or running commands. You can leave it running for this session and reconnect later.",
            vec![
                Choice::new("x", tr("Cancel"), "", |_, _, _| {}),
                Choice::new("server", "Keep running and quit", "", move |s, w, cx| s.confirm_close(app, Some(true), w, cx)),
                Choice::new("square", "Stop daemon and quit", "", move |s, w, cx| s.confirm_close(app, Some(false), w, cx)).danger(),
            ],
            window,
            cx,
        );
    }

    fn confirm_close(
        &mut self,
        app: bool,
        retention: Option<bool>,
        window: &mut Window,
        cx: &mut Cx,
    ) {
        let elsewhere = app
            && self
                .services
                .windows
                .borrow()
                .iter()
                .filter_map(|v| v.upgrade())
                .any(|view| view.entity_id() != cx.entity_id() && view.read(cx).unsaved());
        let close = move |s: &mut Self, window: &mut Window, cx: &mut Cx| {
            if app || cx.windows().len() == 1 {
                s.services.quit_choice.set(retention);
            }
            if app {
                cx.quit()
            } else {
                window.remove_window()
            }
        };
        if self.unsaved() || elsewhere {
            let detail = if elsewhere {
                "Another window has unsaved changes. Quitting will discard edits in every window."
            } else {
                "You have unsaved work. This can include edits, pending messages, workspace requests, downloads, review comments, unsaved bot memory, attachments or custom instructions."
            };
            self.confirm(
                "Discard unsaved edits?",
                detail,
                "Discard and close",
                window,
                cx,
                close,
            );
        } else {
            close(self, window, cx);
        }
    }

    pub(super) fn toggle_sidebar(&mut self, window: &mut Window, cx: &mut Cx) {
        self.sidebar_open = self.layout(window).left == 0.;
        self.focus_mode = None;
        self.compact_side = Side::Left;
        self.persist(cx);
        cx.notify();
    }

    pub(super) fn new_window(&self, workspace: Option<String>, cx: &mut Cx) {
        self.services
            .open(self.connection.target.clone(), workspace, cx);
    }

    fn cycle_tab(&mut self, by: isize, window: &mut Window, cx: &mut Cx) {
        if let Some(view) = self.view()
            && !view.tabs.is_empty()
        {
            let i = view
                .tabs
                .iter()
                .position(|t| t == self.tab())
                .unwrap_or_default();
            let next = (i as isize + by).rem_euclid(view.tabs.len() as isize) as usize;
            self.open_tab(view.tabs[next].clone(), window, cx);
        }
    }

    pub(super) fn refresh(&mut self, window: &mut Window, cx: &mut Cx) {
        if !self.connection.ready || !self.connection.online() {
            self.connect(window, cx);
            return;
        }
        if self.page == Page::Workspace {
            self.load_panel();
            self.load_providers(false);
            match self.tab() {
                Tab::Agent(_) => self.load_timeline(false),
                Tab::Bot => self.refresh_bot(),
                Tab::WorkspaceSettings => self.open_workspace_settings(window, cx),
                Tab::File(_) | Tab::Note => self.reload_document(window, cx),
                Tab::Terminal(id) => self.open_tab(Tab::Terminal(id.clone()), window, cx),
                Tab::Browser(_) => self.browser_action(browser::Action::Reload, window, cx),
                Tab::Script(name) => self.load_script_run(name.clone()),
                Tab::Changes(_) | Tab::New | Tab::Draft(_) => {}
            }
        } else if self.page == Page::Board {
            self.connect(window, cx);
        } else {
            self.show_page(self.page, window, cx);
        }
    }

    pub(super) fn command_palette(&mut self, window: &mut Window, cx: &mut Cx) {
        let mut choices = Vec::new();
        if self.scope().host_access() {
            choices.push(Choice::new(
                "folder-plus",
                tr("Add project"),
                self.key_hint(Binding::OpenFolder),
                Self::add_project,
            ));
        }
        if self.scope() != Scope::Workspace {
            choices.push(Choice::new(
                "plus",
                tr("New workspace"),
                self.key_hint(Binding::NewWorkspace),
                Self::new_workspace,
            ));
        }
        choices.extend([
            Choice::new(
                "panels-top-left",
                tr("New window"),
                self.key_hint(Binding::NewWindow),
                |s, _, cx| s.new_window(None, cx),
            ),
            Choice::new(
                "link",
                tr("Open agent link…"),
                "Go to a conversation on this host",
                Self::link_dialog,
            ),
            Choice::new(
                "panel-left",
                tr("Toggle sidebar"),
                self.key_hint(Binding::ToggleSidebar),
                Self::toggle_sidebar,
            ),
            Choice::new(
                "keyboard",
                tr("Keyboard shortcuts"),
                self.key_hint(Binding::ShowShortcuts),
                Self::show_shortcuts,
            ),
            Choice::new(
                "refresh-cw",
                tr("Refresh"),
                self.key_hint(Binding::Reload),
                Self::refresh,
            ),
        ]);
        choices.push(Choice::new(
            "sun",
            tr("Cycle theme"),
            self.key_hint(Binding::CycleTheme),
            Self::cycle_theme,
        ));
        if self.workspace().is_some() {
            if self.page == Page::Workspace {
                choices.push(Choice::new(
                    "panels-top-left",
                    if self.focus_mode.is_some() {
                        tr("Exit focus mode")
                    } else {
                        tr("Enter focus mode")
                    },
                    self.key_hint(Binding::FocusMode),
                    Self::toggle_focus,
                ));
                choices.push(Choice::new(
                    "panel-left",
                    tr("Toggle both sidebars"),
                    self.key_hint(Binding::ToggleBoth),
                    Self::toggle_both,
                ));
            }
            if self.local() {
                choices.push(Choice::new(
                    "external-link",
                    tr("Open in editor…"),
                    self.key_hint(Binding::OpenInEditor),
                    Self::open_external,
                ));
            }
            if self.supports("project.config.read") {
                choices.push(Choice::new(
                    "settings",
                    tr("Project settings"),
                    "Edit ait.json",
                    Self::workspace_settings,
                ));
            }
            if self.document_location(cx).is_some() {
                choices.push(Choice::new(
                    "list-ordered",
                    tr("Go to line"),
                    self.key_hint(Binding::GoToLine),
                    Self::go_to_line,
                ));
            }
            choices.extend(self.tab_choices());
        } else {
            choices.push(Choice::new(
                "square-pen",
                tr("New agent"),
                self.key_hint(Binding::NewAgent),
                Self::new_agent,
            ));
        }
        for &(page, name, symbol) in navigation::PAGES {
            if !self.scope().page(page) {
                continue;
            }
            choices.push(Choice::new(
                symbol,
                tr(name),
                tr("View"),
                move |s, w, cx| s.show_page(page, w, cx),
            ));
        }
        choices.extend(self.dir.sorted().into_iter().map(|ws| {
            let id = ws.id.clone();
            Choice::new(
                "folder-git-2",
                ws.title(),
                ws.project_display_name.clone(),
                move |s, w, cx| s.select_workspace(id.clone(), w, cx),
            )
        }));
        choices.extend(
            self.dir
                .agents
                .rows
                .values()
                .filter(|a| {
                    a.workspace_id
                        .as_ref()
                        .is_some_and(|id| id != &self.workspace)
                })
                .map(|a| {
                    let id = a.id.clone();
                    Choice::new(
                        "message-square",
                        a.name(),
                        provider_label(&a.provider),
                        move |s, w, cx| s.open_agent(&id, w, cx),
                    )
                }),
        );
        self.picker(
            tr("Go to a workspace, agent, or command"),
            choices,
            window,
            cx,
        );
    }
}
