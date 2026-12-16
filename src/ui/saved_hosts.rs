//! The host picker never reads credentials while listing saved connections.
//! A successful explicit save is the only way to persist a direct or SSH token.
use super::*;
use crate::host::SavedHost;
use anyhow::{Context as _, Result};

type Credential = (String, Vec<u8>);

#[derive(Default)]
pub(super) struct CredentialStore {
    busy: Cell<bool>,
    #[cfg(feature = "ui-smoke")]
    memory: Option<RefCell<HashMap<String, Credential>>>,
}

impl CredentialStore {
    #[cfg(all(feature = "ui-smoke", unix))]
    pub(super) fn memory() -> Self {
        Self {
            memory: Some(Default::default()),
            ..Default::default()
        }
    }
    #[cfg(all(feature = "ui-smoke", unix))]
    pub(super) fn memory_is_empty(&self) -> bool {
        self.memory
            .as_ref()
            .is_some_and(|items| items.borrow().is_empty())
    }

    fn write(&self, host: &SavedHost, endpoint: &Endpoint, cx: &App) -> Task<Result<()>> {
        #[cfg(feature = "ui-smoke")]
        if let Some(memory) = &self.memory {
            memory.borrow_mut().insert(
                host.key(),
                (host.server_id.clone(), endpoint.token.as_bytes().to_vec()),
            );
            return Task::ready(Ok(()));
        }
        cx.write_credentials(&host.key(), &host.server_id, endpoint.token.as_bytes())
    }

    fn read(&self, host: &SavedHost, cx: &App) -> Task<Result<Option<Credential>>> {
        #[cfg(feature = "ui-smoke")]
        if let Some(memory) = &self.memory {
            return Task::ready(Ok(memory.borrow().get(&host.key()).cloned()));
        }
        cx.read_credentials(&host.key())
    }

    fn delete(&self, host: &SavedHost, cx: &App) -> Task<Result<()>> {
        #[cfg(feature = "ui-smoke")]
        if let Some(memory) = &self.memory {
            memory.borrow_mut().remove(&host.key());
            return Task::ready(Ok(()));
        }
        cx.delete_credentials(&host.key())
    }
}

impl Services {
    fn update_hosts(&self, action: impl FnOnce(&mut Vec<SavedHost>)) -> Result<()> {
        let mut prefs = self.prefs.borrow_mut();
        let previous = prefs.saved_hosts.clone();
        action(&mut prefs.saved_hosts);
        #[cfg(feature = "ui-smoke")]
        if self.ephemeral {
            return Ok(());
        }
        if let Err(error) = prefs.save() {
            prefs.saved_hosts = previous;
            return Err(error);
        }
        Ok(())
    }
}

impl Desktop {
    pub(super) fn saved_host_choices(&self, choices: &mut Vec<Choice>) {
        let hosts = &self.services.prefs.borrow().saved_hosts;
        if let Target::Direct(endpoint) = &self.connection.target
            && self.connection.online()
            && !hosts
                .iter()
                .any(|h| h.uri == endpoint.uri() && h.server_id == self.host_id())
        {
            choices.push(Choice::new(
                "bookmark",
                "Save this connection…",
                "Store this host and API token on this device",
                Self::save_host_form,
            ));
        }
        for host in hosts {
            let saved = host.clone();
            choices.push(Choice::new(
                "bookmark",
                &host.name,
                &host.uri,
                move |s, w, cx| s.saved_host_menu(saved.clone(), w, cx),
            ));
        }
    }

    fn save_host_form(&mut self, window: &mut Window, cx: &mut Cx) {
        let Target::Direct(current) = &self.connection.target else {
            return;
        };
        let server = self.host_id().to_owned();
        let address = current.uri().to_string();
        let body = format!(
            "Save {address} in your desktop preferences. The system credential store will hold the API token for this address."
        );
        self.form(
            "Save connection",
            body,
            tr("Save"),
            vec![Field::new("Connection name", "Office")],
            window,
            cx,
            move |s, values, _, cx| {
                s.save_host(&values[0], &server, &address, cx)
                    .map_err(|e| e.to_string())
            },
        );
    }

    fn save_host(&self, name: &str, server: &str, address: &str, cx: &mut Cx) -> Result<()> {
        let Target::Direct(endpoint) = &self.connection.target else {
            anyhow::bail!("This connection cannot be saved.");
        };
        anyhow::ensure!(
            self.connection.online() && self.host_id() == server && endpoint.uri() == address,
            "The connection has changed."
        );
        let host = SavedHost::new(name, endpoint, server)?;
        let services = self.services.clone();
        let exists = services.prefs.borrow().saved_hosts.iter().any(|other| {
            other.name.eq_ignore_ascii_case(&host.name)
                || other.uri == host.uri && other.server_id == host.server_id
        });
        anyhow::ensure!(!exists, "This name or connection is already saved.");
        anyhow::ensure!(
            !services.credentials.busy.replace(true),
            "Another credential operation is in progress."
        );
        let write = services.credentials.write(&host, endpoint, cx);
        cx.spawn(async move |view, cx| {
            let mut result = write
                .await
                .context("Could not save the token in your credential store");
            if result.is_ok() {
                result = services
                    .update_hosts(|hosts| hosts.push(host.clone()))
                    .context("Could not save the connection");
                if result.is_err() {
                    let cleanup = cx.update(|cx| services.credentials.delete(&host, cx));
                    if cleanup.await.is_err() {
                        result = Err(anyhow::anyhow!(
                            "Could not save preferences. Remove {} from your credential store.",
                            host.key()
                        ));
                    }
                }
            }
            services.credentials.busy.set(false);
            let _ = view.update(cx, |s, cx| {
                match result {
                    Ok(()) => s.success("Connection saved"),
                    Err(e) => s.fail(format!("{e:#}")),
                }
                cx.notify();
            });
        })
        .detach();
        Ok(())
    }

    fn saved_host_menu(&mut self, host: SavedHost, w: &mut Window, cx: &mut Cx) {
        let connect = host.clone();
        let rename = host.clone();
        let remove = host.clone();
        let choices = vec![
            Choice::new("plug", tr("Connect"), &host.uri, move |s, w, cx| s.open_saved_host(connect.clone(), w, cx)),
            Choice::new("pencil", tr("Rename"), "Change the name on this device", move |s, w, cx| s.rename_saved_host(rename.clone(), w, cx)),
            Choice::new("trash", "Forget connection", "Delete the saved API token on this device", move |s, w, cx| {
                let target = remove.clone();
                let title = format!("Forget {}?", target.name);
                s.confirm(title, "Remove the saved address and token from this device. Existing windows stay connected.", "Forget", w, cx, move |s, _, cx| s.forget_host(target.clone(), cx));
            })
            .danger(),
        ];
        self.picker(host.name, choices, w, cx);
    }

    fn rename_saved_host(&mut self, old: SavedHost, w: &mut Window, cx: &mut Cx) {
        self.form(
            "Rename connection",
            old.uri.clone(),
            tr("Rename"),
            vec![Field::new(tr("Name"), "Office").value(&old.name)],
            w,
            cx,
            move |s, v, _, _| {
                let name = v[0].trim();
                if name.is_empty() || name.chars().count() > 80 || name.contains(char::is_control) {
                    return Err("Use a name between 1 and 80 characters.".into());
                }
                let services = &s.services;
                if services.credentials.busy.get() {
                    return Err("Another credential operation is in progress.".into());
                }
                let taken = services
                    .prefs
                    .borrow()
                    .saved_hosts
                    .iter()
                    .any(|other| other != &old && other.name.eq_ignore_ascii_case(name));
                if taken {
                    return Err("This name is already in use.".into());
                }
                if !services.prefs.borrow().saved_hosts.contains(&old) {
                    return Err("This connection was changed in another window.".into());
                }
                services
                    .update_hosts(|hosts| {
                        if let Some(item) = hosts.iter_mut().find(|h| **h == old) {
                            item.name = name.into();
                        }
                    })
                    .map_err(|e| e.to_string())
            },
        );
    }

    fn open_saved_host(&mut self, host: SavedHost, w: &mut Window, cx: &mut Cx) {
        let current = self.host_id().to_owned();
        let credentials = self.services.credentials.clone();
        if credentials.busy.replace(true) {
            self.fail("Another credential operation is in progress.");
            return;
        }
        let read = credentials.read(&host, cx);
        cx.spawn_in(w, async move |view, cx| {
            let result = read.await.and_then(|entry| {
                let (account, token) = entry
                    .context("Saved token missing. Forget this connection and connect again.")?;
                host.restore(&account, &token)
            });
            credentials.busy.set(false);
            let _ = view.update_in(cx, |s, w, cx| {
                if s.modal.is_some()
                    || s.host_id() != current
                    || !s.services.prefs.borrow().saved_hosts.contains(&host)
                {
                    return;
                }
                match result {
                    Ok(endpoint) => s.connect_endpoint(endpoint, w, cx),
                    Err(e) => s.fail(format!("Cannot open saved connection. {e}")),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn forget_host(&mut self, host: SavedHost, cx: &mut Cx) {
        let services = self.services.clone();
        if services.credentials.busy.replace(true) {
            self.fail("Another credential operation is in progress.");
            return;
        }
        let delete = services.credentials.delete(&host, cx);
        cx.spawn(async move |view, cx| {
            let result = delete
                .await
                .context("Could not remove the saved token")
                .and_then(|()| {
                    services
                        .update_hosts(|hosts| hosts.retain(|other| other.key() != host.key()))
                        .context("The token was removed but preferences could not be saved")
                });
            services.credentials.busy.set(false);
            let _ = view.update(cx, |s, cx| {
                match result {
                    Ok(()) => s.success("Connection forgotten"),
                    Err(e) => s.fail(format!("{e:#}")),
                }
                cx.notify();
            });
        })
        .detach();
    }
}
