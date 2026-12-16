//! Local macOS workspaces use a private WebKit view. All other previews
//! render host responses directly in GPUI and never create a web view.
mod content;
mod preview;
mod reading;
use super::*;
#[cfg(target_os = "macos")]
use gpui::{Focusable, Pixels, canvas};
use url::Url;
#[cfg(target_os = "macos")]
use wry::{
    NewWindowResponse, PageLoadEvent, Rect, WebView, WebViewBuilder,
    dpi::{LogicalPosition, LogicalSize},
};

#[cfg(target_os = "macos")]
enum Event {
    Title(String),
    Start(String),
    Finish(String),
    Blocked(&'static str),
}

pub(super) struct Browser {
    pub title: String,
    pub address: Entity<InputState>,
    pub current: String,
    pub loading: bool,
    reader: Option<preview::Reader>,
    #[cfg(target_os = "macos")]
    surface: Option<Rc<Surface>>,
}

#[cfg(target_os = "macos")]
struct Surface {
    view: WebView,
    rect: Cell<Option<Rect>>,
    visible: Cell<bool>,
}

#[cfg(target_os = "macos")]
impl Surface {
    fn place(&self, bounds: Bounds<Pixels>) {
        let x = f32::from(bounds.origin.x).round();
        let y = f32::from(bounds.origin.y).round();
        let width = f32::from(bounds.size.width).round();
        let height = f32::from(bounds.size.height).round();
        if width < 1. || height < 1. {
            self.hide();
            return;
        }
        let rect = Rect {
            position: LogicalPosition::new(x, y).into(),
            size: LogicalSize::new(width, height).into(),
        };
        if self.rect.get() != Some(rect) && self.view.set_bounds(rect).is_ok() {
            self.rect.set(Some(rect));
        }
        if !self.visible.get() && self.rect.get().is_some() && self.view.set_visible(true).is_ok() {
            self.visible.set(true);
        }
    }
    fn hide(&self) {
        if self.visible.replace(false) {
            let _ = self.view.set_visible(false);
        }
    }
}

fn allowed(raw: &str) -> bool {
    raw.len() <= 16384
        && Url::parse(raw).is_ok_and(|url| {
            matches!(url.scheme(), "http" | "https")
                && url.host().is_some()
                && url.username().is_empty()
                && url.password().is_none()
        })
}
fn normalize(raw: &str) -> Result<String, &'static str> {
    let raw = raw.trim();
    // A URL parser repairs malformed URLs like "https:/file" and accepts
    // "file:/path" as a host plus an empty port if prefixed with https://.
    // Refuse those repairs at the address bar.
    if raw.is_empty()
        || raw.len() > 16_384
        || raw.chars().any(|c| c.is_control() || c == '\\')
        || raw.starts_with(['/', '?', '#'])
    {
        return Err("Enter a valid web address.");
    }
    let lower = raw.to_ascii_lowercase();
    let value = if lower.starts_with("http://") || lower.starts_with("https://") {
        raw.to_owned()
    } else {
        let authority = lower.split(['/', '?', '#']).next().unwrap_or_default();
        if let Some((name, port)) = authority.split_once(':')
            && !name.starts_with('[')
            && (matches!(
                name,
                "javascript" | "file" | "data" | "about" | "mailto" | "blob" | "http" | "https"
            ) || port.parse::<u16>().is_err())
        {
            return Err("Use an HTTP or HTTPS address.");
        }
        let candidate = format!("http://{raw}");
        match Url::parse(&candidate)
            .ok()
            .and_then(|u| u.host_str().map(str::to_owned))
        {
            Some(host)
                if host == "localhost"
                    || host.ends_with(".localhost")
                    || host
                        .trim_matches(['[', ']'])
                        .parse::<std::net::IpAddr>()
                        .is_ok_and(|ip| ip.is_loopback()) =>
            {
                candidate
            }
            _ => format!("https://{raw}"),
        }
    };
    if !allowed(&value) {
        return Err("Enter an HTTP or HTTPS address without embedded credentials.");
    }
    Ok(value)
}

#[derive(Copy, Clone)]
pub(super) enum Action {
    Back,
    Forward,
    Reload,
    Copy,
    #[cfg(target_os = "macos")]
    External,
}

impl Desktop {
    fn native_browser(&self) -> bool {
        cfg!(target_os = "macos") && self.local()
    }

    pub(super) fn browser_hint(&self) -> &'static str {
        if self.native_browser() {
            tr("Local WebKit session")
        } else {
            tr("Workspace preview")
        }
    }
    pub(super) fn browser_available(&self) -> bool {
        self.connection.ready
            && (self.native_browser()
                || (self.scope() == Scope::Owner
                    && crate::transport::preview::METHODS
                        .iter()
                        .all(|m| self.supports(m))))
    }

    pub(super) fn new_browser(&mut self, w: &mut Window, cx: &mut Cx) {
        if !self.browser_available() || self.workspace().is_none() || self.page != Page::Workspace {
            self.fail("Choose a workspace on a supported host you own to open a browser tab.");
            return;
        }
        let id = uuid::Uuid::new_v4().to_string();
        let address = cx
            .new(|cx| InputState::new(w, cx).placeholder(tr("Enter a website or localhost:3000")));
        let inside = id.clone();
        cx.subscribe_in(&address, w, move |s, state, event, w, cx| {
            if matches!(event, InputEvent::PressEnter { .. })
                && s.tab() == &Tab::Browser(inside.clone())
                && s.modal.is_none()
            {
                let url = state.read(cx).value().to_string();
                s.navigate(&url, w, cx);
            }
        })
        .detach();
        let reader = (!self.native_browser()).then(preview::Reader::default);
        self.view_mut().browsers.insert(
            id.clone(),
            Browser {
                title: tr("Browser").into(),
                address,
                current: String::new(),
                loading: false,
                reader,
                #[cfg(target_os = "macos")]
                surface: None,
            },
        );
        self.open_tab(Tab::Browser(id), w, cx);
    }

    pub(super) fn browser(&self) -> Option<&Browser> {
        let Tab::Browser(id) = self.tab() else {
            return None;
        };
        self.view()?.browsers.get(id)
    }
    pub(super) fn focus_address(&mut self, w: &mut Window, cx: &mut Cx) {
        let Some(page) = self.browser() else { return };
        #[cfg(target_os = "macos")]
        if let Some(surface) = &page.surface {
            let _ = surface.view.focus_parent();
        }
        page.address.update(cx, |input, cx| {
            input.focus(w, cx);
            input.select_all(w, cx);
        });
    }

    // A native child is layered above the GPUI framebuffer. Hide it before
    // the next frame when a modal covers the page or another tab is selected.
    #[cfg(target_os = "macos")]
    pub(super) fn sync_browser_layers(&self) {
        let current = self.page == Page::Workspace
            && self.focus_mode != Some(Pane::Split)
            && self.modal.is_none()
            && self.workspace().is_some()
            && self.connection.ready;
        for (workspace, v) in &self.views {
            for (id, browser) in &v.browsers {
                if let Some(surface) = &browser.surface
                    && !(current
                        && workspace == &self.workspace
                        && matches!(self.tab(),Tab::Browser(tab) if tab==id))
                {
                    surface.hide();
                }
            }
        }
    }
    #[cfg(target_os = "macos")]
    fn create_surface(
        &mut self,
        id: &str,
        w: &mut Window,
        cx: &mut Cx,
    ) -> wry::Result<Rc<Surface>> {
        let (tx, rx) = async_channel::bounded(256);
        let titles = tx.clone();
        let loads = tx.clone();
        let download = tx.clone();
        let view = WebViewBuilder::new()
            .with_incognito(true)
            .with_visible(false)
            .with_focused(false)
            .with_bounds(Rect {
                position: LogicalPosition::new(0, 0).into(),
                size: LogicalSize::new(1, 1).into(),
            })
            .with_navigation_handler(|url| allowed(&url))
            .with_download_started_handler(move |_, _| {
                let _ = download.try_send(Event::Blocked(
                    "Open this site in your default browser to download files.",
                ));
                false
            })
            .with_new_window_req_handler(move |_, _| {
                let _ = tx.try_send(Event::Blocked(
                    "This site tried to open another window. Use your default browser for pop-ups.",
                ));
                NewWindowResponse::Deny
            })
            .with_document_title_changed_handler(move |title| {
                let _ = titles.try_send(Event::Title(label(&title, 100)));
            })
            .with_on_page_load_handler(move |event, url| {
                if !allowed(&url) {
                    return;
                }
                let event = match event {
                    PageLoadEvent::Started => Event::Start(url),
                    PageLoadEvent::Finished => Event::Finish(url),
                };
                let _ = loads.try_send(event);
            })
            .build_as_child(w)?;
        let workspace = self.workspace.clone();
        let id = id.to_owned();
        cx.spawn_in(w, async move |view, cx| {
            while let Ok(event) = rx.recv().await {
                if view
                    .update_in(cx, |s, w, cx| {
                        s.browser_event(&workspace, &id, event, w, cx)
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
        Ok(Rc::new(Surface {
            view,
            rect: Cell::new(None),
            visible: Cell::new(false),
        }))
    }
    #[cfg(target_os = "macos")]
    fn browser_event(
        &mut self,
        workspace: &str,
        id: &str,
        event: Event,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        let active =
            self.workspace == workspace && matches!(self.tab(),Tab::Browser(tab) if tab==id);
        let Some(page) = self
            .views
            .get_mut(workspace)
            .and_then(|v| v.browsers.get_mut(id))
        else {
            return;
        };
        let loading = matches!(event, Event::Start(_));
        match event {
            Event::Start(url) | Event::Finish(url) => {
                page.loading = loading;
                page.current = url.clone();
                if !page.address.read(cx).focus_handle(cx).is_focused(w) {
                    page.address
                        .update(cx, |input, cx| input.set_value(url, w, cx));
                }
            }
            Event::Title(title) => {
                page.title = if title.is_empty() {
                    tr("Browser").into()
                } else {
                    title
                }
            }
            Event::Blocked(text) if active => self.fail(text),
            Event::Blocked(_) => {}
        }
        cx.notify();
    }
    pub(super) fn navigate(&mut self, raw: &str, w: &mut Window, cx: &mut Cx) {
        if !self.browser_available() || self.page != Page::Workspace {
            return;
        }
        let Tab::Browser(id) = self.tab().clone() else {
            return;
        };
        let url = match normalize(raw) {
            Ok(url) => url,
            Err(e) => {
                self.fail(e);
                cx.notify();
                return;
            }
        };
        if self.browser().is_some_and(|page| page.reader.is_some()) {
            self.preview_url(id, url, true, w, cx);
        } else {
            #[cfg(target_os = "macos")]
            self.navigate_local(id, url, w, cx);
        }
    }
    #[cfg(target_os = "macos")]
    fn navigate_local(&mut self, id: String, url: String, w: &mut Window, cx: &mut Cx) {
        if !self.native_browser() {
            return;
        }
        let surface = if let Some(page) = self.browser().and_then(|p| p.surface.clone()) {
            page
        } else {
            match self.create_surface(&id, w, cx) {
                Ok(surface) => surface,
                Err(e) => {
                    self.fail(format!("Unable to open WebKit. {e}"));
                    cx.notify();
                    return;
                }
            }
        };
        if surface.view.load_url(&url).is_err() {
            self.fail("WebKit could not load the address.");
        } else {
            self.focus.focus(w, cx);
            if let Some(page) = self.view_mut().browsers.get_mut(&id) {
                page.address
                    .update(cx, |input, cx| input.set_value(url.clone(), w, cx));
                page.current = url;
                page.loading = true;
                page.surface = Some(surface);
            }
        }
        cx.notify();
    }
    pub(super) fn browser_action(&mut self, action: Action, w: &mut Window, cx: &mut Cx) {
        let Some(page) = self.browser() else { return };
        if matches!(action, Action::Copy) {
            if !page.current.is_empty() {
                self.copy(page.current.clone(), cx)
            }
            return;
        }
        if page.reader.is_some() {
            self.preview_action(action, w, cx);
        } else {
            #[cfg(target_os = "macos")]
            self.local_action(action, cx);
        }
    }
    #[cfg(target_os = "macos")]
    fn local_action(&mut self, action: Action, cx: &mut Cx) {
        let Some(page) = self.browser() else { return };
        let Some(surface) = &page.surface else {
            return;
        };
        let result = match action {
            Action::Back => surface.view.go_back(),
            Action::Forward => surface.view.go_forward(),
            Action::Reload => surface.view.reload(),
            Action::Copy => return,
            Action::External => {
                if allowed(&page.current) {
                    cx.open_url(&page.current);
                }
                return;
            }
        };
        if result.is_err() {
            self.fail("Unable to navigate this page.");
        }
    }
    pub(super) fn browser_view(&self, p: Palette, cx: &mut Cx) -> AnyElement {
        let Some(page) = self.browser() else {
            return div().into_any_element();
        };
        let mut controls = row()
            .h(px(44.))
            .flex_shrink_0()
            .px(px(9.))
            .gap(px(3.))
            .border_b_1()
            .border_color(p.edge)
            .text_color(p.sub);
        for (id, icon, tip, action) in [
            ("browser-back", "arrow-left", tr("Back"), Action::Back),
            (
                "browser-forward",
                "arrow-right",
                tr("Forward"),
                Action::Forward,
            ),
            ("browser-reload", "refresh-cw", tr("Reload"), Action::Reload),
        ] {
            controls = controls.child(tool(id, icon, tip, cx, move |s, w, cx| {
                s.browser_action(action, w, cx)
            }));
        }
        controls = controls
            .child(div().flex_1().min_w_0().child(Input::new(&page.address)))
            .child(tool(
                "browser-go",
                "arrow-right",
                tr("Go"),
                cx,
                |s, w, cx| {
                    if let Some(page) = s.browser() {
                        let url = page.address.read(cx).value();
                        s.navigate(&url, w, cx);
                    }
                },
            ))
            .child(tool(
                "browser-copy",
                "copy",
                tr("Copy address"),
                cx,
                |s, w, cx| s.browser_action(Action::Copy, w, cx),
            ));
        #[cfg(target_os = "macos")]
        if page.reader.is_none() {
            controls = controls.child(tool(
                "browser-external",
                "external-link",
                tr("Open in default browser"),
                cx,
                |s, w, cx| s.browser_action(Action::External, w, cx),
            ));
        }
        let content = if let Some(reader) = &page.reader {
            self.preview_view(reader, p, cx)
        } else {
            #[cfg(target_os = "macos")]
            if let Some(surface) = page.surface.clone() {
                let show = self.modal.is_none() && self.connection.ready;
                canvas(
                    move |bounds, _, _| {
                        if show {
                            surface.place(bounds);
                        }
                    },
                    |_, _, _, _| {},
                )
                .w_full()
                .flex_1()
                .into_any_element()
            } else {
                empty(
                    p,
                    "globe",
                    tr("Local workspace browser"),
                    "Enter an address above. Tabs use private WebKit sessions on this computer.",
                )
                .into_any_element()
            }
            #[cfg(not(target_os = "macos"))]
            div().into_any_element()
        };
        col()
            .w_full()
            .flex_1()
            .overflow_hidden()
            .child(controls)
            .when(page.loading, |s| {
                s.child(div().w_full().h(px(2.)).bg(p.accent))
            })
            .child(content)
            .into_any_element()
    }
}

#[cfg(all(feature = "ui-smoke", target_os = "macos"))]
impl Browser {
    pub(super) fn visible(&self) -> bool {
        self.surface
            .as_ref()
            .is_some_and(|s| s.visible.get() && s.rect.get().is_some())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_web_addresses_without_embedded_credentials() {
        for denied in [
            "",
            "file:///tmp/test",
            "file:/tmp/test",
            "https:/site.test",
            "javascript:1234",
            "file:23/path",
            "http:example.test",
            "http://example.test\n/secret",
            "ftp://site.test",
            "//example.test",
            r"\example.test",
            "javascript:alert(1)",
            "data:text/plain,secret",
            "mailto:a@b",
            "https://u:p@site.test/",
        ] {
            assert!(normalize(denied).is_err(), "{denied}");
        }
        assert_eq!(
            normalize("localhost:4000/test").unwrap(),
            "http://localhost:4000/test"
        );
        assert_eq!(normalize("[::1]:8080").unwrap(), "http://[::1]:8080");
        assert_eq!(
            normalize("site.test:8080/page").unwrap(),
            "https://site.test:8080/page"
        );
        assert_eq!(
            normalize("localhost:3000?url=https://site.test").unwrap(),
            "http://localhost:3000?url=https://site.test"
        );
        assert_eq!(normalize("example.test").unwrap(), "https://example.test");
    }
}
