//! An offline account gateway. Only a locally generated challenge passes the
//! exchange. Synthetic sessions test stream isolation and identity checks.
use super::*;
use crate::{
    host::{LocalDaemon, Target},
    transport::{Client, Event},
};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use futures_util::{SinkExt, StreamExt};
use serde_json::json;
use sha2::{Digest, Sha256};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::TcpListener,
    time::timeout,
};
use tokio_tungstenite::{
    accept_hdr_async,
    tungstenite::handshake::server::{Request, Response},
};

async fn http(
    listener: &TcpListener,
    method: &str,
    path: &str,
    authenticated: bool,
    answer: Value,
) -> Value {
    let (socket, _) = listener.accept().await.unwrap();
    let mut reader = BufReader::new(socket);
    let mut length = 0;
    let mut authorized = false;
    let mut line = String::new();
    reader.read_line(&mut line).await.unwrap();
    assert_eq!(line, format!("{method} /api{path} HTTP/1.1\r\n"));
    loop {
        line.clear();
        reader.read_line(&mut line).await.unwrap();
        if line == "\r\n" {
            break;
        }
        let (header, value) = line.trim().split_once(": ").unwrap();
        match header.to_ascii_lowercase().as_str() {
            "content-length" => length = value.parse::<usize>().unwrap(),
            "authorization" => {
                assert_eq!(value, "Bearer offline-test");
                authorized = true;
            }
            _ => {}
        }
    }
    assert_eq!(authorized, authenticated);
    let mut body = vec![0; length];
    reader.read_exact(&mut body).await.unwrap();
    let json = answer.to_string();
    reader.get_mut().write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{json}", json.len()).as_bytes()).await.unwrap();
    if body.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&body).unwrap()
    }
}

const SHARE: &str = "ff432cea-d6c6-477f-a602-0d5fb85bac55";

async fn gateway(listener: TcpListener, challenge: Receiver<String>) {
    http(
        &listener,
        "GET",
        "/v1/auth/providers",
        false,
        json!({"authing_enabled":true,"native_login_enabled":true}),
    )
    .await;
    let exchange = http(&listener, "POST", "/v1/auth/client/exchange", false, json!({"access_token":"offline-test","expires_in":600,"user":{"display_name":"Offline user","email":"offline@example.test"}})).await;
    assert_eq!(exchange["code"], "a".repeat(64));
    let verifier = exchange["code_verifier"].as_str().unwrap();
    assert_eq!(
        URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes())),
        challenge.recv().await.unwrap()
    );
    let reg = http(
        &listener,
        "POST",
        "/v1/nodes/register",
        true,
        json!({"node_id":"local","node_session_id":"lease","hub_features":["lease","hosts","state","credit","download","bulk"],"hub_ticket":"f".repeat(64),"hub_path":"/v1/hub","hub_ep":"access"}),
    )
    .await;
    assert!(reg["runtime"].is_null());
    assert!(reg["installation_id"].is_string());
    let (connection, _) = listener.accept().await.unwrap();
    let mut ws = accept_hdr_async(connection, |req: &Request, res: Response| {
        assert_eq!(req.uri().path(), "/api/v1/hub");
        assert_eq!(
            req.headers()["authorization"],
            format!("Bearer {}", "f".repeat(64))
        );
        Ok(res)
    })
    .await
    .unwrap();
    let mut seq = 0;
    let mut opened = 0;
    let mut credited = false;
    let mut completed = false;
    let mut guest_sessions = 0;
    while let Some(Ok(msg)) = ws.next().await {
        if msg.is_close() {
            break;
        }
        let (h, data) = hub::decode(&msg.into_data())
            .map(|(h, d)| (h, d.to_vec()))
            .unwrap();
        let id = &h["s"];
        let mut replies = Vec::new();
        match h["t"].as_str().unwrap() {
            "hello" => {
                assert_eq!(h["v"], 1);
                replies.push((json!({"t":"welcome","node_id":"local","v":1,"link":"session","resume_token":"opaque","ping_seconds":10,"recv":0,"resumed":false,"f":FEATURES,"center_methods":["share.subscribe"]}), vec![]));
                let host = json!({"host_id":"one","node_id":"agent","server_id":"host","instance_id":"instance","name":"Offline host","state":"online","f":["download"]});
                replies.push((
                    json!({"t":"hosts","full":true,"ver":1}),
                    json!({"hosts":[host,{"name":"Departing","host_id":"old","state":"offline"}]})
                        .to_string()
                        .into_bytes(),
                ));
                replies.push((
                    json!({"t":"hosts","ver":2}),
                    json!({"remove":["old"]}).to_string().into_bytes(),
                ));
            }
            "ping" => replies.push((json!({"t":"pong","n":h["n"]}), vec![])),
            "call" => {
                assert_eq!(h["method"], "share.subscribe");
                assert_eq!(data, b"{}");
                let body = json!({"shares":[{
                    "shareId":SHARE,"hostId":"other","nodeId":"guest-node","hostName":"Provider",
                    "resourceKey":"workspace-key","resourceKind":"workspace","displayName":"Shared project",
                    "owner":{"userId":"sample","displayName":"User"},"permission":"operate","state":"online"
                }]});
                replies.push((json!({"t":"share_presence"}), body.to_string().into_bytes()));
            }
            "open" if h["share"] == SHARE && h["k"].is_null() => {
                assert_eq!(h["to"]["node"], "guest-node");
                assert_eq!(
                    serde_json::from_slice::<Value>(&data).unwrap()["type"],
                    "hello"
                );
                guest_sessions += 1;
                let server = json!({
                    "type":"server_info",
                    "info":{"server_id":"host","instance_id":"instance","protocol":{"major":1,"minor":0}},
                    "negotiated_capabilities":["connection.single.v1","project.list.request"]
                });
                replies.push((
                    json!({"t":"accept","s":id,"w":1048576}),
                    server.to_string().into_bytes(),
                ));
            }
            "open" if h["k"] == "download" => {
                assert_eq!(h["to"]["node"], "agent");
                assert_eq!(
                    serde_json::from_slice::<Value>(&data).unwrap(),
                    json!({"token":"test-download"})
                );
                replies.push((json!({"t":"accept","s":id,"w":1048576}), vec![]));
                replies.push((
                    json!({"t":"msg","s":id,"pt":"text"}),
                    json!({"type":"download.headers","status":200,"content_length":5})
                        .to_string()
                        .into_bytes(),
                ));
                replies.push((json!({"t":"msg","s":id,"pt":"binary"}), vec![0, 1, 2]));
                replies.push((json!({"t":"msg","s":id,"pt":"binary"}), vec![3, 255]));
                replies.push((
                    json!({"t":"msg","s":id,"pt":"text"}),
                    json!({"type":"download.end","bytes":5})
                        .to_string()
                        .into_bytes(),
                ));
            }
            "open" => {
                assert_eq!(h["to"]["node"], "agent");
                assert_eq!(
                    serde_json::from_slice::<Value>(&data).unwrap()["type"],
                    "hello"
                );
                opened += 1;
                let server = if opened == 1 { "host" } else { "mismatch" };
                replies.push((
                    json!({"t":"accept","s":id,"w":1048576}),
                    json!({"type":"server_info","info":{"server_id":server,"instance_id":"instance","protocol":{"major":1,"minor":0}},"negotiated_capabilities":["connection.single.v1","project.list.request"]}).to_string().into_bytes(),
                ));
            }
            "msg" => {
                if h["pt"] == "text" {
                    let req: Value = serde_json::from_slice(&data).unwrap();
                    if req["type"] == "download.complete" {
                        completed = true;
                        continue;
                    }
                    assert_eq!(req["method"], "project.list.request");
                    let reply = json!({"type":"response","request_id":req["request_id"],"result":{"projects":[{"projectId":"sample"}]}});
                    replies.push((
                        json!({"t":"msg","s":id,"pt":"text"}),
                        reply.to_string().into_bytes(),
                    ));
                } else {
                    assert_eq!(data, &[2, 9, b'x']);
                    replies.push((json!({"t":"msg","s":id,"pt":"binary"}), vec![1, 9, b'y']));
                }
            }
            "credit" => {
                credited = true;
                assert!(h["c"].as_u64().unwrap() > 0);
            }
            "state" | "ack" | "close" => {}
            _ => panic!("unexpected Hub frame"),
        }
        for (mut header, payload) in replies {
            if !matches!(header["t"].as_str(), Some("welcome" | "pong")) {
                seq += 1;
                header["seq"] = json!(seq);
            }
            ws.send(hub::encode(&header, &payload).unwrap())
                .await
                .unwrap();
        }
        if h["pt"] == "binary" {
            device_flow(&listener).await;
            let contact = http(
                &listener,
                "POST",
                &format!("/v1/shares/{SHARE}/invitations"),
                true,
                json!({"token":"d".repeat(64)}),
            )
            .await;
            assert_eq!(contact, json!({"username":"alice"}));
        }
    }
    assert_eq!(opened, 2);
    assert_eq!(guest_sessions, 1);
    assert!(credited);
    assert!(completed);
    http(
        &listener,
        "DELETE",
        "/v1/node-sessions/lease",
        true,
        Value::Null,
    )
    .await;
}
async fn device_flow(listener: &TcpListener) {
    let machine = http(
        listener,
        "POST",
        "/v1/auth/device/authorize",
        false,
        json!({
            "device_code":"a".repeat(64),"user_code":"12ab-34cd-56ef","interval":5,"expires_in":600
        }),
    )
    .await;
    assert_eq!(machine["client_id"], "ait-daemon");
    assert_eq!(machine["machine"]["display_name"], "Test local host");
    let approved = http(listener, "POST", "/v1/auth/device/approve", true, json!({})).await;
    assert_eq!(approved, json!({"user_code":"12ab-34cd-56ef"}));
}

#[tokio::test]
#[ignore = "Requires loopback networking. The browser, Ait account service and host are simulated locally."]
async fn online_loopback() {
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    timeout(Duration::from_secs(16), async {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let center = format!("http://{}/api", listener.local_addr().unwrap());
        let (tx, rx) = async_channel::bounded(1);
        let service = tokio::spawn(gateway(listener, rx));
        let (account, browser) = Account::login(
            &Handle::current(),
            center.clone(),
            Uuid::new_v4().to_string(),
        );
        let url = url::Url::parse(&browser.recv().await.unwrap()).unwrap();
        assert!(
            url.as_str()
                .starts_with(&format!("{center}/v1/auth/authorize?"))
        );
        let field = |key: &str| {
            url.query_pairs()
                .find(|(k, _)| k == key)
                .unwrap()
                .1
                .into_owned()
        };
        tx.send(field("code_challenge")).await.unwrap();
        let redirect = field("redirect_uri");
        assert!(redirect.starts_with("http://127.0.0.1:"));
        let invalid = reqwest::get(format!("{redirect}?code={}&state=invalid", "a".repeat(64)))
            .await
            .unwrap();
        assert_eq!(invalid.status(), 400);
        let valid = reqwest::get(format!(
            "{redirect}?code={}&state={}",
            "a".repeat(64),
            field("state")
        ))
        .await
        .unwrap();
        assert_eq!(valid.status(), 200);
        let mut state = account.state.clone();
        let (host, share) = loop {
            let snapshot = state.borrow_and_update().clone();
            if let Phase::Failed(reason) | Phase::Retrying(reason) = snapshot.phase {
                panic!("{reason}");
            }
            if snapshot.hosts.len() == 1 && snapshot.shares.len() == 1 {
                break (snapshot.hosts[0].clone(), snapshot.shares[0].clone());
            }
            state.changed().await.unwrap();
        };
        let start = || {
            Client::start(
                &Handle::current(),
                LocalDaemon::default(),
                Target::Online(account.remote(host.clone())),
            )
        };
        let (mut client, events) = start();
        assert!(matches!(events.recv().await.unwrap(), Event::Connected(_)));
        let serial = client.request("project.list", json!({})).unwrap();
        let Event::Response(id, Ok(data)) = events.recv().await.unwrap() else {
            panic!("missing project list")
        };
        assert_eq!(id, serial);
        assert_eq!(data["projects"][0]["projectId"], "sample");
        let (_second, other) = start();
        let Event::Disconnected(reason) = other.recv().await.unwrap() else {
            panic!("unexpected host was accepted")
        };
        assert!(reason.contains("identity"));
        let mut altered = share.clone();
        altered.resource_key = "unshared".to_owned();
        assert!(account.shared(altered).open("{}".into()).await.is_err());
        let guest = account.shared(share);
        assert_eq!(guest.share().unwrap().owner(), "User");
        assert!(!guest.owns("one"));
        let (mut shared, frames) = Client::start(
            &Handle::current(),
            LocalDaemon::default(),
            Target::Online(guest),
        );
        let Event::Connected(server) = frames.recv().await.unwrap() else {
            panic!("shared session did not open")
        };
        assert_eq!(server.id, format!("shared:{center}:{SHARE}:host"));
        let serial = shared.request("project.list", json!({})).unwrap();
        let Event::Response(id, Ok(data)) = frames.recv().await.unwrap() else {
            panic!("missing guest project list")
        };
        assert_eq!(id, serial);
        assert_eq!(data["projects"][0]["projectId"], "sample");
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("via-hub.dat");
        let transfer =
            crate::transport::Download::grant(&json!({"token":"test-download","size":5})).unwrap();
        transfer
            .save(
                LocalDaemon::default(),
                Target::Online(account.remote(host.clone())),
                &path,
            )
            .await
            .unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), vec![0, 1, 2, 3, 255]);
        client.terminal(9, false, b"x").unwrap();
        let Event::Terminal { slot, data, .. } = events.recv().await.unwrap() else {
            panic!("missing terminal output")
        };
        assert_eq!((slot, data), (9, vec![b'y']));
        let id = Uuid::new_v4().to_string();
        assert!(
            account
                .authorize_host(id.clone(), "test".into(), "Test local host".into())
                .await
                .is_err()
        );
        let auth = account
            .device_request(id, "test".into(), "Test local host".into())
            .await
            .unwrap();
        assert_eq!(auth["kind"], "device_code");
        assert_eq!(auth["user_code"], "12ab-34cd-56ef");
        assert!(auth.get("access_token").is_none());
        let id = Uuid::parse_str(SHARE).unwrap();
        assert!(account.invite("mismatch", id, "@alice").await.is_err());
        let link = account.invite("host", id, "@alice").await.unwrap();
        assert_eq!(
            link,
            format!(
                "{}/dash/share-invite#{}",
                center.trim_end_matches("/api"),
                "d".repeat(64)
            )
        );
        account.logout();
        assert!(!account.registered("host"));
        assert!(matches!(
            events.recv().await.unwrap(),
            Event::Disconnected(_)
        ));
        service.await.unwrap();
    })
    .await
    .expect("account test timed out");
}
