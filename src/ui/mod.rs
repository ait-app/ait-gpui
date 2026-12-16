//! One native GPUI window owns a view of one host. Windows share preferences
//! and the daemon process, but never share subscription IDs or keyboard focus.
mod alerts;
mod bot;
mod browser;
mod chat;
mod commands;
mod connection;
mod deep_link;
mod dialog;
mod external;
mod files;
mod images;
mod labels;
mod language;
mod math;
use language::tr;
mod navigation;
mod pages;
mod placement;
mod project_config;
mod project_icons;
mod projects;
mod saved_hosts;
#[cfg(all(unix, feature = "ui-smoke"))]
pub(crate) mod smoke;
mod style;
mod terminal;
#[cfg(target_os = "macos")]
mod tray;
mod workbench;

use std::{
    cell::{Cell, RefCell},
    collections::{BTreeMap, BTreeSet, HashMap},
    rc::Rc,
    time::{Duration, Instant},
};

use gpui::{
    AnyElement, App, Bounds, ClipboardItem, ElementId, Entity, FocusHandle, FontWeight, Hsla,
    KeyBinding, KeyDownEvent, Menu, MenuItem, MouseButton, ScrollHandle, SharedString, Task,
    TitlebarOptions, Window, WindowBounds, WindowOptions,
    base::TestSupportExt,
    component::{
        Theme, ThemeMode,
        input::{Editor, EditorState, Input, InputEvent, InputState, Textarea, TextareaState},
        text::TextView,
    },
    div, point,
    prelude::*,
    px, rgb, size,
};
use serde_json::{Value, json};
use tokio::runtime::Handle;

use crate::{
    host::{Endpoint, LocalDaemon, Target},
    launch::{AgentLink, Destination},
    model::*,
    transport::{Client, Event, Reply, Server},
};
use commands::Binding;
use connection::*;
use dialog::*;
use files::*;
use style::*;
use terminal::*;
use workbench::*;

type Cx<'a> = Context<'a, Desktop>;
type ActionFn = Rc<dyn Fn(&mut Desktop, &mut Window, &mut Cx)>;
type Callback = Box<dyn FnOnce(&mut Desktop, Reply, &mut Window, &mut Cx)>;

#[derive(Clone)]
struct Services {
    runtime: Handle,
    daemon: LocalDaemon,
    #[cfg(target_os = "macos")]
    tray: Rc<RefCell<Option<tray::Tray>>>,
    quit_choice: Rc<Cell<Option<bool>>>,
    delivered: Rc<RefCell<alerts::Delivered>>,
    credentials: Rc<saved_hosts::CredentialStore>,
    prefs: Rc<RefCell<Preferences>>,
    account: Rc<RefCell<Option<crate::online::Account>>>,
    windows: Rc<RefCell<Vec<gpui::WeakEntity<Desktop>>>>,
    #[cfg(feature = "ui-smoke")]
    ephemeral: bool,
}

pub fn run(runtime: Handle, daemon: LocalDaemon, mut destinations: Vec<Destination>) {
    let prefs = Preferences::load();
    daemon.configure(prefs.listen);
    let services = Services {
        runtime,
        daemon,
        #[cfg(target_os = "macos")]
        tray: Default::default(),
        quit_choice: Default::default(),
        delivered: Default::default(),
        credentials: Default::default(),
        prefs: Rc::new(RefCell::new(prefs)),
        windows: Default::default(),
        account: Default::default(),
        #[cfg(feature = "ui-smoke")]
        ephemeral: false,
    };
    let app = gpui::application().with_assets(gpui::assets::AllAssets);
    let (send, requests) = async_channel::bounded(32);
    app.on_open_urls(move |urls| {
        let allow_folders = crate::launch::local_folders();
        for destination in urls
            .iter()
            .filter_map(|raw| Destination::from_url(raw, allow_folders))
        {
            let _ = send.try_send(destination);
        }
    });
    #[cfg(target_os = "macos")]
    {
        let reopen = services.clone();
        app.on_reopen(move |cx| reopen.reveal(tray::Command::Show, cx));
    }
    app.run(move |cx| {
        cx.set_app_identity("dev.ait.gpui", "Ait GPUI");
        gpui::init(cx);
        language::apply(services.prefs.borrow().language, cx);
        commands::install(cx, &services.prefs.borrow());
        #[cfg(target_os = "macos")]
        services.install_tray(cx);
        apply_theme(services.prefs.borrow().appearance, None, cx);
        services.apply_typography(cx);
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                cx.quit()
            }
        })
        .detach();
        // NSApplication.terminate: may exit without returning to main.
        let runtime = services.runtime.clone();
        let local = services.daemon.clone();
        let account = services.account.clone();
        let windows = services.windows.clone();
        let prefs = services.prefs.clone();
        let quit_choice = services.quit_choice.clone();
        cx.on_app_quit(move |cx| {
            let mut running = false;
            for win in windows.borrow().iter().filter_map(|weak| weak.upgrade()) {
                win.update(cx, |s, _| {
                    running |= s.local() && s.dir.agents.rows.values().any(Agent::running);
                    s.save_preferences();
                });
            }
            if let Some(account) = account.borrow().as_ref() {
                account.logout();
            }
            let local = local.clone();
            // An OS-initiated quit can bypass both the menu and the
            // window close hook. Preserve any known running agents.
            let keep = quit_choice
                .get()
                .unwrap_or_else(|| prefs.borrow().keep_daemon || running);
            let cleanup = runtime.spawn(async move { local.finish(keep).await });
            async move {
                let _ = cleanup.await;
            }
        })
        .detach();
        while let Ok(destination) = requests.try_recv() {
            if !destinations.contains(&destination) {
                destinations.push(destination);
            }
        }
        if destinations.is_empty() {
            services.open(Target::startup(), None, cx);
        } else {
            for destination in destinations {
                services.open_at(Target::startup(), None, Some(destination), cx);
            }
        }
        let opener = services.clone();
        cx.spawn(async move |cx| {
            while let Ok(destination) = requests.recv().await {
                cx.update(|cx| {
                    opener.open_destination(destination, cx);
                    cx.activate(true);
                });
            }
        })
        .detach();
        cx.activate(true);
        #[cfg(all(unix, feature = "ui-smoke"))]
        if std::env::args_os().any(|a| a == "--window-smoke") {
            smoke::watch_native(services, cx);
        }
    })
}

fn apply_theme(appearance: Appearance, window: Option<&mut Window>, cx: &mut App) {
    match appearance {
        Appearance::System => Theme::sync_system_appearance(window, cx),
        Appearance::Light => Theme::change(ThemeMode::Light, window, cx),
        Appearance::Dark => Theme::change(ThemeMode::Dark, window, cx),
    }
}

impl Services {
    fn open(&self, target: Target, workspace: Option<String>, cx: &mut App) {
        self.open_at(target, workspace, None, cx);
    }

    fn open_at(
        &self,
        target: Target,
        workspace: Option<String>,
        destination: Option<Destination>,
        cx: &mut App,
    ) {
        let (bounds, display_id) = placement::restore(
            self.prefs.borrow().placement.as_ref(),
            !cx.windows().is_empty(),
            cx,
        );
        let options = WindowOptions {
            window_bounds: Some(bounds),
            display_id,
            titlebar: Some(TitlebarOptions {
                title: Some("Ait".into()),
                appears_transparent: cfg!(target_os = "macos"),
                traffic_light_position: cfg!(target_os = "macos")
                    .then_some(point(px(16.), px(16.))),
            }),
            window_min_size: Some(placement::minimum()),
            app_id: Some("dev.ait.gpui".into()),
            ..Default::default()
        };
        let services = self.clone();
        let opening = gpui::open_window(options, cx, move |window, cx| {
            cx.new(|cx| {
                let mut desktop = Desktop::new(services, target, workspace, window, cx);
                desktop.pending_destination = destination;
                desktop
            })
        });
        cx.spawn(async move |cx| {
            if let Err(err) = opening.await {
                eprintln!("Ait GPUI could not open a window. {err:#}");
                cx.update(|cx| {
                    if cx.windows().is_empty() {
                        cx.quit();
                    }
                });
            }
        })
        .detach();
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
enum Page {
    #[default]
    Workspace,
    Board,
    History,
    Search,
    Schedules,
    Usage,
    Settings,
    Host,
    Shares,
    Online,
}

#[derive(Default)]
struct Overview {
    board_project: Option<String>,
    board_oldest: bool,
    board_task: Option<String>,
    history: Vec<Value>,
    history_cursor: Option<String>,
    schedules: Vec<Value>,
    usage: Vec<Value>,
    ledger: Ledger,
    groups: Vec<Value>,
    stats_pending: bool,
    warming_samples: u8,
    stats: Value,
    status: Value,
    config: Value,
    config_recovery: BTreeMap<String, String>,
    publication: Value,
    publishing: bool,
    sessions: Vec<Value>,
    native_sessions: bool,
    request_generation: u64,
    shares: Vec<Value>,
    workspace_shares: Option<Result<Vec<Value>, String>>,
    share_request: uuid::Uuid,
    invitation: Option<(crate::online::Account, uuid::Uuid, String, String)>,
    loading: bool,
    query: String,
    error: Option<String>,
}

struct Desktop {
    services: Services,
    focus: FocusHandle,
    native_window: gpui::AnyWindowHandle,
    connection: Connection,
    dir: Directory,
    project_icons: project_icons::IconCache,
    catalog: Catalog,
    selection: Selection,
    workspace: String,
    pending_destination: Option<Destination>,
    launches: BTreeMap<String, projects::Launch>,
    views: BTreeMap<String, WorkspaceView>,
    page: Page,
    panel: Panel,
    focus_mode: Option<Pane>,
    sidebar_open: bool,
    panel_open: bool,
    compact_side: Side,
    previous_width: f32,
    dragging: Option<Side>,
    collapsed: BTreeSet<String>,
    sidebar_state: navigation::SidebarState,
    filter: Entity<InputState>,
    composer: Entity<TextareaState>,
    completion: Option<chat::Completion>,
    speech: Option<chat::Speech>,
    bot: bot::BotPage,
    draft_key: String,
    drafts: BTreeMap<String, Draft>,
    clear_after_archive: HashMap<String, Selection>,
    modified_drafts: BTreeSet<String>,
    resolving: BTreeSet<(String, String)>,
    layout_dirty: bool,
    timeline: Timeline,
    recent: chat::Recent,
    chat_scroll: gpui::ListState,
    expanded: BTreeSet<String>,
    terminal: TerminalView,
    lower_terminal: TerminalView,
    terminal_grids: LaunchGrids,
    retained: RetainedTerminals,
    transfer: Option<Transfer>,
    overview: Overview,
    search: Entity<InputState>,
    board_filter: Entity<InputState>,
    modal: Option<Modal>,
    notice: Option<(String, bool, Instant)>,
    checking_exit: Option<u32>,
    save_job: Option<Task<()>>,
    tick_job: Option<Task<()>>,
}

impl Desktop {
    fn new(
        services: Services,
        target: Target,
        workspace: Option<String>,
        window: &mut Window,
        cx: &mut Cx,
    ) -> Self {
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        let (sidebar_open, panel_open, submit) = {
            let settings = services.prefs.borrow();
            (
                settings.show_sidebar,
                settings.show_panel,
                settings.submit_on_enter,
            )
        };
        let filter = cx.new(|cx| InputState::new(window, cx).placeholder(tr("Filter workspaces")));
        let composer = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(2, 10)
                .placeholder(tr("Ask anything, or describe a task…"))
                .submit_on_enter(submit)
        });
        let board_filter =
            cx.new(|cx| InputState::new(window, cx).placeholder(tr("Filter tasks or workspaces")));
        cx.subscribe_in(&board_filter, window, |_, _, _: &InputEvent, _, cx| {
            cx.notify()
        })
        .detach();
        let search =
            cx.new(|cx| InputState::new(window, cx).placeholder(tr("Search conversations")));
        cx.subscribe_in(&filter, window, |_, _, _: &InputEvent, _, cx| cx.notify())
            .detach();
        cx.subscribe_in(&composer, window, Self::composer_event)
            .detach();
        cx.subscribe_in(&search, window, |this, _, event, window, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                this.load_history(false, window, cx);
            }
            cx.notify();
        })
        .detach();
        cx.observe_window_appearance(window, |this, window, cx| {
            if this.services.prefs.borrow().appearance == Appearance::System {
                apply_theme(Appearance::System, Some(window), cx);
                this.services.apply_typography(cx);
            }
        })
        .detach();
        Self::observe_language(window, cx);
        cx.observe_window_bounds(window, Self::observe_placement)
            .detach();
        cx.observe_window_activation(window, |this, window, cx| {
            this.presence(window);
            if window.is_window_active() {
                this.observe_placement(window, cx);
                this.on_active(window, cx);
            } else {
                this.stop_speech();
                this.save_preferences();
            }
        })
        .detach();
        let weak = cx.weak_entity();
        services.windows.borrow_mut().push(weak.clone());
        window.on_window_should_close(cx, move |window, cx| {
            weak.update(cx, |this, cx| {
                if this.hide_on_close(cx) || this.unsaved() || this.check_on_exit(false, cx) {
                    this.quit(false, window, cx);
                    false
                } else {
                    this.save_preferences();
                    true
                }
            })
            .unwrap_or(true)
        });
        cx.on_release(|this, _| {
            this.services
                .windows
                .borrow_mut()
                .retain(|v| v.upgrade().is_some());
            this.save_preferences();
        })
        .detach();
        let mut view = Self {
            services,
            focus,
            native_window: window.window_handle(),
            connection: Connection::new(target),
            dir: Default::default(),
            project_icons: Default::default(),
            catalog: Default::default(),
            selection: Default::default(),
            workspace: workspace.unwrap_or_default(),
            pending_destination: None,
            launches: BTreeMap::new(),
            views: BTreeMap::new(),
            page: Page::Workspace,
            panel: Panel::Changes,
            focus_mode: None,
            sidebar_open,
            panel_open,
            compact_side: Side::Left,
            previous_width: 0.,
            dragging: None,
            collapsed: Default::default(),
            sidebar_state: Default::default(),
            filter,
            composer,
            completion: None,
            speech: None,
            bot: Default::default(),
            draft_key: String::new(),
            drafts: Default::default(),
            clear_after_archive: Default::default(),
            modified_drafts: Default::default(),
            resolving: Default::default(),
            layout_dirty: false,
            timeline: Default::default(),
            recent: Default::default(),
            chat_scroll: chat::transcript_state(),
            expanded: Default::default(),
            terminal: TerminalView::new(cx),
            lower_terminal: TerminalView::new(cx),
            terminal_grids: Default::default(),
            retained: Default::default(),
            transfer: None,
            overview: Default::default(),
            search,
            board_filter,
            modal: None,
            notice: None,
            checking_exit: None,
            save_job: None,
            tick_job: None,
        };
        view.connect(window, cx);
        view.tick_job = Some(cx.spawn_in(window, async move |view, cx| {
            let mut tick = 0u64;
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                tick += 1;
                if view
                    .update_in(cx, |this, window, cx| this.tick(tick, window, cx))
                    .is_err()
                {
                    break;
                }
            }
        }));
        view
    }

    fn success(&mut self, message: impl Into<String>) {
        self.notice = Some((
            message.into(),
            false,
            Instant::now() + Duration::from_secs(4),
        ));
    }
    fn fail(&mut self, message: impl Into<String>) {
        self.notice = Some((
            message.into(),
            true,
            Instant::now() + Duration::from_secs(12),
        ));
    }
    fn copy(&mut self, value: String, cx: &mut Cx) {
        cx.write_to_clipboard(ClipboardItem::new_string(value));
        self.success("Copied to clipboard");
    }
    fn host_id(&self) -> &str {
        &self.connection.host_id
    }
    fn persist(&mut self, cx: &mut Cx) {
        self.layout_dirty = true;
        self.save_job = Some(cx.spawn(async move |view, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(350))
                .await;
            let _ = view.update(cx, |this, _| this.save_preferences());
        }));
    }
    fn save_preferences(&mut self) {
        // Closing or deactivating a stale window must not write another
        // window's older draft or replace its layout.
        if !self.layout_dirty && self.modified_drafts.is_empty() {
            return;
        }
        let result = {
            let mut prefs = self.services.prefs.borrow_mut();
            prefs.show_sidebar = self.sidebar_open;
            prefs.show_panel = self.panel_open;
            if !self.host_id().is_empty() {
                let state = prefs
                    .host_layouts
                    .entry(self.host_id().to_owned())
                    .or_default();
                for key in &self.modified_drafts {
                    let Some(draft) = self.drafts.get(key) else {
                        continue;
                    };
                    if draft.text.is_empty() {
                        state.drafts.remove(key);
                    } else {
                        state.drafts.insert(key.clone(), draft.text.clone());
                    }
                }
            }
            #[cfg(feature = "ui-smoke")]
            if self.services.ephemeral {
                Ok(())
            } else {
                prefs.save()
            }
            #[cfg(not(feature = "ui-smoke"))]
            prefs.save()
        };
        if let Err(error) = result {
            self.fail(format!("Cannot save preferences. {error}"));
        } else {
            self.modified_drafts.clear();
            self.layout_dirty = false;
        }
    }
}
