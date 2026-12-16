//! A macOS status item with a compact, in-memory usage snapshot. GPUI owns
//! the actions, focus and quit guards. One connected window per host polls
//! the daemon cache and no account credentials enter the native menu.
use super::*;
use anyhow::{Context as _, Result};
use chrono::{DateTime, Utc};
use objc2::{AnyThread, MainThreadMarker, rc::Retained};
use objc2_app_kit::{
    NSApplication, NSImage, NSMenu, NSMenuItem, NSStatusBar, NSStatusItem,
    NSVariableStatusItemLength,
};
use objc2_foundation::{NSCopying, NSData, NSSize, NSString};
use uuid::Uuid;

#[derive(Clone, Copy)]
pub(super) enum Command {
    Show,
    Usage,
    Quit,
}

const REFRESH: Duration = Duration::from_secs(90);
const MAX_AGE: i64 = 10 * 60;

struct Limits {
    name: String,
    last_request: Instant,
    revision: Uuid,
    lines: Vec<Limit>,
}

struct Limit {
    text: String,
    expires: i64,
}

pub(super) struct Tray {
    item: Retained<NSStatusItem>,
    menu: Retained<NSMenu>,
    actions: Vec<Retained<NSMenuItem>>,
    hosts: BTreeMap<String, Limits>,
    rendered: Vec<String>,
}

fn timestamp_at(v: &Value) -> Option<i64> {
    DateTime::parse_from_rfc3339(v.as_str()?)
        .ok()
        .map(|d| d.timestamp())
}

fn window_name(window: &Value) -> &'static str {
    match window["shortLabel"].as_str().or(window["id"].as_str()) {
        Some("5h" | "five_hour") => "5h",
        Some("day" | "daily" | "24h") => "Day",
        Some("wk" | "weekly" | "7d" | "seven_day") => "Week",
        Some("mo" | "monthly" | "30d") => "Month",
        _ => "Limit",
    }
}

fn summarize(providers: &[Value], now: i64) -> Vec<Limit> {
    let mut lines = Vec::new();
    for provider in providers
        .iter()
        .filter(|p| p["status"] == "available")
        .take(16)
    {
        let name = match provider["providerId"].as_str() {
            Some(
                id @ ("codex" | "claude" | "minimax" | "opencode" | "pi" | "deepseek-harness"
                | "antigravity" | "omp"),
            ) => provider_label(id),
            _ => tr("Provider"),
        };
        let at = timestamp_at(&provider["successfulAt"])
            .or_else(|| timestamp_at(&provider["fetchedAt"]))
            .unwrap_or(now);
        let fresh_until = at.min(now).saturating_add(MAX_AGE);
        for window in array(provider, "windows").iter().take(5) {
            let Some(remaining) = window["remainingPct"]
                .as_f64()
                .or_else(|| window["usedPct"].as_f64().map(|v| 100.0 - v))
            else {
                continue;
            };
            let remaining = remaining.clamp(0., 100.);
            let expires = timestamp_at(&window["resetsAt"])
                .unwrap_or(fresh_until)
                .min(fresh_until);
            let period = window_name(window);
            lines.push(Limit {
                text: format!("{name}   ·   {period}   ·   {remaining:.0}% left"),
                expires,
            });
        }
    }
    lines
}

fn mark() -> Result<Retained<NSImage>> {
    let tree = resvg::usvg::Tree::from_str(
        include_str!("../../assets/ait-mark.svg"),
        &resvg::usvg::Options::default(),
    )?;
    let mut pixels = resvg::tiny_skia::Pixmap::new(42, 30).context("Ait icon size")?;
    let scale = 42. / tree.size().width();
    resvg::render(
        &tree,
        resvg::tiny_skia::Transform::from_scale(scale, scale),
        &mut pixels.as_mut(),
    );
    let data = NSData::with_bytes(&pixels.encode_png()?);
    let icon = NSImage::initWithData(NSImage::alloc(), &data).context("Ait menu icon")?;
    icon.setSize(NSSize::new(21., 15.));
    icon.setTemplate(true);
    Ok(icon)
}

impl Tray {
    fn create() -> Result<Self> {
        let mtm = MainThreadMarker::new().context("Menu bar needs the main thread")?;
        let main = NSApplication::sharedApplication(mtm)
            .mainMenu()
            .context("Application menu")?;
        let mut actions = vec![];
        for action in Self::titles() {
            // A copied NSMenuItem retains GPUI's selector, key binding and
            // command tag. No separate action dispatcher or delegate is needed.
            let original = (0..main.numberOfItems())
                .find_map(|index| {
                    main.itemAtIndex(index)?
                        .submenu()?
                        .itemWithTitle(&NSString::from_str(action))
                })
                .with_context(|| format!("Menu item {action}"))?;
            actions.push(original.copy());
        }
        let menu = NSMenu::new(mtm);
        menu.setAutoenablesItems(false);
        let image = mark()?;
        let status = NSStatusBar::systemStatusBar();
        let item = status.statusItemWithLength(NSVariableStatusItemLength);
        let Some(button) = item.button(mtm) else {
            status.removeStatusItem(&item);
            anyhow::bail!("The menu bar is unavailable.");
        };
        button.setImage(Some(&image));
        button.setToolTip(Some(&NSString::from_str("Ait GPUI")));
        item.setMenu(Some(&menu));
        let mut tray = Self {
            item,
            menu,
            actions,
            hosts: BTreeMap::new(),
            rendered: Vec::new(),
        };
        tray.render();
        Ok(tray)
    }

    fn titles() -> [&'static str; 3] {
        [tr("Show Ait"), tr("Account Usage"), tr("Quit Ait")]
    }
    pub(super) fn relabel(&mut self) {
        for (item, title) in self.actions.iter().zip(Self::titles()) {
            item.setTitle(&NSString::from_str(title));
        }
        self.rendered.clear();
        self.render();
    }

    fn render(&mut self) {
        let mut rows = Vec::new();
        let now = Utc::now().timestamp();
        for limits in self.hosts.values() {
            rows.push(limits.name.clone());
            let prev = rows.len();
            for line in limits.lines.iter().filter(|l| l.expires > now) {
                rows.push(format!("    {}", line.text));
            }
            if rows.len() == prev {
                rows.push(if limits.lines.is_empty() {
                    "    No current limits".into()
                } else {
                    "    Limits need a refresh".into()
                });
            }
        }
        if rows.is_empty() {
            rows.push("Connect a host to view limits".into());
        }
        if self.rendered == rows {
            return;
        }
        let Some(mtm) = MainThreadMarker::new() else {
            return;
        };
        self.menu.removeAllItems();
        self.menu.addItem(&self.actions[0]);
        self.menu.addItem(&NSMenuItem::separatorItem(mtm));
        for line in &rows {
            let row = NSMenuItem::new(mtm);
            row.setTitle(&NSString::from_str(line));
            row.setEnabled(false);
            self.menu.addItem(&row);
        }
        self.menu.addItem(&self.actions[1]);
        self.menu.addItem(&NSMenuItem::separatorItem(mtm));
        self.menu.addItem(&self.actions[2]);
        self.rendered = rows;
    }

    fn request(&mut self, host: &str, name: String) -> Option<Uuid> {
        if let Some(limits) = self.hosts.get(host)
            && limits.last_request.elapsed() < REFRESH
        {
            return None;
        }
        let revision = Uuid::new_v4();
        self.hosts
            .entry(host.to_owned())
            .and_modify(|l| {
                l.revision = revision;
                l.last_request = Instant::now();
            })
            .or_insert_with(|| Limits {
                name,
                last_request: Instant::now(),
                revision,
                lines: Vec::new(),
            });
        Some(revision)
    }

    pub(super) fn update(&mut self, id: &str, revision: Option<Uuid>, data: &[Value]) {
        if let Some(host) = self.hosts.get_mut(id)
            && revision.is_none_or(|r| r == host.revision)
        {
            host.revision = Uuid::new_v4();
            host.last_request = Instant::now();
            host.lines = summarize(data, Utc::now().timestamp());
            self.render();
        }
    }
}
impl Drop for Tray {
    fn drop(&mut self) {
        NSStatusBar::systemStatusBar().removeStatusItem(&self.item);
    }
}

impl Services {
    pub(super) fn install_tray(&self, cx: &mut App) {
        if self.prefs.borrow().menu_bar {
            match Tray::create() {
                Ok(menu) => *self.tray.borrow_mut() = Some(menu),
                Err(error) => eprintln!("Menu bar unavailable · {error}"),
            }
        }
        let binding = |action: Command| {
            let service = self.clone();
            move |cx: &mut App| {
                let service = service.clone();
                cx.defer(move |cx| service.reveal(action, cx));
            }
        };
        let show = binding(Command::Show);
        let usage = binding(Command::Usage);
        let quit = binding(Command::Quit);
        cx.on_action(move |_: &commands::ShowAit, cx| show(cx))
            .on_action(move |_: &commands::AccountUsage, cx| usage(cx))
            .on_action(move |_: &commands::Quit, cx| quit(cx));
        let service = self.clone();
        cx.spawn(async move |cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(5)).await;
                cx.update(|cx| service.poll_limits(cx));
            }
        })
        .detach();
    }

    fn poll_limits(&self, cx: &mut App) {
        if self.tray.borrow().is_none() {
            return;
        }
        let mut hosts = BTreeSet::new();
        let mut remotes = 0;
        for view in self
            .windows
            .borrow()
            .iter()
            .filter_map(|weak| weak.upgrade())
        {
            let s = view.read(cx);
            if !s.connection.online()
                || !s.connection.ready
                || !s.supports("provider.usage.list")
                || s.host_id().is_empty()
                || !hosts.insert(s.host_id().to_owned())
            {
                continue;
            }
            let host = s.host_id().to_owned();
            let name = if s.local() {
                tr("Local host").into()
            } else {
                remotes += 1;
                format!("Remote host {remotes}")
            };
            let revision = self
                .tray
                .borrow_mut()
                .as_mut()
                .and_then(|tray| tray.request(&host, name));
            if let Some(revision) = revision {
                view.update(cx, |s, _| {
                    s.request(
                        "provider.usage.list",
                        json!({"forceRefresh":false}),
                        move |s, reply, _, _| {
                            if s.host_id() == host
                                && let Ok(data) = checked(reply)
                                && let Some(tray) = s.services.tray.borrow_mut().as_mut()
                            {
                                tray.update(&host, Some(revision), array(&data, "providers"));
                            }
                        },
                    );
                });
            }
        }
        if let Some(tray) = self.tray.borrow_mut().as_mut() {
            tray.hosts.retain(|key, _| hosts.contains(key));
            tray.render();
        }
    }

    pub(super) fn reveal(&self, action: Command, cx: &mut App) {
        cx.activate(true);
        let active = cx.active_window();
        let target = self
            .windows
            .borrow()
            .iter()
            .filter_map(|v| v.upgrade())
            .max_by_key(|view| {
                let s = view.read(cx);
                (
                    matches!(action, Command::Usage) && s.supports("provider.usage.list"),
                    Some(s.native_window) == active,
                )
            });
        if let Some(view) = target {
            let handle = view.read(cx).native_window;
            let _ = cx.update_window(handle, |_, w, cx| {
                w.activate_window();
                view.update(cx, |s, cx| match action {
                    Command::Quit => s.quit(true, w, cx),
                    Command::Usage if s.modal.is_none() && s.scope().page(Page::Usage) => {
                        s.show_page(Page::Usage, w, cx)
                    }
                    _ => {}
                })
            });
        } else if matches!(action, Command::Quit) {
            cx.quit();
        } else {
            self.open(Target::startup(), None, cx);
        }
    }
}

impl Desktop {
    pub(super) fn set_tray(&mut self, enable: bool, cx: &mut Cx) {
        let tray = if enable {
            match Tray::create() {
                Ok(tray) => Some(tray),
                Err(error) => {
                    self.fail(format!("Menu bar unavailable · {error}"));
                    return;
                }
            }
        } else {
            None
        };
        *self.services.tray.borrow_mut() = tray;
        self.services.prefs.borrow_mut().menu_bar = enable;
        self.persist(cx);
        if enable {
            let service = self.services.clone();
            cx.defer(move |cx| service.poll_limits(cx));
        }
        cx.refresh_windows();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn menu_excludes_provider_identity_and_expires_at_window_reset() {
        let now = 1_800_000_000;
        let rows = summarize(
            &[
                json!({"providerId":"codex","displayName":"private", "accountLabel":"private", "planLabel":"private", "status":"available",
            "windows":[{"id":"five_hour","usedPct":4.5,"resetsAt":DateTime::from_timestamp(now+5,0).unwrap().to_rfc3339()}]}),
                json!({"status":"error","error":"private"}),
                json!({"providerId":"private","status":"available","windows":[{"id":"private","remainingPct":90.0}]}),
            ],
            now,
        );
        assert_eq!(rows.len(), 2);
        assert!(rows[0].text.starts_with("Codex   ·   5h"));
        assert_eq!(rows[0].expires, now + 5);
        assert_eq!(rows[1].expires, now + MAX_AGE);
        assert!(rows.iter().all(|line| !line.text.contains("private")));
    }
}

#[cfg(feature = "ui-smoke")]
#[derive(Default)]
pub(super) struct TestSteps(u8);

#[cfg(feature = "ui-smoke")]
impl TestSteps {
    pub(super) fn advance(
        &mut self,
        services: &Services,
        view: &Entity<Desktop>,
        cx: &mut App,
    ) -> bool {
        let app = NSApplication::sharedApplication(MainThreadMarker::new().unwrap());
        match self.0 {
            0 => {
                view.update(cx, |s, cx| s.set_tray(true, cx));
                view.update(cx, |s, cx| s.set_language(Language::Japanese, cx));
                assert_eq!(tr("Account Usage"), "アカウントの使用量");
                assert!(
                    services.tray.borrow().is_some(),
                    "Failed to create status item"
                );
            }
            1 => {
                let handle = view.read(cx).native_window;
                cx.update_window(handle, |_, w, cx| {
                    view.update(cx, |s, cx| {
                        assert!(s.hide_on_close(cx));
                        s.quit(false, w, cx);
                    });
                })
                .unwrap();
            }
            2 if app.isHidden() => {
                let tray = services.tray.borrow();
                let tray = tray.as_ref().unwrap();
                assert_eq!(tray.hosts.len(), 1);
                let menu = tray.menu.clone();
                let index = menu.indexOfItemWithTitle(&NSString::from_str(tr("Account Usage")));
                assert!(index >= 0);
                // Dispatch through AppKit outside the GPUI update borrow.
                cx.foreground_executor()
                    .spawn(async move {
                        menu.performActionForItemAtIndex(index);
                    })
                    .detach();
            }
            3 if !app.isHidden() && view.read(cx).page == Page::Usage => {
                assert_eq!(cx.windows().len(), 1);
                view.update(cx, |s, cx| s.set_tray(false, cx));
                assert!(services.tray.borrow().is_none());
                let handle = view.read(cx).native_window;
                cx.update_window(handle, |_, w, cx| {
                    view.update(cx, |s, cx| s.show_page(Page::Workspace, w, cx));
                })
                .unwrap();
                eprintln!(
                    "✓ Native menu bar kept the last window alive and reopened it on Account Usage"
                );
            }
            4 => return true,
            _ => return false,
        }
        self.0 += 1;
        eprintln!("  Menu bar step {}", self.0);
        false
    }
}
