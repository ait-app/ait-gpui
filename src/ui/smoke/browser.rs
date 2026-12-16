//! A temporary HTTP origin proves the child WebKit view really loaded,
//! navigated, responded to layout changes and disappeared behind GPUI.
use super::*;
use crate::ui::browser::Action;
use std::io::{BufRead, BufReader, Write};

pub(super) fn start_page() -> Result<String> {
    let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
    let url = format!("http://{}", listener.local_addr()?);
    std::thread::spawn(move || {
        for socket in listener.incoming().flatten() {
            let _ = socket.set_read_timeout(Some(Duration::from_secs(2)));
            let mut socket = BufReader::new(socket);
            let mut first = String::new();
            if socket.read_line(&mut first).is_err() {
                continue;
            }
            let mut line = String::new();
            loop {
                line.clear();
                if !matches!(socket.read_line(&mut line),Ok(n) if n>0) || line == "\r\n" {
                    break;
                }
            }
            let title = if first.starts_with("GET /second ") {
                "Second test page"
            } else {
                "Workspace preview"
            };
            let body = format!(
                "<!doctype html><meta charset=utf-8><title>{title}</title><h1>{title}</h1><a href='/second'>Next</a>"
            );
            let _ = write!(
                socket.get_mut(),
                "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
        }
    });
    Ok(url)
}

#[derive(Default)]
pub(super) struct Steps(u8);

impl Steps {
    pub(super) fn advance(&mut self, s: &mut Desktop, w: &mut Window, cx: &mut Cx) -> bool {
        let base = std::env::var("AIT_GPUI_TEST_PAGE").unwrap();
        let current = s.browser();
        let loaded =
            |title: &str| current.is_some_and(|b| b.title == title && !b.loading && b.visible());
        match self.0 {
            0 => {
                s.new_browser(w, cx);
                s.navigate(&format!("{base}/first"), w, cx);
            }
            1 if loaded("Workspace preview") => {
                s.navigate(&format!("{base}/second"), w, cx);
            }
            2 if loaded("Second test page") => {
                assert!(current.unwrap().current.ends_with("/second"));
                s.browser_action(Action::Back, w, cx);
            }
            3 if loaded("Workspace preview") => {
                s.command_palette(w, cx);
            }
            4 if current.is_some_and(|b| !b.visible()) && s.modal.is_some() => {
                s.dismiss(w, cx);
            }
            5 if loaded("Workspace preview") => {
                s.browser_action(Action::Forward, w, cx);
            }
            6 if loaded("Second test page") => {
                let state = serde_json::to_string(&*s.services.prefs.borrow()).unwrap();
                assert!(!state.contains(&base) && !state.contains("Browser"));
                s.open_tab(Tab::New, w, cx);
            }
            7 if s
                .view()
                .is_some_and(|v| v.browsers.values().all(|b| !b.visible())) =>
            {
                let id = s.view().unwrap().browsers.keys().next().unwrap().clone();
                s.close_tab(Tab::Browser(id), w, cx);
                assert!(s.view().unwrap().browsers.is_empty());
                eprintln!(
                    "✓ WebKit navigated a private loopback site and respected GPUI modal and tab visibility"
                );
                return true;
            }
            _ => return false,
        }
        self.0 += 1;
        eprintln!("  WebKit step {}", self.0);
        false
    }
}
