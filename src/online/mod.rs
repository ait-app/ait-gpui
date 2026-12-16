//! The desktop is an access endpoint. A single account task owns the browser
//! exchange, device lease, and Hub link shared by all its desktop windows.
mod auth;
mod hub;
mod publication;
mod sharing;
use sharing::Resource;
pub use sharing::Share;
#[cfg(test)]
mod tests;
pub use auth::{DEFAULT_CENTER, GLOBAL_CENTER, normalize};

use anyhow::{Context, Result, ensure};
use async_channel::{Receiver, Sender};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::time::{Duration, Instant};
use tokio::{runtime::Handle, sync::watch};
use tokio_tungstenite::tungstenite::Message;
use uuid::Uuid;

const FEATURES: [&str; 5] = ["lease", "hosts", "state", "credit", "download"];
fn valid_id(v: &Value) -> Result<String> {
    let s = v.as_str().context("Missing service identifier")?;
    ensure!(
        !s.is_empty()
            && s.len() <= 128
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_'),
        "Invalid identifier from account service."
    );
    Ok(s.to_owned())
}

#[derive(Clone, Deserialize, Serialize, Default, PartialEq)]
#[serde(default)]
pub struct Host {
    pub host_id: String,
    pub name: String,
    pub platform: Option<String>,
    pub node_id: Option<String>,
    pub server_id: Option<String>,
    pub instance_id: Option<String>,
    pub app_version: Option<String>,
    pub state: String,
    #[serde(rename = "f")]
    pub features: Vec<String>,
}
impl Host {
    pub fn online(&self) -> bool {
        self.state == "online"
            && [&self.node_id, &self.server_id, &self.instance_id]
                .into_iter()
                .all(|s| s.as_ref().is_some_and(|id| !id.is_empty()))
    }
}
#[derive(Clone, Default, PartialEq)]
pub enum Phase {
    #[default]
    SigningIn,
    Connecting,
    Online,
    Retrying(String),
    Failed(String),
    SignedOut,
}
#[derive(Clone, Default)]
pub struct Snapshot {
    pub name: String,
    pub phase: Phase,
    pub hosts: Vec<Host>,
    pub shares: Vec<Share>,
}

#[derive(Clone)]
pub struct Account {
    pub center: String,
    state: watch::Receiver<Snapshot>,
    commands: Sender<Control>,
    cancel: watch::Sender<bool>,
    requests: Sender<publication::Request>,
    invitations: Sender<sharing::Invitation>,
}
impl Account {
    pub fn login(
        runtime: &Handle,
        center: String,
        installation: String,
    ) -> (Self, Receiver<String>) {
        let (browser, urls) = async_channel::bounded(1);
        let (commands, rx) = async_channel::bounded(256);
        let (state, snapshots) = watch::channel(Snapshot::default());
        let (invitations, rx_invitations) = async_channel::bounded(1);
        let (requests, rx_devices) = async_channel::bounded(1);
        let (cancel, mut cancelled) = watch::channel(false);
        let account = Self {
            center: center.clone(),
            state: snapshots,
            commands,
            cancel,
            requests,
            invitations,
        };
        runtime.spawn(async move {
            let mut access = tokio::select! {
                _=cancelled.changed()=>return,
                result=auth::Access::login(center,installation,browser)=>match result {
                    Ok(session)=>session,
                    Err(err)=>{state.send_modify(|s|s.phase=Phase::Failed(err.to_string()));return;},
                }
            };
            state.send_modify(|s| {
                s.name = access.display_name.clone();
                s.phase = Phase::Connecting;
            });
            let authorizer = access.clone();
            let inviter = access.clone();
            tokio::select! {
                _=publication::serve(authorizer,rx_devices)=>{},
                _=sharing::serve(inviter,rx_invitations)=>{},
                _=cancelled.changed()=>state.send_modify(|s|s.phase=Phase::SignedOut),
                _=tokio::time::sleep(access.expires.saturating_duration_since(Instant::now()))=>
                    state.send_modify(|s|s.phase=Phase::Failed("Your account session expired. Sign in again.".into())),
                _=hub::run(&mut access,rx,&state)=>{},
            }
            let _ = tokio::time::timeout(Duration::from_secs(4), access.logout()).await;
        });
        (account, urls)
    }
    pub fn snapshot(&self) -> Snapshot {
        self.state.borrow().clone()
    }
    pub fn same_login(&self, other: &Self) -> bool {
        self.state.same_channel(&other.state)
    }
    pub fn logout(&self) {
        self.cancel.send_replace(true);
    }
    pub fn remote(&self, host: Host) -> Remote {
        Remote {
            account: self.clone(),
            resource: Resource::Host(std::sync::Arc::new(host)),
        }
    }
}

#[derive(Clone)]
pub struct Remote {
    account: Account,
    resource: Resource,
}
impl Remote {
    pub async fn open(&self, hello: String) -> Result<Channel> {
        self.open_session(hello, false).await
    }
    pub async fn download(&self, token: &str) -> Result<Channel> {
        self.open_session(serde_json::json!({"token":token}).to_string(), true)
            .await
    }
    async fn open_session(&self, hello: String, download: bool) -> Result<Channel> {
        ensure!(
            !*self.account.cancel.borrow(),
            "Sign in to reconnect to this host."
        );
        let mut snapshots = self.account.state.clone();
        loop {
            let state = snapshots.borrow_and_update().clone();
            match state.phase {
                Phase::Online => {
                    self.resource.resolve(&state, download)?;
                    break;
                }
                Phase::Failed(message) => anyhow::bail!(message),
                Phase::SignedOut => anyhow::bail!("You have signed out."),
                _ => snapshots
                    .changed()
                    .await
                    .context("Account connection ended")?,
            }
        }
        let id = Uuid::new_v4();
        let (events, rx) = async_channel::bounded(1024);
        let commands = self.account.commands.clone();
        commands
            .send(Control::Open {
                id,
                resource: self.resource.clone(),
                hello,
                download,
                events,
            })
            .await
            .context("The Hub link closed")?;
        Ok(Channel { id, commands, rx })
    }
}

type Packet = Result<(Message, usize)>;
enum Control {
    Open {
        id: Uuid,
        resource: Resource,
        hello: String,
        download: bool,
        events: Sender<Packet>,
    },
    Send(Uuid, Message),
    Consumed(Uuid, usize),
    Close(Uuid),
}
pub struct Channel {
    id: Uuid,
    commands: Sender<Control>,
    rx: Receiver<Packet>,
}
impl Channel {
    pub async fn next(&self) -> Result<Message> {
        let (message, count) = self.receive().await?;
        self.consume(count).await?;
        Ok(message)
    }
    pub(crate) async fn receive(&self) -> Result<(Message, usize)> {
        self.rx.recv().await.context("Hub session ended")?
    }
    pub(crate) async fn consume(&self, count: usize) -> Result<()> {
        if count > 0 {
            self.commands
                .send(Control::Consumed(self.id, count))
                .await
                .context("Hub link ended")?;
        }
        Ok(())
    }
    pub async fn send(&self, message: Message) -> Result<()> {
        self.commands
            .send(Control::Send(self.id, message))
            .await
            .context("Hub link ended")
    }
}
impl Drop for Channel {
    fn drop(&mut self) {
        let _ = self.commands.try_send(Control::Close(self.id));
    }
}
