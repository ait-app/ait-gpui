//! Each visible terminal has a live stream. The daemon retains the PTY
//! and restores its ANSI state on tab changes and reconnects.
use super::*;
use gpui::{Pixels, Point, canvas};
use std::cell::Cell;
mod find;
mod input;
mod mouse;
mod profiles;
mod protocol;
use protocol::{Colors, Reports};
mod render;
pub(super) use render::LaunchGrids;
mod retained;
pub(super) use retained::RetainedTerminals;
mod split;
pub(super) use split::Pane;

pub(super) struct TerminalView {
    pub slot: Option<u8>,
    pub bound: Option<String>,
    pub focus: FocusHandle,
    pub exited: bool,
    parser: vt100::Parser<Reports>,
    measured: (u16, u16),
    geometry: Rc<Cell<Geometry>>,
    selection: Option<(usize, usize)>,
    dragging: bool,
    tracking: mouse::Tracking,
    marked: String,
    scroll_amount: f32,
    history_lines: usize,
    find: Option<find::Find>,
}
#[derive(Clone, Copy, Default)]
struct Geometry {
    bounds: Bounds<Pixels>,
    cell_w: f32,
    cell_h: f32,
}
impl Geometry {
    fn grid(self) -> (u16, u16) {
        let rows = (f32::from(self.bounds.size.height) / self.cell_h).floor() as u16;
        let cols = (f32::from(self.bounds.size.width) / self.cell_w).floor() as u16;
        let rows = rows.clamp(2, 200);
        (
            rows,
            cols.clamp(2, 500).min((50_000 / u32::from(rows)) as u16),
        )
    }
    fn point(self, row: u16, col: u16) -> Point<Pixels> {
        self.bounds.origin
            + point(
                px(self.cell_w * f32::from(col)),
                px(self.cell_h * f32::from(row)),
            )
    }
    fn index(self, at: Point<Pixels>, (rows, cols): (u16, u16)) -> usize {
        let offset = at - self.bounds.origin;
        let x = (f32::from(offset.x) / self.cell_w).floor() as u16;
        let y = (f32::from(offset.y) / self.cell_h).floor() as u16;
        usize::from(y.min(rows - 1)) * usize::from(cols) + usize::from(x.min(cols - 1))
    }
}

impl TerminalView {
    #[cfg(all(unix, feature = "ui-smoke"))]
    pub fn contents(&self) -> String {
        self.parser.screen().contents()
    }
    #[cfg(all(unix, feature = "ui-smoke"))]
    pub fn mouse_reporting(&self) -> bool {
        self.parser.screen().mouse_protocol_mode() == vt100::MouseProtocolMode::PressRelease
            && self.parser.screen().mouse_protocol_encoding() == vt100::MouseProtocolEncoding::Sgr
    }
    #[cfg(all(unix, feature = "ui-smoke"))]
    pub fn measured_size(&self) -> (u16, u16) {
        self.measured
    }
    #[cfg(all(unix, feature = "ui-smoke"))]
    pub fn size_matches(&self) -> bool {
        self.measured == self.parser.screen().size()
    }
    pub fn new(cx: &mut Cx) -> Self {
        Self {
            slot: None,
            bound: None,
            focus: cx.focus_handle(),
            exited: false,
            parser: vt100::Parser::new_with_callbacks(24, 80, 0, Reports::default()),
            history_lines: 0,
            find: None,
            measured: (24, 80),
            geometry: Default::default(),
            selection: None,
            dragging: false,
            tracking: Default::default(),
            marked: String::new(),
            scroll_amount: 0.,
        }
    }
    pub fn reset(&mut self) {
        self.find = None;
        self.slot = None;
        self.bound = None;
        self.exited = false;
        self.dragging = false;
        self.tracking = Default::default();
        self.selection = None;
        self.marked.clear();
        self.scroll_amount = 0.;
        self.parser = vt100::Parser::new_with_callbacks(
            self.measured.0,
            self.measured.1,
            self.history_lines,
            Reports::default(),
        );
    }
    pub fn resize(&mut self, rows: u16, cols: u16) {
        if rows > 0 && cols > 0 && (rows, cols) != self.parser.screen().size() {
            self.selection = None;
            self.parser.screen_mut().set_size(rows, cols);
            if let Some(find) = self.find.as_mut() {
                find.invalidate();
            }
        }
    }
    fn write(&mut self, restore: bool, data: &[u8], colors: Colors, live: bool) {
        if restore {
            self.tracking = Default::default();
            let (r, c) = self.parser.screen().size();
            let reports = std::mem::take(self.parser.callbacks_mut());
            self.parser = vt100::Parser::new_with_callbacks(r, c, self.history_lines, reports);
            self.selection = None;
        }
        self.parser.callbacks_mut().begin(colors, live);
        self.parser.process(data);
        if let Some(find) = self.find.as_mut() {
            find.invalidate();
        }
    }
    fn scroll(&mut self, by: isize) {
        let last = self.parser.screen().scrollback();
        self.parser
            .screen_mut()
            .set_scrollback(last.saturating_add_signed(by));
        self.selection = None;
    }
    fn selected_text(&self) -> Option<String> {
        let (a, b) = self.selection?;
        let screen = self.parser.screen();
        let cols = usize::from(screen.size().1);
        let mut result = String::new();
        let end = a.max(b);
        let mut line = String::new();
        for i in a.min(b)..=end {
            let y = (i / cols) as u16;
            let x = (i % cols) as u16;
            if let Some(cell) = screen.cell(y, x)
                && !cell.is_wide_continuation()
            {
                line.push_str(if cell.has_contents() {
                    cell.contents()
                } else {
                    " "
                });
            }
            if i == end || i % cols == cols - 1 {
                result.push_str(line.trim_end());
                line.clear();
                if i != end && !screen.row_wrapped(y) {
                    result.push('\n');
                }
            }
        }
        Some(result)
    }
}

impl Desktop {
    pub(super) fn terminal_list(&mut self, data: &Value, window: &mut Window, cx: &mut Cx) {
        if data["workspaceId"]
            .as_str()
            .is_some_and(|s| s != self.workspace)
            || data["cwd"].as_str().is_some_and(|s| s != self.cwd())
        {
            return;
        }
        let Ok(terminals) = serde_json::from_value::<Vec<Terminal>>(data["terminals"].clone())
        else {
            return;
        };
        let tabs = terminals
            .iter()
            .map(|t| Tab::Terminal(t.id.clone()))
            .collect::<Vec<_>>();
        self.reconcile_terminals(&tabs);
        let view = self.view_mut();
        view.terminals = terminals;
        let active = view.active.clone();
        let awaiting = std::mem::take(&mut view.awaiting_terminal);
        view.hidden
            .retain(|t| !matches!(t, Tab::Terminal(_)) || tabs.contains(t));
        // Keep a selected, exited terminal readable until it is closed.
        view.tabs.retain(|t| {
            !matches!(t, Tab::Terminal(_)) || tabs.contains(t) || !awaiting && t == &active
        });
        for tab in &tabs {
            if !view.tabs.contains(tab)
                && !view.hidden.contains(tab)
                && !matches!(tab,Tab::Terminal(id) if view.split_terminal.as_ref()==Some(id))
            {
                view.tabs.push(tab.clone());
            }
        }
        if awaiting
            && self.page == Page::Workspace
            && let Tab::Terminal(id) = &active
            && tabs.contains(&active)
        {
            self.attach_terminal(Pane::Main, id.clone(), true, window, cx);
        }
        if let Some(id) = self.split_id()
            && !tabs.contains(&Tab::Terminal(id.to_owned()))
        {
            if self.lower_terminal.bound.is_some() {
                self.release(Stream::LowerTerminal);
                self.lower_terminal.slot = None;
                self.lower_terminal.exited = true;
            } else {
                self.view_mut().split_terminal = None;
                self.remember_workspace(cx);
            }
        } else {
            self.restore_split(window, cx);
        }
        if matches!(active, Tab::Terminal(_)) && !tabs.contains(&active) {
            self.terminal.exited = true;
            self.terminal.slot = None;
            self.release(Stream::Terminal);
            if self.page == Page::Workspace && !self.views[&self.workspace].tabs.contains(&active) {
                self.open_tab(Tab::New, window, cx);
            }
        }
    }

    pub(super) fn new_terminal(&mut self, window: &mut Window, cx: &mut Cx) {
        if self.workspace().is_none() {
            let choices = self
                .dir
                .sorted()
                .into_iter()
                .map(|ws| {
                    let id = ws.id.clone();
                    Choice::new(
                        "folder",
                        ws.title(),
                        &ws.project_display_name,
                        move |s, w, cx| {
                            s.select_workspace(id.clone(), w, cx);
                            s.new_terminal(w, cx);
                        },
                    )
                })
                .collect::<Vec<_>>();
            if choices.is_empty() {
                self.new_workspace(window, cx);
            } else {
                self.picker("Open a terminal in…", choices, window, cx);
            }
            return;
        }
        self.create_terminal(json!({}));
    }
    fn create_terminal(&mut self, params: Value) {
        self.create_terminal_in(params, Pane::Main);
    }
    fn create_terminal_in(&mut self, params: Value, pane: Pane) {
        self.spawn_shell(self.workspace.clone(), params, Some(pane));
    }

    /// A workspace can finish provisioning after its progress dialog was
    /// dismissed. Use the requested workspace's actual host directory.
    pub(super) fn spawn_shell(&mut self, workspace: String, mut params: Value, pane: Option<Pane>) {
        let Some(ws) = self.dir.workspaces.rows.get(&workspace) else {
            self.fail("The terminal’s workspace is no longer available.");
            return;
        };
        params["cwd"] = json!(ws.cwd);
        params["workspaceId"] = json!(workspace);
        if self.page == Page::Workspace
            && self.workspace == workspace
            && let Some((rows, cols)) = pane.and_then(|pane| self.terminal_grids.get(pane))
        {
            params["size"] = json!({"rows":rows, "cols":cols});
        }
        let origin = (self.page, self.tab().clone());
        self.rpc("terminal.create", params, move |s, d, w, cx| {
            if let Ok(t) = serde_json::from_value::<Terminal>(d["terminal"].clone()) {
                if !s.scope().host_access() {
                    s.connection.guest_terminals.insert(t.id.clone());
                }
                if workspace != s.workspace
                    || pane.is_none()
                    || s.modal.is_some()
                    || s.page != origin.0
                    || s.tab() != &origin.1
                {
                    s.success("Terminal started in the background");
                    return;
                }
                let tab = Tab::Terminal(t.id.clone());
                let entries = &mut s.view_mut().terminals;
                if !entries.iter().any(|e| e.id == t.id) {
                    entries.push(t);
                }
                if let (Some(Pane::Split), Tab::Terminal(id)) = (pane, &tab) {
                    s.pin_terminal(id.clone(), w, cx);
                } else {
                    s.open_tab(tab, w, cx);
                }
            } else {
                s.fail("Ait did not return the new terminal.")
            }
        });
    }

    fn drives_terminal(&self, id: &str) -> bool {
        self.scope().host_access() || self.connection.guest_terminals.contains(id)
    }
    fn drives_pane(&self, pane: Pane) -> bool {
        self.terminal_id(pane)
            .is_some_and(|id| self.drives_terminal(id))
    }

    pub(super) fn attach_terminal(
        &mut self,
        pane: Pane,
        id: String,
        focus: bool,
        window: &mut Window,
        cx: &mut Cx,
    ) {
        if self.reattach_retained(pane, &id, focus, window, cx) {
            return;
        }
        if let Some(size) = self.terminal_grids.get(pane) {
            self.pty_mut(pane).measured = size;
        }
        let (r, c) = self.pty(pane).measured;
        let lines = self.services.prefs.borrow().scrollback;
        self.pty_mut(pane).history_lines = lines;
        self.pty_mut(pane).bound = Some(id.clone());
        // Restore at most the 500 lines offered by the host. The local
        // scrollback preference applies as live output arrives.
        let mut restore = json!({"mode":"visible-snapshot","scrollbackLines":lines.min(500)});
        if window.is_window_active() && self.drives_terminal(&id) {
            self.pty_mut(pane).resize(r, c);
            restore["size"] = json!({"rows":r,"cols":c});
        }
        if focus && self.modal.is_none() {
            self.pty(pane).focus.focus(window, cx);
        }
        self.subscribe(
            pane.stream(),
            "terminal.subscribe",
            json!({"terminalId":id,"restore":restore}),
            move |s, data, w, _| {
                if s.terminal_id(pane) != Some(id.as_str()) {
                    return;
                }
                let view = s.pty_mut(pane);
                view.slot = data["slot"].as_u64().and_then(|n| u8::try_from(n).ok());
                view.exited = false;
                if view.slot.is_none() {
                    s.fail("Ait did not return a terminal stream.");
                } else if w.is_window_active() {
                    s.fit_terminal(pane, s.pty(pane).focus.is_focused(w));
                }
            },
        );
    }

    pub(super) fn fit_terminal(&mut self, pane: Pane, claim: bool) {
        if !self.drives_pane(pane) {
            return;
        }
        let (rows, cols) = self.pty(pane).measured;
        if let (Some(client), Some(slot)) = (&self.connection.client, self.pty(pane).slot) {
            let payload = json!({"rows":rows,"cols":cols,"intent":if claim{"claim"}else{"update"}});
            match client.terminal(slot, true, payload.to_string().as_bytes()) {
                Err(e) => self.fail(e.to_string()),
                Ok(()) if claim => self.pty_mut(pane).resize(rows, cols),
                Ok(()) => {}
            }
        }
    }

    fn send_terminal(&mut self, pane: Pane, bytes: &[u8]) {
        if !self.drives_pane(pane) {
            self.fail("This terminal is read-only. Open a new terminal to run commands.");
            return;
        }
        self.connection.activity();
        if let Some(slot) = self.pty(pane).slot
            && let Some(client) = self.connection.client.as_ref()
            && self.page == Page::Workspace
        {
            if let Err(e) = client.terminal(slot, false, bytes) {
                self.fail(e.to_string());
            } else {
                let view = self.pty_mut(pane);
                view.parser.screen_mut().set_scrollback(0);
                view.selection = None;
            }
        } else {
            self.fail("This terminal is disconnected.");
        }
    }

    pub(super) fn terminal_choices(&self, id: &str) -> Vec<Choice> {
        if !self.drives_terminal(id) {
            return Vec::new();
        }
        let title = self
            .view()
            .and_then(|v| v.terminals.iter().find(|t| t.id == id))
            .map(|t| t.name().to_owned())
            .unwrap_or_default();
        let rename = id.to_owned();
        let kill = id.to_owned();
        vec![
            Choice::new("pencil", tr("Rename terminal"), "", move |s, w, cx| {
                let rename = rename.clone();
                s.form(
                    tr("Rename terminal"),
                    "",
                    tr("Rename"),
                    vec![Field::new(tr("Title"), tr("Terminal")).value(&title)],
                    w,
                    cx,
                    move |s, values, _, _| {
                        if values[0].trim().is_empty() {
                            return Err("Enter a title.".into());
                        }
                        s.rpc(
                            "terminal.rename",
                            json!({"terminalId":rename,"title":values[0].trim()}),
                            |s, _, _, _| s.success("Terminal renamed"),
                        );
                        Ok(())
                    },
                );
            }),
            Choice::new(
                "trash",
                "End terminal",
                "Stop the shell and its processes",
                move |s, w, cx| {
                    let id = kill.clone();
                    s.confirm(
                        "End terminal?",
                        "This will stop programs running in the terminal.",
                        "End terminal",
                        w,
                        cx,
                        move |s, _, _| {
                            let tab = Tab::Terminal(id.clone());
                            s.rpc(
                                "terminal.kill",
                                json!({"terminalId":id}),
                                move |s, _, w, cx| {
                                    if s.tab() == &tab {
                                        s.close_tab(tab, w, cx);
                                    }
                                },
                            );
                        },
                    );
                },
            )
            .danger(),
        ]
    }
}
