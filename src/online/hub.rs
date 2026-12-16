//! ait-hub-v1. Each business stream receives ordered GPUI daemon frames.
//! Reconnect with a fresh link and restore subscriptions using the usual
//! directory cursor. Never retransmit mutations after uncertain delivery.
use super::*;
use anyhow::{anyhow, bail};
use futures_util::{SinkExt, StreamExt};
use serde_json::json;
use std::collections::{HashMap, VecDeque};
use tokio::{
    net::TcpStream,
    time::{MissedTickBehavior, interval, timeout},
};
use tokio_tungstenite::{
    MaybeTlsStream, WebSocketStream, connect_async_with_config,
    tungstenite::{
        client::IntoClientRequest,
        http::{HeaderValue, header::AUTHORIZATION},
        protocol::WebSocketConfig,
    },
};

type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;
const MAX_HEADER: usize = 4096;
const WINDOW: usize = 1024 * 1024;
const MAX_QUEUE: usize = 4 * WINDOW;
const MAX_SESSIONS: usize = 16;

pub(super) fn encode(header: &Value, body: &[u8]) -> Result<Message> {
    let serialized = serde_json::to_vec(header)?;
    ensure!(
        serialized.len() <= MAX_HEADER && body.len() <= WINDOW,
        "Hub frame exceeds the negotiated limits."
    );
    let mut bytes = Vec::with_capacity(2 + serialized.len() + body.len());
    bytes.extend_from_slice(&(serialized.len() as u16).to_be_bytes());
    bytes.extend_from_slice(&serialized);
    bytes.extend_from_slice(body);
    Ok(Message::binary(bytes))
}
pub(super) fn decode(bytes: &[u8]) -> Result<(Value, &[u8])> {
    ensure!(bytes.len() >= 2, "Truncated Hub frame.");
    let len = usize::from(u16::from_be_bytes([bytes[0], bytes[1]]));
    ensure!(
        (1..=MAX_HEADER).contains(&len)
            && bytes.len() >= 2 + len
            && bytes.len() - len - 2 <= WINDOW,
        "Invalid Hub frame length."
    );
    let header: Value = serde_json::from_slice(&bytes[2..2 + len])?;
    ensure!(header["t"].is_string(), "Missing Hub frame type.");
    Ok((header, &bytes[2 + len..]))
}
async fn write(socket: &mut Socket, header: &Value, body: &[u8]) -> Result<()> {
    let packet = encode(header, body)?;
    timeout(Duration::from_secs(12), socket.send(packet))
        .await
        .context("Hub write timed out")??;
    Ok(())
}
async fn read(socket: &mut Socket) -> Result<(Value, Vec<u8>)> {
    loop {
        match socket.next().await.context("Hub link ended")?? {
            Message::Binary(data) => {
                let (header, payload) = decode(&data)?;
                return Ok((header, payload.to_vec()));
            }
            Message::Ping(_) => socket.flush().await?,
            Message::Pong(_) => continue,
            Message::Close(_) => bail!("The account service closed the connection."),
            _ => bail!("Expected an Ait Hub binary frame."),
        }
    }
}

struct Stream {
    receiver: Sender<Packet>,
    accepted: bool,
    peer_window: Option<usize>,
    consumed: u64,
    received: u64,
    sent: u64,
    credit: u64,
    waiting: VecDeque<Message>,
    bytes: usize,
}
impl Stream {
    fn new(receiver: Sender<Packet>) -> Self {
        Self {
            receiver,
            accepted: false,
            peer_window: None,
            consumed: 0,
            received: 0,
            sent: 0,
            credit: 0,
            waiting: VecDeque::new(),
            bytes: 0,
        }
    }
    fn enqueue(&mut self, message: Message) -> Result<()> {
        ensure!(
            message.is_text() || message.is_binary(),
            "Unsupported Hub payload"
        );
        ensure!(
            message.len() <= self.peer_window.unwrap_or(WINDOW),
            "Payload exceeds remote host window"
        );
        ensure!(
            self.waiting.len() < 1024 && self.bytes + message.len() <= MAX_QUEUE,
            "The remote host is not consuming requests."
        );
        self.bytes += message.len();
        self.waiting.push_back(message);
        Ok(())
    }
    fn ready(&mut self) -> Option<Message> {
        if !self.accepted {
            return None;
        }
        let msg = self.waiting.front()?;
        if self
            .peer_window
            .is_some_and(|w| self.sent - self.credit + msg.len() as u64 > w as u64)
        {
            return None;
        }
        self.bytes -= msg.len();
        self.sent += msg.len() as u64;
        self.waiting.pop_front()
    }
    fn receive(&mut self, header: &Value, body: Vec<u8>) -> Result<()> {
        ensure!(header["z"] != true, "Unnegotiated compressed Hub frame.");
        let length = body.len();
        let (text, charge) = if header["t"] == "accept" {
            ensure!(!self.accepted, "Repeated session handshake");
            if let Some(window) = header["w"].as_u64() {
                ensure!((1..=WINDOW as u64).contains(&window), "Invalid peer window");
                self.peer_window = Some(window as usize);
            }
            self.accepted = true;
            (true, 0)
        } else {
            ensure!(
                self.accepted && matches!(header["pt"].as_str(), Some("text" | "binary")),
                "Invalid Hub session message"
            );
            self.received += length as u64;
            let outstanding = self.received - self.consumed;
            ensure!(
                outstanding <= MAX_QUEUE as u64
                    && (self.peer_window.is_none() || outstanding <= WINDOW as u64),
                "Host exceeded the session receive window."
            );
            (header["pt"] == "text", length)
        };
        let message = if text {
            Message::text(String::from_utf8(body)?)
        } else {
            Message::binary(body)
        };
        self.receiver
            .try_send(Ok((message, charge)))
            .map_err(|_| anyhow!("Desktop queue is full or closed."))
    }
}

struct Link {
    socket: Socket,
    streams: HashMap<Uuid, Stream>,
    received: u64,
    sent: u64,
    version: Option<u64>,
    ping: Duration,
    last_pong: Instant,
    ping_counter: u64,
    max_payload: usize,
    subscribe_shares: bool,
}
impl Link {
    async fn connect(access: &mut auth::Access) -> Result<Self> {
        let ticket = access.ticket().await?;
        let mut url = url::Url::parse(&format!("{}/v1/hub", access.center))?;
        url.set_scheme(if url.scheme() == "https" { "wss" } else { "ws" })
            .map_err(|_| anyhow!("Invalid service address"))?;
        let mut request = url.as_str().into_client_request()?;
        let mut auth = HeaderValue::from_str(&format!("Bearer {ticket}"))?;
        auth.set_sensitive(true);
        request.headers_mut().insert(AUTHORIZATION, auth);
        let limit = Some(WINDOW + MAX_HEADER + 2);
        let config = WebSocketConfig::default()
            .max_message_size(limit)
            .max_frame_size(limit);
        let (mut socket, _) = connect_async_with_config(request, Some(config), true)
            .await
            .map_err(|_| anyhow!("Cannot connect to the Ait Hub."))?;
        write(
            &mut socket,
            &json!({"t":"hello","v":1,"resume":null,"f":FEATURES}),
            &[],
        )
        .await?;
        let (welcome, _) = read(&mut socket).await?;
        ensure!(
            welcome["t"] == "welcome"
                && welcome["v"] == 1
                && welcome["resumed"] == false
                && welcome["node_id"] == access.node
                && welcome["resume_token"].is_string(),
            "Invalid Hub welcome or node identity."
        );
        ensure!(
            FEATURES.iter().all(|f| welcome["f"]
                .as_array()
                .is_some_and(|all| all.iter().any(|v| v == *f))),
            "The account service is missing Hub capabilities."
        );
        let ping = Duration::from_secs(welcome["ping_seconds"].as_u64().unwrap_or(20).clamp(1, 60));
        let max_payload = welcome["max_payload"]
            .as_u64()
            .unwrap_or(WINDOW as u64)
            .clamp(1, WINDOW as u64) as usize;
        write(&mut socket, &json!({"t":"state","visible":true}), &[]).await?;
        Ok(Self {
            socket,
            streams: HashMap::new(),
            received: 0,
            sent: 0,
            version: None,
            ping,
            last_pong: Instant::now(),
            ping_counter: 0,
            max_payload,
            subscribe_shares: welcome["center_methods"]
                .as_array()
                .is_some_and(|methods| methods.iter().any(|m| m == "share.subscribe")),
        })
    }
    async fn sequenced(&mut self, mut header: Value, body: &[u8]) -> Result<()> {
        ensure!(
            body.len() <= self.max_payload,
            "Hub message larger than the negotiated limit."
        );
        self.sent += 1;
        header["seq"] = json!(self.sent);
        write(&mut self.socket, &header, body).await
    }
    async fn close(&mut self, id: Uuid, error: Option<anyhow::Error>) -> Result<()> {
        if let Some(stream) = self.streams.remove(&id) {
            if let Some(err) = error {
                let _ = stream.receiver.try_send(Err(err));
            }
            self.sequenced(json!({"t":"close","s":id,"code":"closed"}), &[])
                .await?;
        }
        Ok(())
    }
    async fn pump(&mut self, id: Uuid) -> Result<()> {
        while let Some(message) = self.streams.get_mut(&id).and_then(Stream::ready) {
            let pt = if message.is_text() { "text" } else { "binary" };
            self.sequenced(json!({"t":"msg","s":id,"pt":pt}), &message.into_data())
                .await?;
        }
        Ok(())
    }

    async fn command(&mut self, command: Control, state: &watch::Sender<Snapshot>) -> Result<()> {
        match command {
            Control::Open {
                id,
                resource,
                events,
                hello,
                download,
            } => {
                let node = match resource.resolve(&state.borrow(), download) {
                    Ok(node) => node,
                    Err(error) => {
                        let _ = events.try_send(Err(error));
                        return Ok(());
                    }
                };
                if self.streams.len() >= MAX_SESSIONS || events.is_closed() {
                    let _ = events.try_send(Err(anyhow!("Host unavailable or too many sessions.")));
                    return Ok(());
                }
                self.streams.insert(id, Stream::new(events));
                let mut header = json!({"t":"open","s":id,"to":{"node":node},"w":WINDOW});
                if let Some(share) = resource.share() {
                    header["share"] = json!(share.share_id);
                }
                if download {
                    header["k"] = json!("download");
                }
                self.sequenced(header, hello.as_bytes()).await?;
            }
            Control::Close(id) => self.close(id, None).await?,
            Control::Send(id, msg) => {
                if let Some(stream) = self.streams.get_mut(&id) {
                    if let Err(err) = stream.enqueue(msg) {
                        self.close(id, Some(err)).await?;
                    } else {
                        self.pump(id).await?;
                    }
                }
            }
            Control::Consumed(id, delta) => {
                if let Some(stream) = self.streams.get_mut(&id) {
                    stream.consumed += delta as u64;
                    if stream.peer_window.is_some() {
                        write(
                            &mut self.socket,
                            &json!({"t":"credit","s":id,"c":stream.consumed}),
                            &[],
                        )
                        .await?;
                    }
                }
            }
        }
        Ok(())
    }
    async fn handle(
        &mut self,
        header: Value,
        body: Vec<u8>,
        state: &watch::Sender<Snapshot>,
    ) -> Result<()> {
        let kind = header["t"].as_str().unwrap_or_default();
        let session = header["s"].as_str().and_then(|s| Uuid::parse_str(s).ok());
        match kind {
            "error" => bail!("The account service rejected this Hub link."),
            "pong" => {
                if header["n"] == self.ping_counter {
                    self.last_pong = Instant::now();
                }
                return Ok(());
            }
            "ack" => return Ok(()),
            "credit" => {
                if let Some(id) = session
                    && let Some(stream) = self.streams.get_mut(&id)
                    && let Some(c) = header["c"].as_u64()
                    && c > stream.credit
                {
                    if c > stream.sent {
                        self.close(id, Some(anyhow!("Invalid credit grant")))
                            .await?;
                    } else {
                        stream.credit = c;
                        self.pump(id).await?;
                    }
                }
                return Ok(());
            }
            _ => {}
        }
        let Some(seq) = header["seq"].as_u64() else {
            return Ok(());
        };
        if seq <= self.received {
            return Ok(());
        }
        self.received = seq;
        write(&mut self.socket, &json!({"t":"ack","a":seq}), &[]).await?;
        if kind == "hosts" {
            let list: Value = serde_json::from_slice(&body)?;
            let ver = header["ver"]
                .as_u64()
                .context("Missing Hub host-list version")?;
            let full = header["full"] == true;
            let mut next = state.borrow().clone();
            if full {
                next.hosts = serde_json::from_value(list["hosts"].clone())?;
            } else {
                ensure!(
                    self.version.and_then(|v| v.checked_add(1)) == Some(ver),
                    "Missed an online host change. Reconnecting."
                );
                if let Some(remove) = list["remove"].as_array() {
                    next.hosts
                        .retain(|h| !remove.iter().any(|id| id == &h.host_id));
                }
                if let Some(upsert) = list["upsert"].as_array() {
                    for value in upsert {
                        let host: Host = serde_json::from_value(value.clone())?;
                        next.hosts.retain(|h| h.host_id != host.host_id);
                        next.hosts.push(host);
                    }
                }
            }
            next.hosts.retain(|h| !h.host_id.is_empty());
            next.hosts
                .sort_by_cached_key(|host| (!host.online(), host.name.to_lowercase()));
            next.phase = Phase::Online;
            state.send_replace(next);
            self.version = Some(ver);
            if std::mem::take(&mut self.subscribe_shares) {
                self.sequenced(
                    json!({"t":"call","id":Uuid::new_v4(),"method":"share.subscribe"}),
                    b"{}",
                )
                .await?;
            }
            return Ok(());
        }
        if kind == "share_presence" {
            let list: Value = serde_json::from_slice(&body)?;
            let shares = list["shares"]
                .as_array()
                .context("Invalid share list.")?
                .iter()
                .filter_map(|entry| serde_json::from_value::<Share>(entry.clone()).ok())
                .filter(Share::valid)
                .collect();
            state.send_modify(|s| s.shares = shares);
            return Ok(());
        }
        let Some(id) = session else { return Ok(()) };
        match kind {
            "accept" | "msg" => {
                if let Some(stream) = self.streams.get_mut(&id)
                    && let Err(error) = stream.receive(&header, body)
                {
                    self.close(id, Some(error)).await?;
                }
            }
            "close" => {
                if let Some(stream) = self.streams.remove(&id) {
                    let _ = stream
                        .receiver
                        .try_send(Err(anyhow!("The online host closed this session.")));
                }
            }
            _ => {}
        }
        Ok(())
    }
    async fn serve(
        &mut self,
        commands: &Receiver<Control>,
        state: &watch::Sender<Snapshot>,
    ) -> Result<()> {
        let mut timer = interval(self.ping);
        timer.set_missed_tick_behavior(MissedTickBehavior::Delay);
        let start = Instant::now();
        loop {
            tokio::select! {
                result=read(&mut self.socket)=>{
                    let (header,body)=result?;
                    self.handle(header,body,state).await?;
                },
                cmd=commands.recv()=>{
                    self.command(cmd.context("Account closed")?,state).await?;
                },
                _=timer.tick()=>{
                    ensure!(self.version.is_some() || start.elapsed()<Duration::from_secs(35),"Timed out waiting for the online hosts.");
                    ensure!(self.last_pong.elapsed()<=self.ping*2+Duration::from_secs(15),"Hub heartbeat expired.");
                    self.ping_counter+=1;
                    write(&mut self.socket,&json!({"t":"ping","n":self.ping_counter}),&[]).await?;
                    let abandoned=self.streams.iter().filter_map(|(id,s)|s.receiver.is_closed().then_some(*id)).collect::<Vec<_>>();
                    for id in abandoned{self.close(id,None).await?;}
                }
            }
        }
    }
}
pub(super) async fn run(
    access: &mut auth::Access,
    commands: Receiver<Control>,
    state: &watch::Sender<Snapshot>,
) {
    let mut failures = 0u32;
    loop {
        let result = match timeout(Duration::from_secs(30), Link::connect(access)).await {
            Ok(Ok(mut link)) => {
                let result = link.serve(&commands, state).await;
                if link.version.is_some() {
                    failures = 0;
                }
                result
            }
            Ok(Err(e)) => Err(e),
            Err(_) => Err(anyhow!("Account service timed out.")),
        };
        let message = result
            .err()
            .map_or_else(|| "Hub link closed".into(), |e| e.to_string());
        if commands.is_closed() {
            return;
        }
        failures += 1;
        state.send_modify(|s| {
            s.phase = Phase::Retrying(message);
            s.hosts.clear();
            s.shares.clear();
        });
        tokio::time::sleep(Duration::from_secs(1 << failures.min(5))).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn codec_enforces_bounds() {
        let header = json!({"t":"msg","seq":1,"s":"a","pt":"binary"});
        let bytes = encode(&header, &[0, 255, 1]).unwrap().into_data();
        let (h, data) = decode(&bytes).unwrap();
        assert_eq!(h, header);
        assert_eq!(data, [0, 255, 1]);
        assert!(decode(&[1]).is_err());
        assert!(decode(&[0, 2, 0]).is_err());
        assert!(encode(&header, &vec![0; WINDOW + 1]).is_err());
    }
    #[test]
    fn cumulative_flow_control_preserves_message_order() {
        let (tx, rx) = async_channel::bounded(3);
        let mut stream = Stream::new(tx);
        stream
            .receive(&json!({"t":"accept","w":4}), b"hello".to_vec())
            .unwrap();
        assert_eq!(rx.try_recv().unwrap().unwrap().1, 0);
        stream.enqueue(Message::text("123")).unwrap();
        stream.enqueue(Message::text("45")).unwrap();
        assert_eq!(stream.ready().unwrap(), Message::text("123"));
        assert!(stream.ready().is_none());
        stream.credit = 1;
        assert_eq!(stream.ready().unwrap(), Message::text("45"));
        assert_eq!(stream.bytes, 0);
        assert!(stream.enqueue(Message::text("12345")).is_err());
    }
}
