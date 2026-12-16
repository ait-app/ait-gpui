use super::*;
use std::net::{IpAddr, SocketAddr};

impl Desktop {
    pub(in crate::ui) fn listen_settings(&mut self, w: &mut Window, cx: &mut Cx) {
        let current = self.services.prefs.borrow().listen;
        let info = concat!(
            "Choose a local IPv4 or IPv6 address. Port 0 picks an available port. ",
            "Restart a daemon managed by this app to use the new settings."
        );
        self.form("Daemon listen address", info, tr("Save"), vec![Field::new("IP address", "127.0.0.1").value(current.ip().to_string()), Field::new(tr("Port"), "0").value(current.port().to_string())], w, cx, |s, v, w, cx| {
            let ip = v[0].trim().parse::<IpAddr>().map_err(|_| "Enter a valid IP address.")?;
            let port = v[1].trim().parse::<u16>().map_err(|_| "Enter a port between 0 and 65535.")?;
            crate::host::ensure_local_ip(ip).map_err(|e| e.to_string())?;
            let address = SocketAddr::new(ip, port);
            if ip.is_loopback() {
                s.save_listen(address, w, cx);
            } else {
                let detail = concat!("Other computers may reach this daemon. Direct WebSocket connections transmit the API token ", "and project data without encryption. Only use this on a trusted network.");
                s.confirm(format!("Listen on {address}?"), detail, tr("Save"), w, cx, move |s, w, cx| s.save_listen(address, w, cx));
            }
            Ok(())
        });
    }
    fn save_listen(&mut self, address: SocketAddr, w: &mut Window, cx: &mut Cx) {
        self.services.prefs.borrow_mut().listen = address;
        self.services.daemon.configure(address);
        self.persist(cx);
        self.save_preferences();
        if !self.connection.online() && self.local() {
            self.connect(w, cx);
        } else if !self.layout_dirty {
            self.success("Saved for the next daemon launch");
        }
        cx.refresh_windows();
    }
    pub(super) fn restart_owned(&mut self, pid: u32, w: &mut Window, cx: &mut Cx) {
        let address = match self.services.daemon.address() {
            Ok(address) => address,
            Err(e) => return self.fail(e.to_string()),
        };
        if let Err(e) = crate::host::ensure_local_ip(address.ip()) {
            return self.fail(e.to_string());
        }
        let detail = format!(
            "All local windows will reconnect. This can interrupt running agents and terminals. The daemon will listen on {address}."
        );
        self.confirm(
            "Restart the local daemon?",
            detail,
            tr("Restart"),
            w,
            cx,
            move |s, w, cx| {
                s.relaunch(pid, w, cx);
            },
        );
    }
    pub(in crate::ui) fn relaunch(&mut self, pid: u32, w: &mut Window, cx: &mut Cx) {
        let daemon = self.services.daemon.clone();
        let task = self
            .services
            .runtime
            .spawn(async move { daemon.stop_for_restart(pid).await });
        self.success("Restarting local daemon…");
        cx.spawn_in(w, async move |view, cx| {
            let result = task.await.map_err(anyhow::Error::from).and_then(|r| r);
            let _ = view.update_in(cx, |s, w, cx| {
                if let Err(e) = result {
                    s.fail(e.to_string());
                } else if s.local() {
                    s.connect(w, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }
}
