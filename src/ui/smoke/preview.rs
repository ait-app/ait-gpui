//! Access a disposable loopback origin by a name resolved by the daemon.
use super::*;
use std::io::{BufRead, BufReader, Write};

impl Harness {
    pub(super) fn verify_preview(&mut self) -> Result<()> {
        let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
        let url = format!(
            "http://preview.localhost:{}/start",
            listener.local_addr()?.port()
        );
        let (waiting, pending) = std::sync::mpsc::channel();
        let requests = std::thread::spawn(move || -> Result<()> {
            for expect in [
                "/start", "/guide", "/start", "/guide", "/guide", "/start", "/guide", "/pending",
            ] {
                let (socket, _) = listener.accept()?;
                socket.set_read_timeout(Some(Duration::from_secs(4)))?;
                let mut stream = BufReader::new(socket);
                let mut line = String::new();
                stream.read_line(&mut line)?;
                ensure!(
                    line == format!("GET {expect} HTTP/1.1\r\n"),
                    "Unexpected load {line:?}"
                );
                loop {
                    line.clear();
                    if stream.read_line(&mut line)? == 0 || line == "\r\n" {
                        break;
                    }
                }
                if expect == "/pending" {
                    waiting.send(())?;
                    stream
                        .get_ref()
                        .set_read_timeout(Some(Duration::from_secs(8)))?;
                    let stopped = stream.read_line(&mut String::new());
                    ensure!(
                        matches!(stopped, Ok(0))
                            || stopped
                                .is_err_and(|e| e.kind() == std::io::ErrorKind::ConnectionReset),
                        "Preview left an open request on the host"
                    );
                    return Ok(());
                }
                let html = if expect == "/start" {
                    "<!doctype html><title>Workspace manual</title><h1>Developer guide</h1><p>Use the project scripts to start the local server.</p><a href='/guide'>Installation</a><script src='/never'></script>"
                } else {
                    "<!doctype html><title>Installation</title><p>Install the dependencies.</p><script>location.href='/never';</script>"
                };
                write!(
                    stream.get_mut(),
                    "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{html}",
                    html.len()
                )?;
            }
            Ok(())
        });
        self.click("browser")?;
        self.until("opened an empty host preview", |s| {
            s.browser().is_some_and(|p| p.current.is_empty())
        })?;
        self.input(&url)?;
        self.press("enter")?;
        self.until("host resolved the preview name", |s| {
            s.browser()
                .is_some_and(|p| !p.loading && p.title == "Workspace manual")
        })?;
        self.snapshot("host-preview")?;
        self.resize(670., 510.)?;
        self.snapshot("compact-preview")?;
        self.resize(1340., 846.)?;
        self.press("cmd-f")?;
        self.input("Developer")?;
        self.snapshot("preview-find")?;
        self.press("escape")?;
        self.click("preview-source")?;
        self.click("preview-source")?;
        self.click("copy-preview")?;
        ensure!(self.app.update(|cx| {
            cx.read_from_clipboard()
                .and_then(|c| c.text())
                .is_some_and(|t| t.contains("<h1>Developer guide</h1>"))
        }));
        self.click("preview-source")?;
        self.click("copy-preview")?;
        ensure!(self.app.update(|cx| {
            cx.read_from_clipboard()
                .and_then(|c| c.text())
                .is_some_and(|t| {
                    t.contains("Developer guide") && !t.contains("<h1>") && !t.contains("never")
                })
        }));
        self.click("page-links")?;
        self.choose("Installation")?;
        let second = |s: &Desktop| {
            s.browser()
                .is_some_and(|p| p.title == "Installation" && !p.loading)
        };
        self.until("relative link navigated on the selected host", second)?;
        self.click("browser-back")?;
        self.until("back to the first page", |s| {
            s.browser()
                .is_some_and(|p| !p.loading && p.title == "Workspace manual")
        })?;
        self.click("browser-forward")?;
        self.until("forward to installation", second)?;
        self.click("browser-reload")?;
        self.until("reloaded the active page", second)?;
        self.click("browser-back")?;
        self.until("restored reader after refresh", |s| {
            s.browser()
                .is_some_and(|p| !p.loading && p.title == "Workspace manual")
        })?;
        self.app.update_window(self.window, |_, w, cx| {
            w.click_at(("reading-block", 2usize), point(px(20.), px(10.)), cx)
        })?;
        self.until("clicked an inline link in the static reader", second)?;
        self.press("cmd-l")?;
        self.input(&url.replace("/start", "/pending"))?;
        self.press("enter")?;
        self.until("pending request reached the host", |s| {
            s.browser().is_some_and(|p| p.loading) && pending.try_recv().is_ok()
        })?;
        self.press("cmd-w")?;
        requests.join().unwrap()?;
        eprintln!("✓ closing the tab released the host connection immediately");
        self.until("closed preview and cleared tab history", |s| {
            s.tab() == &Tab::New && s.view().is_some_and(|v| v.browsers.is_empty())
        })?;
        ensure!(
            !self
                .update(|s, _, _| serde_json::to_string(&*s.services.prefs.borrow()).unwrap())?
                .contains("preview.localhost")
        );
        Ok(())
    }
}
