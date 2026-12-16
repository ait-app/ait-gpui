//! Single-connection Ait v1 client. Commands belong to one socket only.
//! Reconnecting creates a fresh mailbox and never replays a mutation.
mod activity;
mod download;
pub use download::Download;
mod frames;
pub mod preview;
mod upload;
pub use activity::busy;
use std::{
    collections::{HashMap, HashSet},
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail, ensure};
use async_channel::{Receiver, Sender};
use futures_util::{Sink, SinkExt, Stream, StreamExt};
use serde_json::{Value, json};
use tokio::{
    runtime::Handle,
    task::JoinHandle,
    time::{MissedTickBehavior, interval, timeout},
};
use tokio_tungstenite::{
    client_async_with_config, connect_async_with_config,
    tungstenite::{
        Message,
        client::IntoClientRequest,
        http::{HeaderValue, header::AUTHORIZATION},
        protocol::WebSocketConfig,
    },
};

use crate::host::{Endpoint, LocalDaemon, Target};
use frames::{Chunks, FRAME_BYTES, FileRead, Frame};

type SocketError = tokio_tungstenite::tungstenite::Error;
trait Socket:
    Stream<Item = Result<Message, SocketError>> + Sink<Message, Error = SocketError> + Send + Unpin
{
}
impl<T> Socket for T where
    T: Stream<Item = Result<Message, SocketError>>
        + Sink<Message, Error = SocketError>
        + Send
        + Unpin
{
}
struct Peer {
    socket: Box<dyn Socket>,
    // Killing an SSH peer tears down exactly its private stdio channel.
    _tunnel: Option<Box<tokio::process::Child>>,
}
pub type Reply = std::result::Result<Value, String>;
const SINGLE: &str = "connection.single.v1";

// Request names without the common .request suffix. Unsupported optional
// capabilities are filtered by the server during negotiation.
const METHODS: &str = "
project.list project.add project.create_directory workspace.github.search_repositories project.github.clone project.rename project.icon.set project.icon.get project.remove project.config.read project.config.write
browser.tunnel.open browser.tunnel.write browser.tunnel.read
workspace.list workspace.open workspace.get workspace.create workspace.archive workspace.title.set workspace.pin.set
workspace.clear_attention workspace.mark_unread workspace.recovery.inspect workspace.recovery.restore
workspace.notepad.get workspace.notepad.write workspace.setup.subscribe workspace.setup.status workspace.setup.run
workspace.script.list workspace.script.start workspace.script.stop workspace.script.run.get
workspace.label.list workspace.label.assignment.set workspace.label.update workspace.label.delete.inspect workspace.label.delete
agent.list agent.get agent.refresh agent.history.get agent.create agent.resume agent.import agent.update agent.message.send
agent.cancel agent.archive agent.detach agent.rewind agent.attention.clear agent.timeline.get agent.timeline.search
agent.timeline.export agent.timeline.export.cancel agent.timeline.list_prompts
agent.timeline.set_subscription agent.mode.set agent.model.set agent.thinking.set agent.config.apply agent.feature.set
agent.permission.resolve agent.subagents.list agent.subagents.guide agent.subagents.stop agent.commands.list.v2
agent.side_question.ask agent.side_question.cancel agent.side_question.history agent.side_question.transfer
agent.provider_subagents.list agent.provider_subagents.timeline.get agent.fork_context agent.context.compact agent.finish.wait
agent.model_preset.select agent.model_preset.context
agent.skills.get_status agent.skills.reconcile agent.skills.uninstall agent.skills.save_selection
provider.snapshot.get provider.snapshot.refresh provider.diagnostic provider.connection provider.models.list provider.modes.list provider.features.list
provider.usage.list provider.usage.ledger provider.sessions.recent.list provider.sessions.preview.get
provider.presets.list provider.presets.describe provider.presets.save provider.presets.delete
checkout.status.get checkout.refresh checkout.diff.get checkout.diff.subscribe checkout.commits.list checkout.commits.file_diff
checkout.branch.suggestions checkout.branch.validate checkout.branch.switch checkout.rename_branch checkout.commit checkout.merge checkout.merge_from_base
checkout.pull checkout.push checkout.set_base checkout.rebase checkout.stash.save checkout.stash.pop checkout.stash.list
checkout.discard_changes checkout.pr.create checkout.pr.status checkout.pr.timeline checkout.pr.merge
checkout.forge.get_check_details checkout.forge.set_auto_merge forge.search
fs.explorer fs.file.subscribe fs.file.write fs.file.download_token fs.entry.create fs.entry.rename fs.entry.duplicate fs.entry.delete file.upload
directory.suggestions terminal.list terminal.list.subscribe terminal.create terminal.rename terminal.subscribe terminal.kill terminal.capture
schedule.list schedule.inspect schedule.logs schedule.create schedule.update schedule.pause schedule.resume schedule.delete schedule.run_once
daemon.config.get daemon.config.set daemon.get_status daemon.host_stats diagnostics publication.status publication.authorize publication.stop
session.events.set_subscription subscription.release creation.subscribe
voice.mode.set
share.list share.set share.groups.list share.remove server.restart
bot.get bot.setup bot.update bot.permissions.update bot.pause bot.resume bot.remove
bot.conversation.list bot.conversation.open bot.conversation.reset bot.context.reset bot.message.send
bot.history.get bot.turn.get bot.turn.cancel bot.memory.get bot.memory.update bot.notifications.list
bot.ticket.list bot.ticket.get bot.ticket.update bot.ticket.answer bot.chat.list bot.chat.update
bot.channel.list bot.channel.types bot.channel.status bot.channel.create bot.channel.update bot.channel.delete
bot.channel.telegram.pair.start bot.channel.telegram.pair.status bot.channel.telegram.pair.cancel
bot.channel.imessage.pair.start bot.channel.imessage.pair.status bot.channel.imessage.pair.cancel
bot.channel.feishu.scan.start bot.channel.feishu.scan.status bot.channel.feishu.scan.cancel
bot.channel.weixin.scan.start bot.channel.weixin.scan.status bot.channel.weixin.scan.cancel
bot.channel.qq.scan.start bot.channel.qq.scan.status bot.channel.qq.scan.cancel
bot.channel.feishu.connect bot.channel.lark.connect bot.channel.qq.connect
bot.channel.webhook.create bot.channel.webhook.rotate bot.channel.github.create bot.channel.github.configure
";

const EVENTS: &[&str] = &[
    SINGLE,
    "connection.ping",
    "session.heartbeat",
    "terminal.input",
    "dictation.stream.start",
    "dictation.stream.chunk",
    "dictation.stream.finish",
    "dictation.stream.cancel",
    "voice.audio.chunk",
    "voice.audio.played",
];

fn hello() -> Value {
    let caps = METHODS
        .split_whitespace()
        .map(|m| format!("{m}.request"))
        .chain(EVENTS.iter().copied().map(str::to_owned))
        .collect::<Vec<_>>();
    json!({"type":"hello","client_id":"ait-gpui","protocol":{"major":1,"min_minor":0,"max_minor":0},
        "capabilities":caps,"required_capabilities":[SINGLE]})
}

#[derive(Clone)]
pub struct Server {
    pub id: String,
    pub instance: String,
    pub version: String,
    pub address: String,
    pub features: HashSet<String>,
    methods: HashSet<String>,
}

fn strings(v: &Value) -> HashSet<String> {
    v.as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect()
}

impl Server {
    fn parse(handshake: &Value, address: String) -> Result<Self> {
        let info = &handshake["info"];
        ensure!(
            handshake["type"] == "server_info"
                && info["protocol"]["major"] == 1
                && info["protocol"]["minor"] == 0,
            "Host does not support Ait single-connection v1."
        );
        let mut methods = strings(&handshake["negotiated_capabilities"]);
        ensure!(methods.contains(SINGLE), "This host requires a newer aitd.");
        let installed = strings(&info["implemented_capabilities"]);
        if !installed.is_empty() {
            methods.retain(|m| installed.contains(m));
        }
        Ok(Self {
            id: info["server_id"]
                .as_str()
                .context("Missing Ait host identity")?
                .to_owned(),
            instance: info["instance_id"].as_str().unwrap_or_default().to_owned(),
            version: info["version"].as_str().unwrap_or("unknown").to_owned(),
            features: strings(&info["features"]),
            address,
            methods,
        })
    }
    pub fn supports_event(&self, method: &str) -> bool {
        self.methods.contains(method)
    }
    pub fn supports(&self, method: &str) -> bool {
        self.methods.contains(&format!("{method}.request"))
    }
}

pub enum Event {
    Connected(Server),
    Disconnected(String),
    Response(u64, Reply),
    Push(String, Value),
    Terminal {
        slot: u8,
        restore: bool,
        data: Vec<u8>,
    },
    Resize {
        slot: u8,
        rows: u16,
        cols: u16,
    },
    Latency(u128),
}

enum Outbound {
    Request(u64, &'static str, Value),
    Upload(u64, crate::model::LocalFile),
    Event(&'static str, Value),
    Binary(Vec<u8>),
}

pub struct Client {
    tx: Sender<Outbound>,
    worker: JoinHandle<()>,
    serial: u64,
}

impl Drop for Client {
    fn drop(&mut self) {
        self.worker.abort();
    }
}

impl Client {
    pub fn start(runtime: &Handle, daemon: LocalDaemon, target: Target) -> (Self, Receiver<Event>) {
        let (tx, rx) = async_channel::bounded(256);
        let (incoming, events) = async_channel::bounded(256);
        let worker = runtime.spawn(async move {
            let result = async {
                let (socket, server) = match &target {
                    Target::Online(remote) => timeout(Duration::from_secs(45), open_remote(remote))
                        .await
                        .context("Timed out connecting to an online Ait host")??,
                    _ => {
                        let endpoint = daemon.endpoint(&target).await?;
                        let (socket, server) = timeout(Duration::from_secs(12), open(endpoint))
                            .await
                            .context("Timed out connecting to Ait")??;
                        (Wire::Direct(socket), server)
                    }
                };
                Session::new(socket, server, incoming.clone()).run(rx).await
            }
            .await;
            if let Err(err) = result {
                let _ = incoming.send(Event::Disconnected(format!("{err:#}"))).await;
            }
        });
        (
            Self {
                tx,
                worker,
                serial: 0,
            },
            events,
        )
    }

    fn send(&self, packet: Outbound) -> Result<()> {
        self.tx
            .try_send(packet)
            .map_err(|_| anyhow::anyhow!("Ait is offline or its outgoing queue is full."))
    }

    pub fn request(&mut self, method: &'static str, params: Value) -> Result<u64> {
        self.serial += 1;
        self.send(Outbound::Request(self.serial, method, params))?;
        Ok(self.serial)
    }

    pub fn heartbeat(&self, params: Value) {
        let _ = self.signal("session.heartbeat", params);
    }

    pub fn signal(&self, method: &'static str, params: Value) -> Result<()> {
        ensure!(EVENTS.contains(&method), "Unknown Ait event.");
        self.send(Outbound::Event(method, params))
    }

    pub fn terminal(&self, slot: u8, resize: bool, data: &[u8]) -> Result<()> {
        for bytes in data.chunks(16 * 1024) {
            self.send(Outbound::Binary(frames::pty(slot, resize, bytes)))?;
        }
        Ok(())
    }
}

fn bearer_request(
    endpoint: &Endpoint,
) -> Result<tokio_tungstenite::tungstenite::handshake::client::Request> {
    let mut request = endpoint.url.as_str().into_client_request()?;
    let mut auth = HeaderValue::from_str(&format!("Bearer {}", endpoint.token))?;
    auth.set_sensitive(true);
    request.headers_mut().insert(AUTHORIZATION, auth);
    Ok(request)
}
async fn open(endpoint: Endpoint) -> Result<(Peer, Server)> {
    let request = bearer_request(&endpoint)?;
    let config = WebSocketConfig::default()
        .max_message_size(Some(FRAME_BYTES))
        .max_frame_size(Some(FRAME_BYTES));
    let peer = if let Some(route) = &endpoint.tunnel {
        let (child, pipe) = route.connect()?;
        let (socket, _) = client_async_with_config(request, pipe, Some(config))
            .await
            .map_err(|error| match error {
                SocketError::Http(r) if matches!(r.status().as_u16(), 401 | 403) => {
                    anyhow::anyhow!("The remote daemon refused this API token.")
                }
                _ => anyhow::anyhow!(
                    "Cannot open {}. Check your SSH key, known hosts and remote daemon port.",
                    route.label()
                ),
            })?;
        Peer {
            socket: Box::new(socket),
            _tunnel: Some(Box::new(child)),
        }
    } else {
        let (socket, _) = connect_async_with_config(request, Some(config), true)
            .await
            .map_err(|error| match error {
                SocketError::Http(r) if matches!(r.status().as_u16(), 401 | 403) => {
                    anyhow::anyhow!("The host refused this API token. Check the host and token.")
                }
                _ => anyhow::anyhow!("Cannot connect to {}. {error}", endpoint.address()),
            })?;
        Peer {
            socket: Box::new(socket),
            _tunnel: None,
        }
    };
    let (peer, server) = greet(peer, endpoint.address()).await?;
    endpoint.verify_server(&server.id)?;
    Ok((peer, server))
}

async fn greet(mut peer: Peer, address: String) -> Result<(Peer, Server)> {
    let socket = &mut peer.socket;
    socket.send(Message::text(hello().to_string())).await?;
    while let Some(message) = socket.next().await {
        match message? {
            Message::Text(text) => {
                let value: Value = serde_json::from_str(&text)?;
                let server = Server::parse(&value, address)?;
                return Ok((peer, server));
            }
            Message::Ping(_) => socket.flush().await?,
            _ => break,
        }
    }
    bail!("The host closed during the Ait handshake.")
}

async fn open_remote(remote: &crate::online::Remote) -> Result<(Wire, Server)> {
    let channel = remote.open(hello().to_string()).await?;
    let Message::Text(text) = channel.next().await? else {
        bail!("Missing online host greeting.")
    };
    let data: Value = serde_json::from_str(&text)?;
    let mut server = Server::parse(&data, remote.name())?;
    ensure!(!server.instance.is_empty(), "Missing online host instance.");
    server.id = remote.server_key(&server.id)?;
    Ok((Wire::Relay(channel), server))
}
enum Wire {
    Direct(Peer),
    Relay(crate::online::Channel),
}
impl Wire {
    async fn next(&mut self) -> Result<Message> {
        match self {
            Self::Direct(peer) => Ok(peer
                .socket
                .next()
                .await
                .context("Disconnected from Ait")??),
            Self::Relay(channel) => channel.next().await,
        }
    }
    async fn send(&mut self, message: Message) -> Result<()> {
        match self {
            Self::Direct(peer) => Ok(peer.socket.send(message).await?),
            Self::Relay(channel) => channel.send(message).await,
        }
    }
    async fn flush(&mut self) -> Result<()> {
        if let Self::Direct(peer) = self {
            peer.socket.flush().await?;
        }
        Ok(())
    }
}

struct Pending {
    method: &'static str,
    deadline: Instant,
    file: Option<FileRead>,
    upload: Option<upload::FileUpload>,
}
struct Session {
    socket: Wire,
    server: Server,
    events: Sender<Event>,
    pending: HashMap<u64, Pending>,
    chunks: Option<Chunks>,
    ping: Option<Instant>,
    next_ping: Instant,
}

impl Session {
    fn new(socket: Wire, server: Server, events: Sender<Event>) -> Self {
        Self {
            socket,
            server,
            events,
            pending: HashMap::new(),
            chunks: None,
            ping: None,
            next_ping: Instant::now(),
        }
    }

    async fn run(mut self, rx: Receiver<Outbound>) -> Result<()> {
        self.events
            .send(Event::Connected(self.server.clone()))
            .await?;
        let mut tick = interval(Duration::from_secs(1));
        tick.set_missed_tick_behavior(MissedTickBehavior::Skip);
        loop {
            tokio::select! {
                message=self.socket.next()=>{
                    match message?{
                        Message::Text(text)=>self.receive(serde_json::from_str(&text)?).await?,
                        Message::Binary(bytes)=>self.binary(&bytes).await?,
                        Message::Ping(_)=>self.socket.flush().await?,
                        Message::Close(_)=>bail!("The host closed the Ait connection."),
                        _=>{}
                    }
                }
                packet=rx.recv()=>match packet {
                    Ok(Outbound::Request(id,method,params))=>self.request(id,method,params).await?,
                    Ok(Outbound::Upload(id, file))=>self.begin_file(id, file).await?,
                    Ok(Outbound::Event(method,params))=>{
                        if self.server.supports_event(method) {
                            self.send(Message::text(json!({"type":"event","method":method,"params":params}).to_string())).await?;
                        }
                    }
                    Ok(Outbound::Binary(bytes))=>self.send(Message::binary(bytes)).await?,
                    Err(_)=>return Ok(()),
                },
                _=tick.tick()=>self.tick().await?,
            }
        }
    }

    async fn send(&mut self, packet: Message) -> Result<()> {
        timeout(Duration::from_secs(15), self.socket.send(packet))
            .await
            .context("Ait socket write timed out")??;
        Ok(())
    }

    async fn reply(&mut self, id: u64, reply: Reply) -> Result<()> {
        self.pending.remove(&id);
        self.events.send(Event::Response(id, reply)).await?;
        Ok(())
    }

    async fn request(&mut self, id: u64, method: &'static str, params: Value) -> Result<()> {
        if !self.server.supports(method) {
            return self
                .reply(id, Err(format!("This host does not support {method}.")))
                .await;
        }
        if self.pending.len() >= 256 {
            return self
                .reply(id, Err("Too many requests in progress.".into()))
                .await;
        }
        let wire = json!({"type":"request","request_id":id.to_string(),"method":format!("{method}.request"),"params":params}).to_string();
        let message = if wire.len() <= FRAME_BYTES {
            Message::text(wire)
        } else {
            if self.chunks.is_some() || !self.server.features.contains("client-message-chunks-v1") {
                return self
                    .reply(
                        id,
                        Err("Large message uploads are busy or unavailable.".into()),
                    )
                    .await;
            }
            let mut upload = match Chunks::new(id as u32, wire.into_bytes()) {
                Ok(upload) => upload,
                Err(e) => return self.reply(id, Err(e.to_string())).await,
            };
            let first = upload.next();
            self.chunks = Some(upload);
            Message::binary(first)
        };
        let seconds = match method {
            "workspace.create" | "agent.create" | "project.github.clone" => 600,
            "provider.snapshot.get"
            | "provider.snapshot.refresh"
            | "agent.refresh"
            | "agent.resume"
            | "agent.import" => 120,
            _ => 60,
        };
        self.pending.insert(
            id,
            Pending {
                method,
                deadline: Instant::now() + Duration::from_secs(seconds),
                file: None,
                upload: None,
            },
        );
        self.send(message).await
    }

    async fn receive(&mut self, mut data: Value) -> Result<()> {
        match data["type"].as_str() {
            Some("response" | "error") => {
                let Some(raw) = data["request_id"].as_str() else {
                    bail!(
                        "Ait protocol error: {}",
                        data["code"].as_str().unwrap_or("missing request ID")
                    )
                };
                if raw == "ping" {
                    if let Some(sent) = self.ping.take() {
                        self.events
                            .send(Event::Latency(sent.elapsed().as_millis()))
                            .await?;
                    }
                    return Ok(());
                }
                let id = raw.parse()?;
                if !self.pending.contains_key(&id) {
                    return Ok(());
                }
                let reply = if data["type"] == "error" {
                    Err(format!(
                        "{} ({})",
                        data["message"].as_str().unwrap_or("Request failed"),
                        data["code"].as_str().unwrap_or("unknown")
                    ))
                } else {
                    Ok(data["result"].take())
                };
                self.reply(id, reply).await?;
            }
            Some("event") => {
                let params = data["params"].take();
                let method = data["method"].as_str().context("Malformed event")?;
                if method == "connection.upload.ack" {
                    self.ack_file(&params).await?;
                } else if method == "connection.chunk.ack" {
                    let transfer = self
                        .chunks
                        .as_mut()
                        .context("Unexpected upload acknowledgement")?;
                    match transfer.acknowledge(&params)? {
                        Some(frame) => self.send(Message::binary(frame)).await?,
                        None => self.chunks = None,
                    }
                } else {
                    self.events.send(Event::Push(method.into(), params)).await?;
                }
            }
            _ => bail!("Unexpected Ait server message."),
        }
        Ok(())
    }

    async fn binary(&mut self, data: &[u8]) -> Result<()> {
        match frames::parse(data)? {
            Frame::Terminal {
                slot,
                restore,
                data,
            } => {
                self.events
                    .send(Event::Terminal {
                        slot,
                        restore,
                        data: data.to_vec(),
                    })
                    .await?;
            }
            Frame::Resize { slot, rows, cols } => {
                self.events.send(Event::Resize { slot, rows, cols }).await?;
            }
            Frame::Begin(id, meta) => {
                if let Some(pending) = self.pending.get_mut(&id) {
                    ensure!(
                        pending.method == "fs.explorer" && pending.file.is_none(),
                        "Unexpected file download"
                    );
                    match FileRead::begin(meta) {
                        Ok(file) => pending.file = Some(file),
                        Err(error) => self.reply(id, Err(error.to_string())).await?,
                    }
                }
            }
            Frame::Chunk(id, data) => {
                if let Some(pending) = self.pending.get_mut(&id) {
                    pending
                        .file
                        .as_mut()
                        .context("Missing file header")?
                        .add(data)?;
                }
            }
            Frame::End(id) => {
                if let Some(pending) = self.pending.remove(&id) {
                    let result = pending
                        .file
                        .context("Missing file data")?
                        .finish()
                        .map_err(|e| e.to_string());
                    self.reply(id, result).await?;
                }
            }
        }
        Ok(())
    }

    async fn tick(&mut self) -> Result<()> {
        let now = Instant::now();
        ensure!(
            !self.chunks.as_ref().is_some_and(Chunks::expired),
            "Ait upload stalled."
        );
        if let Some(ping) = self.ping {
            ensure!(
                ping.elapsed() < Duration::from_secs(20),
                "Ait stopped responding."
            );
        } else if now >= self.next_ping && self.server.methods.contains("connection.ping") {
            self.ping = Some(now);
            self.next_ping = now + Duration::from_secs(15);
            self.send(Message::text(json!({"type":"request","request_id":"ping","method":"connection.ping","params":{"nonce":"gpui"}}).to_string())).await?;
        }
        let expired: Vec<_> = self
            .pending
            .iter()
            .filter(|(_, p)| p.deadline <= now)
            .map(|(id, p)| (*id, p.method))
            .collect();
        for (id, method) in expired {
            // A timed-out subscription may have been created already. Closing
            // this socket releases it even when its response never arrives.
            if method.contains("subscribe")
                || method.ends_with(".set_subscription")
                || matches!(method, "agent.list" | "workspace.list")
            {
                bail!("Timed out subscribing to {method}.");
            }
            self.reply(
                id,
                Err(format!(
                    "{method} timed out. Check the host before retrying."
                )),
            )
            .await?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
