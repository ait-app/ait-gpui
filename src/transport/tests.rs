use super::*;

#[test]
fn negotiation_uses_only_installed_methods() {
    let handshake = json!({"type":"server_info","info":{"server_id":"host","protocol":{"major":1,"minor":0},
        "implemented_capabilities":["workspace.list.request"]},"negotiated_capabilities":[SINGLE,"workspace.list.request","agent.list.request"]});
    let server = Server::parse(&handshake, "local".into()).unwrap();
    assert!(server.supports("workspace.list"));
    assert!(!server.supports("agent.list"));
    assert!(Server::parse(&json!({"type":"server_info","info":{}}), "local".into()).is_err());
    let caps = strings(&hello()["capabilities"]);
    assert!(caps.len() < 512);
    assert_eq!(
        caps.len(),
        METHODS.split_whitespace().count() + EVENTS.len()
    );
}

struct Probe {
    pairing_cancels: Vec<&'static str>,
    features: HashSet<String>,
    client: Client,
    events: Receiver<Event>,
    pushes: Vec<(String, Value)>,
    terminal: Vec<u8>,
}

impl Probe {
    async fn event(&mut self) -> Option<(u64, Value)> {
        match timeout(Duration::from_secs(20), self.events.recv())
            .await
            .expect("Ait event timeout")
            .unwrap()
        {
            Event::Response(id, value) => Some((id, value.unwrap())),
            Event::Disconnected(reason) => panic!("{reason}"),
            Event::Push(name, data) => {
                self.pushes.push((name, data));
                None
            }
            Event::Terminal { data, .. } => {
                self.terminal.extend(data);
                None
            }
            _ => None,
        }
    }

    async fn rpc(&mut self, method: &'static str, params: Value) -> Value {
        eprintln!("checking {method}");
        let target = self.client.request(method, params).unwrap();
        loop {
            if let Some((id, value)) = self.event().await {
                assert_eq!(id, target);
                assert!(value["error"].is_null(), "{method}: {}", value["error"]);
                return value;
            }
        }
    }
}

#[cfg(unix)]
#[tokio::test]
#[ignore = "Requires AITD_BIN and AIT_TEST_CODEX pointing to the Ait offline Codex fixture"]
async fn real_daemon() {
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    let fixture = crate::fixture::Fixture::start().await;
    let cwd = fixture.cwd.clone();
    let (client, events) = Client::start(
        &Handle::current(),
        LocalDaemon::default(),
        fixture.target.clone(),
    );
    let (features, pairing_cancels, connections) = match events.recv().await.unwrap() {
        Event::Connected(server) => {
            assert!(server.supports("agent.create"));
            assert!(preview::METHODS.iter().all(|m| server.supports(m)));
            preview::verify(fixture.target.clone(), &server.id).await;
            let supported = METHODS
                .split_whitespace()
                .filter(|m| {
                    m.starts_with("bot.channel.") && m.ends_with(".cancel") && server.supports(m)
                })
                .collect::<Vec<_>>();
            let connections = server.supports("provider.connection");
            (server.features, supported, connections)
        }
        Event::Disconnected(reason) => panic!("{reason}"),
        _ => panic!("Expected server info"),
    };
    let mut probe = Probe {
        pairing_cancels,
        features,
        client,
        events,
        pushes: vec![],
        terminal: vec![],
    };
    let Target::Direct(endpoint) = fixture.target.clone() else {
        unreachable!()
    };
    assert!(!busy(endpoint.clone()).await.unwrap());
    timeout(
        Duration::from_secs(75),
        exercise(&mut probe, &cwd, endpoint),
    )
    .await
    .expect("Protocol workflow timed out");
    timeout(Duration::from_secs(45), async {
        let wid = probe.rpc("workspace.open", json!({"cwd":cwd})).await;
        if connections {
            embedded_provider(
                &mut probe,
                &fixture,
                wid["workspace"]["id"].as_str().unwrap(),
            )
            .await;
        }
        workspace_bot(&mut probe, wid["workspace"]["id"].as_str().unwrap()).await;
        github(&mut probe, &cwd).await;
        native_session(
            &mut probe,
            &fixture,
            wid["workspace"]["id"].as_str().unwrap(),
        )
        .await;
    })
    .await
    .expect("Workspace bot and GitHub workflow timed out");
    drop(probe);
    fixture.shutdown().await;
}

#[cfg(unix)]
async fn native_session(p: &mut Probe, fixture: &crate::fixture::Fixture, workspace: &str) {
    let id = fixture.seed_session();
    let cwd = &fixture.cwd;
    let request = json!({"providers":["codex"],"cwd":cwd,"query":"onboarding","limit":80});
    let list = p
        .rpc("provider.sessions.recent.list", request.clone())
        .await;
    assert_eq!(list["entries"][0]["providerHandleId"], id, "{list}");
    let catalog = p.rpc("provider.snapshot.get", json!({"cwd":cwd})).await;
    let codex = catalog["entries"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["provider"] == "codex")
        .unwrap();
    assert_eq!(codex["supportsSessionImport"], true);
    assert_eq!(
        list["entries"][0]["firstPromptPreview"],
        "Are the steps complete?"
    );
    if codex["supportsSessionPreview"] == true {
        let preview = p
            .rpc(
                "provider.sessions.preview.get",
                json!({"providerId":"codex","providerHandleId":id,"cwd":cwd,"limit":40}),
            )
            .await;
        assert_eq!(preview["active"], false);
        assert_eq!(
            preview["entries"][1]["item"]["text"], "Add a section on verifying the installation.",
            "{preview}"
        );
    }
    let params =
        json!({"providerId":"codex","providerHandleId":id,"cwd":cwd,"workspaceId":workspace});
    let first = p.rpc("agent.import", params.clone()).await;
    assert_eq!(first["status"], "agent_resumed");
    assert_eq!(first["timelineSize"], 2);
    let agent = first["agentId"].as_str().unwrap();
    let timeline = p
        .rpc("agent.timeline.get", json!({"agentId":agent,"limit":40}))
        .await;
    assert_eq!(
        timeline["entries"][1]["item"]["text"],
        "Add a section on verifying the installation."
    );
    assert_eq!(
        p.rpc("provider.sessions.recent.list", request.clone())
            .await["entries"],
        json!([])
    );
    p.rpc("agent.archive", json!({"agentId":agent})).await;
    let archived = p.rpc("provider.sessions.recent.list", request).await;
    assert_eq!(archived["entries"][0]["providerHandleId"], id);
    let again = p.rpc("agent.import", params).await;
    assert_eq!(again["agentId"], agent);
    assert_eq!(again["agent"]["workspaceId"], workspace);
}

async fn workspace_bot(p: &mut Probe, workspace: &str) {
    assert!(p.features.contains("workspace-bots-v2"));
    let scope = json!({"workspaceId":workspace});
    assert!(p.rpc("bot.get", scope.clone()).await["bot"].is_null());
    let configuration = json!({"workspaceId": workspace, "execution": {
        "provider":"codex","modeId":null,"model":"offline-model","thinking":null
    }});
    let setup = p.rpc("bot.setup", configuration.clone()).await;
    assert_eq!(setup["created"], true);
    let bot = &setup["bot"];
    assert_eq!(bot["state"]["kind"], "active");
    assert!(bot["permissions"]["groups"].is_array());
    assert_eq!(bot["wakeScope"], "own");
    let channel = bot["builtinChannelId"].clone();
    let conv = p.rpc("bot.conversation.open", scope.clone()).await;
    assert_eq!(conv["conversation"]["channelId"], channel);
    let id = &conv["conversation"]["id"];
    let memory = p.rpc("bot.memory.get", scope.clone()).await;
    let update =
        json!({"workspaceId":workspace,"text":"Remember the tests.","expected":memory["revision"]});
    p.rpc("bot.memory.update", update.clone()).await;
    let stale = p.client.request("bot.memory.update", update).unwrap();
    loop {
        match p.events.recv().await.unwrap() {
            Event::Response(request, result) if request == stale => {
                assert!(result.unwrap_err().to_lowercase().contains("conflict"));
                break;
            }
            Event::Disconnected(e) => panic!("{e}"),
            _ => {}
        }
    }
    let send = json!({"workspaceId":workspace,"conversationId":id,"messageId":"message-1","text":"bot hello"});
    let sent = p.rpc("bot.message.send", send.clone()).await;
    assert_eq!(sent["accepted"], true);
    let duplicate = p.rpc("bot.message.send", send).await;
    assert_eq!(duplicate["duplicate"], true);
    assert_eq!(duplicate["turn"]["id"], sent["turn"]["id"]);
    let history = json!({"workspaceId":workspace,"conversationId":id,"limit":50});
    timeout(Duration::from_secs(15), async {
        loop {
            let data = p.rpc("bot.history.get", history.clone()).await;
            let turn = &data["turns"][0];
            assert_eq!(turn["sequence"], 1);
            if turn["status"] == "completed" {
                assert_eq!(turn["reply"], "Echo: bot hello");
                break;
            }
            assert!(turn["error"].is_null(), "{turn:?}");
            tokio::time::sleep(Duration::from_millis(150)).await;
        }
    })
    .await
    .unwrap();
    let channels = p.rpc("bot.channel.list", scope.clone()).await;
    assert!(channels["channels"].is_array());
    let types = p.rpc("bot.channel.types", json!({})).await;
    assert!(
        types["supported"]
            .as_array()
            .unwrap()
            .contains(&json!("telegram"))
    );
    // Cancellation of a random nonexistent code is inert on the host.
    // This exercises the real API without a provider credential or login.
    assert!(!p.pairing_cancels.is_empty());
    for method in p.pairing_cancels.clone() {
        let key = if method.contains(".scan.") {
            "scanId"
        } else {
            "pairingId"
        };
        let args = json!({"workspaceId":workspace,(key):uuid::Uuid::new_v4()});
        assert_eq!(p.rpc(method, args).await["cancelled"], false);
    }
    // The test daemon has a fresh home and no connection to the Online service.
    // The reference flow reaches the host's provisioning check without sending
    // a GitHub request or supplying a real credential.
    let webhook = p.rpc("bot.channel.webhook.create", scope.clone()).await;
    assert_eq!(webhook["state"], "failed");
    assert_eq!(webhook["reason"], "centerOffline");
    let github_id = uuid::Uuid::new_v4();
    let github_args = json!({"workspaceId":workspace,"channelId":github_id,"enabled":true,"config":{
        "kind":"github","appId":"100","installationId":"200","mention":"offline-test",
        "privateKeyRef":"env:AIT_SERVER_CREDENTIAL_OFFLINE_APP",
        "webhookSecretRef":format!("env:AIT_SERVER_CREDENTIAL_STORED_{}",github_id.simple().to_string().to_ascii_uppercase()),
        "repositories":[{"fullName":"example/fixture","projectId":"project","allowedSenders":["test-user"]}]
    }});
    let github = p.rpc("bot.channel.github.create", github_args).await;
    assert_eq!(github["state"], "failed");
    assert_eq!(github["reason"], "centerOffline");
    assert_eq!(
        p.rpc("bot.channel.list", scope.clone()).await["channels"],
        channels["channels"]
    );
    let channel = uuid::Uuid::new_v4().to_string();
    let key = json!({"workspaceId":workspace,"channelId":channel});
    let mut args = key.clone();
    args["enabled"] = json!(false);
    args["config"] = json!({"kind":"telegram","tokenRef":"env:AIT_SERVER_CREDENTIAL_OFFLINE_TEST"});
    let created = p.rpc("bot.channel.create", args).await;
    assert_eq!(created["channel"]["enabled"], false);
    assert_eq!(
        p.rpc("bot.channel.status", key.clone()).await["enabled"],
        false
    );
    assert_eq!(p.rpc("bot.channel.delete", key).await["deleted"], true);
    let permissions = json!({"groups":["observe"],"modes":{}});
    p.rpc(
        "bot.permissions.update",
        json!({"workspaceId":workspace,"permissions":permissions}),
    )
    .await;
    assert_eq!(
        p.rpc("bot.get", scope.clone()).await["bot"]["permissions"],
        permissions
    );
    for (name, key) in [
        ("bot.ticket.list", "tickets"),
        ("bot.notifications.list", "notifications"),
        ("bot.chat.list", "chats"),
    ] {
        assert!(p.rpc(name, scope.clone()).await[key].is_array());
    }
    assert_eq!(
        p.rpc("bot.pause", scope.clone()).await["bot"]["state"]["kind"],
        "paused"
    );
    assert!(
        p.rpc("bot.conversation.list", scope.clone()).await["conversations"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v["id"] == *id)
    );
    assert_eq!(
        p.rpc("bot.history.get", history).await["turns"][0]["text"],
        "bot hello"
    );
    p.rpc("bot.resume", scope.clone()).await;
    p.rpc("bot.update", configuration).await;
    let reset = p.rpc("bot.context.reset", scope.clone()).await;
    assert_eq!(reset["conversation"]["generation"], 1);
    p.rpc("bot.remove", scope.clone()).await;
    assert!(p.rpc("bot.get", scope).await["bot"].is_null());
}

async fn github(p: &mut Probe, cwd: &std::path::Path) {
    for query in ["", "offline"] {
        let reply = p
            .rpc(
                "workspace.github.search_repositories",
                json!({"query":query, "limit":30}),
            )
            .await;
        assert_eq!(reply["status"], "success");
        assert_eq!(reply["repositories"][0]["nameWithOwner"], "offline/sample");
    }
    let target = cwd.parent().unwrap().join("clone location");
    let start = p.pushes.len();
    let reply = p
        .rpc(
            "project.github.clone",
            json!({
                "repo":"offline/sample","targetDirectory":target,"cloneProtocol":"https","progress":true
            }),
        )
        .await;
    assert!(reply["project"]["projectId"].as_str().is_some());
    assert_eq!(reply["checkoutPath"], json!(target.join("sample")));
    let events: Vec<_> = p.pushes[start..]
        .iter()
        .filter_map(|(method, params)| {
            (method == "project.github.clone.progress").then_some(params)
        })
        .collect();
    assert_eq!(
        events.first().expect("starting progress")["phase"],
        "starting"
    );
    assert_eq!(events.last().unwrap()["phase"], "registering");
    let request_id = p.client.serial.to_string();
    assert!(events.iter().all(
        |v| v["requestId"] == request_id && v["percent"].as_u64().is_some_and(|pct| pct <= 100)
    ));
    let repo = target.join("sample");
    let found = p
        .rpc(
            "forge.search",
            json!({"cwd":repo,"query":"guide","state":"all","limit":40}),
        )
        .await;
    assert_eq!(found["items"].as_array().unwrap().len(), 2, "{found}");
    let pull = p.rpc("checkout.pr.status", json!({"cwd":repo})).await;
    let pr = &pull["status"];
    assert_eq!(pr["number"], 12, "{pull}");
    let mut target = crate::model::forge::timeline_target(pr).unwrap();
    target["cwd"] = json!(repo);
    let activity = p.rpc("checkout.pr.timeline", target).await;
    let summary = crate::model::forge::review_summary(&activity);
    assert!(
        summary.contains("Consider a heading") && summary.contains("Ready for release"),
        "{activity}"
    );
    let mut check = crate::model::forge::check_target(pr, &pr["checks"][0]).expect("check id");
    check["cwd"] = json!(repo);
    let data = p.rpc("checkout.forge.get_check_details", check).await;
    let summary = crate::model::forge::check_summary(&data["details"]);
    assert!(
        summary.contains("Missing introduction") && summary.contains("Broken documentation link"),
        "{data}"
    );
}

async fn exported_transcript(p: &mut Probe, endpoint: &Endpoint, id: &str) {
    let downloads = tempfile::tempdir().unwrap();
    for (format, scope, filename) in [
        ("markdown", "conversation", "chat.md"),
        ("html", "timeline", "full.html"),
    ] {
        let params = json!({"agentId":id,"scope":scope,"format":format});
        let grant = p.rpc("agent.timeline.export", params.clone()).await;
        assert_eq!(grant["source"], "persisted_timeline");
        assert_eq!(grant["agentId"], id);
        assert_eq!(grant["scope"], scope);
        assert_eq!(grant["format"], format);
        let transfer = Download::grant(&grant).unwrap();
        let path = downloads.path().join(filename);
        transfer
            .save(
                LocalDaemon::default(),
                Target::Direct(endpoint.clone()),
                &path,
            )
            .await
            .unwrap();
        let bytes = std::fs::read_to_string(&path).unwrap();
        assert!(bytes.contains("approved"));
        if format == "html" {
            assert!(bytes.contains("</html>"));
        }
        let cancel = p.rpc("agent.timeline.export", params).await;
        let result = p
            .rpc(
                "agent.timeline.export.cancel",
                json!({"agentId":id,"token":cancel["token"]}),
            )
            .await;
        assert_eq!(result["released"], true);
        let path = downloads.path().join(format!("canceled-{filename}"));
        assert!(
            Download::grant(&cancel)
                .unwrap()
                .save(
                    LocalDaemon::default(),
                    Target::Direct(endpoint.clone()),
                    &path
                )
                .await
                .is_err()
        );
        assert!(!path.exists());
    }
}

// Never logged in or connected to a Hub. Each setting stays local and pending.
async fn local_shares(p: &mut Probe, wid: &str) {
    for (kind, key) in [("workspace", wid), ("node", "")] {
        let params = json!({"resourceKind":kind,"resourceKey":key,
            "permission":"operate","audience":"people","displayName":"Test"});
        let result = p.rpc("share.set", params).await;
        assert_eq!(result["share"]["state"], "pending");
        assert!(result["share"]["shareId"].is_null());
        let list = p.rpc("share.list", json!({})).await;
        assert_eq!(list["shares"][0], result["share"]);
        assert!(list["groups"].is_array());
        let removed = p
            .rpc(
                "share.remove",
                json!({"resourceKind":kind,"resourceKey":key}),
            )
            .await;
        assert_eq!(removed["removed"], true);
        assert_eq!(p.rpc("share.list", json!({})).await["shares"], json!([]));
    }
}

async fn exercise(p: &mut Probe, cwd: &std::path::Path, endpoint: Endpoint) {
    let events = p
        .rpc(
            "session.events.set_subscription",
            json!({"events":["project.update","script_status_update","workspace_setup_status","providers_snapshot_update","agent_permission_request","agent_permission_resolved","agent_attention_required","terminal_attention_required","checkout_status_update","status.daemon_config_changed"],"notifications":true}),
        )
        .await;
    p.rpc("workspace.list", json!({"subscribe":{},"sync":{}}))
        .await;
    p.rpc(
        "agent.list",
        json!({"subscribe":{},"scope":"active","sync":{},"includeObserved":true}),
    )
    .await;
    p.rpc("project.add", json!({"cwd":cwd})).await;
    let workspace = p.rpc("workspace.open", json!({"cwd":cwd})).await;
    let wid = workspace["workspace"]["id"].as_str().unwrap();
    assert!(p.pushes.iter().any(|(kind, _)| kind == "project.update"));
    local_shares(p, wid).await;
    labels(p, wid).await;
    checkout_and_scripts(p, cwd, wid).await;
    project_config(p, cwd).await;
    let note = p
        .rpc("workspace.notepad.get", json!({"workspaceId":wid}))
        .await;
    let write = p
        .rpc(
            "workspace.notepad.write",
            json!({"workspaceId":wid,"text":"shared","expected":note["revision"]}),
        )
        .await;
    assert_eq!(write["accepted"], true);

    // Stays below the 1 MiB edit limit, exceeds the frame limit after JSON escaping.
    let large = "rust\n".repeat(185_000);
    std::fs::write(cwd.join("example.txt"), &large).unwrap();
    let read = p.rpc("fs.explorer", json!({"cwd":cwd,"path":"example.txt","acceptBinary":true,"mode":"file","maxBytes":2_000_000})).await;
    assert_eq!(read["file"]["content"].as_str().unwrap().len(), large.len());
    let write = json!({"cwd":cwd,"path":"example.txt","expectedModifiedAt":read["file"]["modifiedAt"],
        "expectedRevision":read["file"]["revision"],"content":format!("{large}edited")});
    assert_eq!(
        p.rpc("fs.file.write", write.clone()).await["result"]["status"],
        "written"
    );
    assert_eq!(
        p.rpc("fs.file.write", write).await["result"]["status"],
        "conflict"
    );
    assert!(
        std::fs::read_to_string(cwd.join("example.txt"))
            .unwrap()
            .ends_with("edited")
    );

    let payload: Vec<u8> = (0..3 * 1024 * 1024 + 77).map(|i| (i % 251) as u8).collect();
    let source = "binary.bin";
    std::fs::write(cwd.join(source), &payload).unwrap();
    let grant = p
        .rpc("fs.file.download_token", json!({"cwd":cwd,"path":source}))
        .await;
    let transfer = Download::grant(&grant).unwrap();
    assert_eq!(transfer.size, payload.len() as u64);
    let progress = transfer.received.clone();
    let downloads = tempfile::tempdir().unwrap();
    let file = downloads.path().join("binary.bin");
    transfer
        .save(
            LocalDaemon::default(),
            Target::Direct(endpoint.clone()),
            &file,
        )
        .await
        .unwrap();
    assert_eq!(
        progress.load(std::sync::atomic::Ordering::Relaxed),
        payload.len() as u64
    );
    assert!(std::fs::read(file).unwrap() == payload);
    // A used grant must not create an empty or partial file.
    let retry = downloads.path().join("second.bin");
    assert!(
        Download::grant(&grant)
            .unwrap()
            .save(
                LocalDaemon::default(),
                Target::Direct(endpoint.clone()),
                &retry
            )
            .await
            .is_err()
    );
    assert!(!retry.exists());

    let binary =
        crate::model::LocalFile::new("sample Ω.bin".into(), "application/octet-stream", payload)
            .unwrap();
    let request = p.client.upload(binary.clone()).unwrap();
    let upload = loop {
        if let Some((id, response)) = p.event().await {
            assert_eq!(id, request);
            assert_eq!(response["error"], Value::Null);
            break binary.completed(&response).unwrap();
        }
    };
    let stored = std::path::Path::new(upload["path"].as_str().unwrap())
        .canonicalize()
        .unwrap();
    assert!(stored.starts_with(cwd.parent().unwrap()));
    assert_eq!(upload["fileName"], "sample Ω.bin");
    assert!(std::fs::read(stored).unwrap() == *binary.bytes);
    assert_eq!(
        binary
            .acknowledged
            .load(std::sync::atomic::Ordering::Relaxed),
        binary.bytes.len()
    );
    let t = p
        .rpc(
            "terminal.create",
            json!({"cwd":cwd,"workspaceId":wid,"command":"/bin/sh"}),
        )
        .await;
    let tid = t["terminal"]["id"].as_str().unwrap();
    let sub = p
        .rpc(
            "terminal.subscribe",
            json!({"terminalId":tid,"restore":{"mode":"full-snapshot","scrollbackLines":200}}),
        )
        .await;
    let slot = sub["slot"].as_u64().unwrap() as u8;
    p.client
        .terminal(slot, true, br#"{"rows":30,"cols":100,"intent":"claim"}"#)
        .unwrap();
    p.client
        .terminal(slot, false, b"printf 'ait-%s\\n' test-ok\r")
        .unwrap();
    while !String::from_utf8_lossy(&p.terminal).contains("ait-test-ok") {
        p.event().await;
    }
    // Inspect a resize snapshot directly, without relying on GPUI layout or
    // the local parser's resize behavior. Keep the live prompt near the bottom.
    p.client
        .terminal(
            slot,
            false,
            b"printf '\\033[2J\\033[1;1HOLD-HEADER\\033[29;1HLIVE-%s\\n' BOTTOM\r",
        )
        .unwrap();
    while !String::from_utf8_lossy(&p.terminal).contains("LIVE-BOTTOM") {
        p.event().await;
    }
    p.client
        .terminal(slot, true, br#"{"rows":8,"cols":100,"intent":"update"}"#)
        .unwrap();
    let mut resized = false;
    let mut snapshot = vt100::Parser::new(8, 100, 0);
    loop {
        match timeout(Duration::from_secs(5), p.events.recv())
            .await
            .unwrap()
            .unwrap()
        {
            Event::Resize {
                slot: n,
                rows: 8,
                cols: 100,
            } if n == slot => resized = true,
            Event::Terminal {
                slot: n,
                restore: true,
                data,
            } if n == slot && resized => {
                snapshot.process(&data);
                break;
            }
            Event::Disconnected(error) => panic!("{error}"),
            _ => {}
        }
    }
    let visible = snapshot.screen().contents();
    let kept = visible.contains("LIVE-BOTTOM");
    eprintln!(
        "daemon resize 30→8 retained top header={}, retained bottom marker={kept}",
        visible.contains("OLD-HEADER")
    );
    if std::env::var_os("AIT_TEST_RESIZE_TAIL").is_some() {
        assert!(kept, "The resized daemon snapshot lost the current output.");
    }
    p.rpc("terminal.kill", json!({"terminalId":tid})).await;

    let host_prompt = "offline-host-prompt-427";
    let agent_prompt = "offline-agent-prompt-193";
    p.rpc(
        "daemon.config.set",
        json!({"config":{"appendSystemPrompt":host_prompt}}),
    )
    .await;
    assert_eq!(
        p.rpc("daemon.config.get", json!({})).await["config"]["appendSystemPrompt"],
        host_prompt
    );
    let create = json!({"workspaceId":wid,"env":{"AIT_TEST_USAGE_ACCOUNT":"session@example.test","AIT_TEST_USAGE_PERCENT":"17"},"config":{"provider":"codex","cwd":cwd,"title":"Integration","systemPrompt":agent_prompt},
        "idempotencyKey":"test-creation","clientMessageId":"test-input","initialPrompt":"first"});
    let created = p.rpc("agent.create", create.clone()).await;
    let id = created["agent"]["id"].as_str().unwrap();
    let agent: crate::model::Agent = serde_json::from_value(created["agent"].clone()).unwrap();
    assert_eq!(agent.workspace_id.as_deref(), Some(wid));
    assert_eq!(p.rpc("agent.create", create).await["agent"]["id"], id);
    let wait = json!({"agentId":id,"timeoutMs":10000});
    assert_eq!(
        p.rpc("agent.finish.wait", wait.clone()).await["lastMessage"],
        "Echo: first"
    );
    let account = p
        .rpc(
            "provider.usage.list",
            json!({"agentId":id,"forceRefresh":true}),
        )
        .await;
    assert_eq!(
        account["providers"][0]["accountLabel"],
        "session@example.test"
    );
    assert_eq!(account["providers"][0]["windows"][0]["usedPct"], 17);
    let limits = p
        .rpc(
            "provider.usage.list",
            json!({"providerId":"codex","forceRefresh":true}),
        )
        .await;
    assert_eq!(
        limits["providers"][0]["accountLabel"],
        "private@example.test"
    );
    let mut ledger = crate::model::Ledger::default();
    for group in [
        crate::model::UsageGroup::Provider,
        crate::model::UsageGroup::Model,
        crate::model::UsageGroup::Day,
        crate::model::UsageGroup::Source,
        crate::model::UsageGroup::Outcome,
    ] {
        ledger.group = group;
        let (revision, params) = ledger.begin(chrono::Utc::now().timestamp_millis());
        let data = p.rpc("provider.usage.ledger", params).await;
        ledger.finish(revision, Ok(data));
        assert!(
            ledger.rows().iter().any(|e| e.calls > 0),
            "{:?}",
            ledger.error
        );
    }
    let requests = std::fs::read_to_string(cwd.join("native-requests.jsonl")).unwrap();
    let start = requests
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .find(|r| r["method"] == "thread/start" && r["params"]["ephemeral"] != true)
        .unwrap();
    let instructions = start["params"]["developerInstructions"].as_str().unwrap();
    assert_eq!(instructions.matches(agent_prompt).count(), 1);
    if std::env::var_os("AIT_TEST_HOST_PROMPT").is_some() {
        assert_eq!(instructions.matches(host_prompt).count(), 1);
        assert!(!created.to_string().contains(host_prompt));
    } else if !instructions.contains(host_prompt) {
        eprintln!("The tested host stores appendSystemPrompt without injecting it into Codex.");
    }
    let agent = p.rpc("agent.config.apply", json!({"agentId":id,"config":{"modeId":"auto","modelId":"offline-model","thinkingOptionId":"high"}})).await;
    assert_eq!(agent["accepted"], true);
    let catalog = p.rpc("provider.snapshot.get", json!({"cwd":cwd})).await;
    assert!(
        catalog["entries"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["provider"] == "codex")
    );
    p.rpc("agent.timeline.set_subscription", json!({"agentIds":[id]}))
        .await;
    let prompt = json!({"agentId":id,"text":"permit-command","messageId":"permission-input"});
    assert_eq!(p.rpc("agent.message.send", prompt).await["accepted"], true);
    assert_eq!(
        p.rpc("agent.finish.wait", wait.clone()).await["status"],
        "permission"
    );
    assert!(
        busy(endpoint.clone()).await.unwrap(),
        "Approval should prevent an unattended exit"
    );
    let request = loop {
        if let Some((_, v)) = p
            .pushes
            .iter()
            .find(|(kind, _)| kind == "agent_permission_request")
        {
            break v["request"]["id"].clone();
        }
        p.event().await;
    };
    p.rpc(
        "agent.permission.resolve",
        json!({"agentId":id,"requestId":request,"response":{"behavior":"allow"}}),
    )
    .await;
    assert_eq!(
        p.rpc("agent.finish.wait", wait).await["lastMessage"],
        "Echo: approved"
    );
    assert!(
        !busy(endpoint.clone()).await.unwrap(),
        "A finished agent should not block exit"
    );
    let timeline = p
        .rpc("agent.timeline.get", json!({"agentId":id,"limit":60}))
        .await;
    assert!(
        timeline["entries"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["item"]["text"] == "Echo: approved")
    );
    assert!(p.pushes.iter().any(|(kind, _)| kind == "agent_stream"));
    let first = timeline["entries"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["item"]["type"] == "user_message")
        .unwrap();
    let boundary = json!({"epoch":timeline["epoch"],"seq":first["seqEnd"]});
    let fork = p
        .rpc(
            "agent.fork_context",
            json!({"agentId":id,"boundaryCursor":boundary}),
        )
        .await;
    assert_eq!(fork["boundaryCursor"], boundary);
    let context = crate::model::Fork::from_payload(fork["attachment"].clone()).unwrap();
    let full = context.full().unwrap();
    let body = full.payload["text"].as_str().unwrap();
    assert!(
        body.contains("first") && !body.contains("Echo: first") && !body.contains("permit-command")
    );
    exported_transcript(p, &endpoint, id).await;
    review_prompt(p, cwd, id).await;
    let history = p.rpc("agent.history.get", json!({"includeObserved":true,"page":{"limit":40},"search":"Integration","sort":[{"key":"updated_at","direction":"desc"}]})).await;
    assert!(
        history["entries"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["agent"]["id"] == id)
    );
    p.rpc("schedule.list", json!({})).await;
    settings(p, cwd, id).await;
    let children = p
        .rpc("agent.subagents.list", json!({"parentAgentId":id}))
        .await;
    assert!(children["agents"].is_array());
    let children = p
        .rpc("agent.provider_subagents.list", json!({"parentAgentId":id}))
        .await;
    assert!(children["subagents"].is_array());
    let turn = timeline["entries"]
        .as_array()
        .unwrap()
        .iter()
        .rfind(|e| e["item"]["type"] == "user_message")
        .unwrap();
    let rewind = p
        .rpc(
            "agent.rewind",
            json!({"agentId":id,"mode":"conversation","messageId":turn["item"]["messageId"]}),
        )
        .await;
    assert_eq!(rewind["ok"], true);
    let reduced = p
        .rpc("agent.timeline.get", json!({"agentId":id,"limit":60}))
        .await;
    assert_ne!(timeline["epoch"], reduced["epoch"]);
    assert!(
        p.pushes.iter().any(|(kind, data)| {
            kind == "agent.timeline.replacement"
                && data["agentId"] == id
                && data["epoch"] == reduced["epoch"]
        }),
        "Subscribed clients must learn about the new epoch"
    );
    assert_eq!(
        p.rpc(
            "agent.message.send",
            json!({"agentId":id,"text":"after rewind","messageId":"post-rewind"})
        )
        .await["accepted"],
        true
    );
    assert_eq!(
        p.rpc("agent.finish.wait", json!({"agentId":id,"timeoutMs":10000}))
            .await["lastMessage"],
        "Echo: after rewind"
    );
    let info = p.rpc("agent.get", json!({"agentId":id})).await;
    assert_eq!(
        info["agent"]["capabilities"]["supportsSessionPersistence"],
        true
    );
    let refreshed = p.rpc("agent.refresh", json!({"agentId":id})).await;
    assert_eq!(refreshed["status"], "agent_refreshed");
    assert_eq!(refreshed["agentId"], id);
    let reread = p
        .rpc(
            "agent.timeline.get",
            json!({"agentId":id,"projection":"projected","direction":"tail","limit":60}),
        )
        .await;
    assert!(
        reread["entries"]
            .as_array()
            .is_some_and(|rows| !rows.is_empty())
    );
    let profile = json!({"id":"term","name":"Shell","command":"/bin/sh","args":["-l"]});
    p.rpc(
        "daemon.config.set",
        json!({"config":{"terminalProfiles":[profile]}}),
    )
    .await;
    let updated = p.rpc("daemon.config.get", json!({})).await;
    assert_eq!(updated["config"]["terminalProfiles"][0], profile);
    let project_id = workspace["workspace"]["projectId"]
        .as_str()
        .unwrap()
        .to_owned();
    let workspace = json!({"workspaceId":wid});
    p.rpc("workspace.archive", workspace.clone()).await;
    let recovery = p.rpc("workspace.recovery.inspect", workspace.clone()).await;
    assert_eq!(recovery["state"]["kind"], "recoverable");
    let restored = p.rpc("workspace.recovery.restore", workspace).await;
    assert_eq!(restored["accepted"], true);
    assert!(cwd.join("README.md").exists());
    workspace_launch(p, cwd, &project_id, wid).await;
    p.rpc(
        "subscription.release",
        json!({"subscriptionId":events["subscriptionId"]}),
    )
    .await;
}
async fn workspace_launch(p: &mut Probe, cwd: &std::path::Path, pid: &str, original: &str) {
    use crate::model::{Selection, WorkspacePlan};
    let selection = Selection {
        provider: "codex".into(),
        ..Default::default()
    };
    let plan = WorkspacePlan::new(
        json!({"kind":"directory","projectId":pid,"path":cwd}),
        "With an agent",
        cwd.to_str().unwrap(),
        "Demo",
    )
    .with_prompt(&selection, "workspace first prompt")
    .unwrap();
    assert!(p.rpc("creation.subscribe", plan.lookup()).await["snapshot"].is_null());
    let created = p.rpc("workspace.create", plan.params.clone()).await;
    let workspace = created["workspace"]["id"].as_str().unwrap();
    let agent = created["agent"]["id"].as_str().unwrap();
    assert_ne!(workspace, original);
    assert_eq!(created["agent"]["workspaceId"], workspace);
    assert_eq!(
        p.rpc(
            "agent.finish.wait",
            json!({"agentId":agent,"timeoutMs":10000})
        )
        .await["lastMessage"],
        "Echo: workspace first prompt"
    );
    let result = p.rpc("creation.subscribe", plan.lookup()).await;
    assert_eq!(result["snapshot"]["phase"], "completed");
    assert_eq!(result["snapshot"]["workspaceId"], workspace);
    assert_eq!(result["snapshot"]["agentId"], agent);
    let replay = p.rpc("workspace.create", plan.params).await;
    assert_eq!(replay["workspace"]["id"], workspace);
    assert_eq!(replay["agent"]["id"], agent);
}

async fn review_prompt(p: &mut Probe, cwd: &std::path::Path, id: &str) {
    use crate::model::{Change, Comparison, DiffOptions, Draft, Edit, ReviewComment, reviews};
    std::fs::write(cwd.join("example.txt"), "Review target\nTwo\n").unwrap();
    let mut options = DiffOptions::default();
    if p.features.contains("checkout-diff-all-v1") {
        options.mode = Comparison::All;
        options.base_ref = Some("main".into());
    }
    let diff = p
        .rpc(
            "checkout.diff.get",
            json!({"cwd":cwd,"compare":options.comparison()}),
        )
        .await;
    let file = diff["files"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["path"] == "example.txt")
        .unwrap();
    let change = Change::from_wire(file);
    let index = change
        .lines
        .iter()
        .position(|r| r.kind == Edit::Add)
        .unwrap();
    let mut comment = ReviewComment::capture(&change, index, &options).unwrap();
    comment.body = "Offline review note".into();
    let mut draft = Draft {
        text: "Inspect this change".into(),
        attachments: reviews(cwd.to_str().unwrap(), &[comment]),
        ..Default::default()
    };
    draft
        .attachments
        .push(crate::model::Attachment::workspace("example.txt", Some((1, 2))).unwrap());
    let (method, params) = draft.message(&Default::default(), &Default::default(), Some(id), None);
    assert_eq!(p.rpc(method, params).await["accepted"], true);
    let outcome = p
        .rpc("agent.finish.wait", json!({"agentId":id,"timeoutMs":10000}))
        .await;
    assert!(outcome["lastMessage"].as_str().is_some());
    let requests = std::fs::read_to_string(cwd.join("native-requests.jsonl")).unwrap();
    assert!(
        requests
            .lines()
            .any(|line| line.contains("Offline review note")
                && line.contains("example.txt:new:1")
                && line.contains("Review attachment")
                && line.contains("Workspace file: example.txt")
                && line.contains("Lines: 1-2"))
    );
}

async fn project_config(p: &mut Probe, cwd: &std::path::Path) {
    let path = cwd.join("ait.json");
    let initial = std::fs::read(&path).unwrap();
    let record = p.rpc("project.config.read", json!({"repoRoot":cwd})).await;
    let mut config = record["config"].clone();
    assert!(config["scripts"]["probe"]["command"].is_string());
    config["scripts"]["offline-test"] = json!({"command":"printf offline","type":"task"});
    config["metadataGeneration"]["branchName"]["instructions"] = json!("Use short names");
    let params = json!({"repoRoot":cwd,"config":config,"expectedRevision":record["revision"]});
    let write = p.rpc("project.config.write", params.clone()).await;
    assert_eq!(write["ok"], true);
    assert_eq!(write["config"], config);
    let request = p.client.request("project.config.write", params).unwrap();
    let (id, result) = loop {
        if let Some(reply) = p.event().await {
            break reply;
        }
    };
    assert_eq!(id, request);
    assert_eq!(result["ok"], false);
    assert_eq!(result["error"]["code"], "stale_project_config");
    let read = p.rpc("project.config.read", json!({"repoRoot":cwd})).await;
    assert_eq!(read["config"], config);
    std::fs::write(path, initial).unwrap();
}

async fn checkout_and_scripts(p: &mut Probe, cwd: &std::path::Path, wid: &str) {
    let branches = p
        .rpc("checkout.branch.suggestions", json!({"cwd":cwd,"limit":40}))
        .await;
    assert!(
        branches["branches"]
            .as_array()
            .unwrap()
            .iter()
            .any(|b| b == "trial")
    );
    let filtered = p
        .rpc(
            "checkout.branch.suggestions",
            json!({"cwd":cwd,"query":"riAL","limit":1}),
        )
        .await;
    assert_eq!(filtered["branches"], json!(["trial"]));
    assert_eq!(filtered["branchDetails"][0]["hasLocal"], true);
    for (name, known) in [("trial", true), ("missing", false)] {
        let result = p
            .rpc(
                "checkout.branch.validate",
                json!({"cwd":cwd,"branchName":name}),
            )
            .await;
        assert_eq!(result["exists"], known);
        if known {
            assert_eq!(result["resolvedRef"], name);
        }
    }
    let switched = p
        .rpc(
            "checkout.branch.switch",
            json!({"cwd":cwd,"branch":"trial"}),
        )
        .await;
    assert_eq!(switched["success"], true);
    let readme = cwd.join("README.md");
    std::fs::write(&readme, "Hello\nWorld\n").unwrap();
    let params = json!({"cwd":cwd,"compare":{"mode":"uncommitted","ignoreWhitespace":false}});
    let diff = p.rpc("checkout.diff.subscribe", params).await;
    let file = &diff["files"][0];
    assert_eq!(file["path"], "README.md");
    assert!(
        crate::model::Change::from_wire(file)
            .patch()
            .contains("+World")
    );
    p.rpc(
        "subscription.release",
        json!({"subscriptionId":diff["subscriptionId"]}),
    )
    .await;
    p.rpc("checkout.stash.save", json!({"cwd":cwd})).await;
    assert_eq!(std::fs::read_to_string(&readme).unwrap(), "Hello\n");
    let entries = p
        .rpc("checkout.stash.list", json!({"cwd":cwd,"paseoOnly":false}))
        .await;
    assert_eq!(entries["entries"][0]["index"], 0);
    p.rpc("checkout.stash.pop", json!({"cwd":cwd,"stashIndex":0}))
        .await;
    assert_eq!(std::fs::read_to_string(&readme).unwrap(), "Hello\nWorld\n");
    p.rpc(
        "checkout.commit",
        json!({"cwd":cwd,"addAll":true,"message":"Change fixture"}),
    )
    .await;
    let commits = p.rpc("checkout.commits.list", json!({"cwd":cwd})).await;
    assert_eq!(commits["commits"][0]["subject"], "Change fixture");
    let status = p.rpc("checkout.status.get", json!({"cwd":cwd})).await;
    assert_eq!(status["isDirty"], false);
    assert_eq!(status["currentBranch"], "trial");

    // The base comparison omits the second (uncommitted) edit, while
    // "all" should contain both. Older hosts only support separate reads.
    std::fs::write(&readme, "Hello\nWorld\nPending\n").unwrap();
    for (mode, world, pending) in [
        ("base", true, false),
        ("uncommitted", false, true),
        ("all", true, true),
    ] {
        if mode == "all" && !p.features.contains("checkout-diff-all-v1") {
            continue;
        }
        eprintln!("checking {mode} comparison");
        let mut options = json!({"mode":mode,"ignoreWhitespace":false});
        if mode != "uncommitted" {
            options["baseRef"] = json!("main");
        }
        let diff = p
            .rpc("checkout.diff.get", json!({"cwd":cwd,"compare":options}))
            .await;
        let change = crate::model::Change::from_wire(&diff["files"][0]);
        assert_eq!(change.path, "README.md");
        let patch = change.patch();
        assert_eq!(patch.contains("+World"), world, "{mode}: {patch}");
        assert_eq!(patch.contains("+Pending"), pending, "{mode}: {patch}");
    }
    std::fs::write(&readme, "Hello\nWorld\n").unwrap();
    let scripts = p
        .rpc("workspace.script.list", json!({"workspaceId":wid}))
        .await;
    assert_eq!(scripts["scripts"][0]["scriptName"], "probe");
    let run = json!({"workspaceId":wid,"scriptName":"probe"});
    p.rpc("workspace.script.start", run.clone()).await;
    for _ in 0..60 {
        let result = p.rpc("workspace.script.run.get", run.clone()).await;
        if result["run"]["outcome"] != "running" {
            assert_eq!(result["run"]["output"], "script-ok");
            return;
        }
        tokio::time::sleep(Duration::from_millis(30)).await;
    }
    panic!("script did not finish");
}

async fn labels(p: &mut Probe, wid: &str) {
    let listed = p.rpc("workspace.label.list", json!({"subscribe":{}})).await;
    let sub = listed["subscriptionId"].as_str().unwrap();
    let assignment = p
        .rpc(
            "workspace.label.assignment.set",
            json!({
                "workspaceId":wid,"label":{"name":"Urgent","color":"orange"},"assigned":true
            }),
        )
        .await;
    assert_eq!(assignment["workspaceLabels"], json!(["Urgent"]));
    let renamed = p
        .rpc(
            "workspace.label.update",
            json!({"name":"Urgent","newName":"Review","color":"sky"}),
        )
        .await;
    assert_eq!(renamed["label"]["color"], "sky");
    let workspaces = p.rpc("workspace.list", json!({})).await;
    assert_eq!(workspaces["entries"][0]["labels"], json!(["Review"]));
    assert!(
        p.pushes
            .iter()
            .any(|(typ, msg)| typ == "workspace.label.update" && msg["subscriptionId"] == sub)
    );
    let name = json!({"name":"Review"});
    assert_eq!(
        p.rpc("workspace.label.delete.inspect", name.clone()).await["affectedWorkspaceCount"],
        1
    );
    assert_eq!(
        p.rpc("workspace.label.delete", name).await["affectedWorkspaceCount"],
        1
    );
    p.rpc("subscription.release", json!({"subscriptionId":sub}))
        .await;
}

async fn settings(p: &mut Probe, cwd: &std::path::Path, id: &str) {
    let config = p.rpc("daemon.config.get", json!({})).await;
    let profile = json!({"id":"fixture","name":"Example profile","provider":"codex","model":"offline-model","thinkingOptionId":"high"});
    p.rpc(
        "daemon.config.set",
        json!({"config":{"agentProfiles":[profile]}}),
    )
    .await;
    let updated = p.rpc("daemon.config.get", json!({})).await;
    assert_eq!(updated["config"]["agentProfiles"][0], profile);
    assert_eq!(
        config["config"]["promptSuggestions"],
        updated["config"]["promptSuggestions"]
    );
    let status = p.rpc("agent.skills.get_status", json!({})).await;
    assert!(status["available"].is_array());
    let all = p
        .rpc(
            "agent.skills.save_selection",
            json!({"selection":{"mode":"all"}}),
        )
        .await;
    assert_eq!(all["selection"]["mode"], "all");
    let provider = json!({"provider":"codex","cwd":cwd});
    let descriptor = p.rpc("provider.presets.describe", provider.clone()).await;
    assert_eq!(descriptor["descriptor"]["canCreate"], true);
    let preset = json!({"name":"Offline","model":"offline-model","thinkingOptionId":"high"});
    let mut data = provider.clone();
    data["preset"] = preset.clone();
    assert_eq!(
        p.rpc("provider.presets.save", data).await["saved"],
        "Offline"
    );
    let list = p.rpc("provider.presets.list", provider.clone()).await;
    assert_eq!(list["presets"][0]["name"], preset["name"]);
    assert_eq!(list["presets"][0]["editable"], true);
    let source = &list["presets"][0]["source"];
    p.rpc(
        "agent.model_preset.select",
        json!({"agentId":id,"name":"Offline","source":source}),
    )
    .await;
    let context = p
        .rpc("agent.model_preset.context", json!({"agentId":id}))
        .await;
    assert_eq!(context["selectedModelPreset"]["name"], "Offline");
    let mut data = provider;
    data["name"] = "Offline".into();
    assert_eq!(
        p.rpc("provider.presets.delete", data).await["deleted"],
        "Offline"
    );
    // A deleted preset is not silently replaced. Explicitly selecting
    // even the same plain model must detach the persistent selection.
    let context = p
        .rpc("agent.model_preset.context", json!({"agentId":id}))
        .await;
    assert_eq!(context["selectedAvailable"], false);
    assert_eq!(context["selectedModelPreset"]["name"], "Offline");
    assert_eq!(
        p.rpc(
            "agent.config.apply",
            json!({"agentId":id,"config":{"modelId":"offline-model","thinkingOptionId":"high"}})
        )
        .await["accepted"],
        true
    );
    let context = p
        .rpc("agent.model_preset.context", json!({"agentId":id}))
        .await;
    assert!(context["selectedModelPreset"].is_null());
    let status = p.rpc("publication.status", json!({})).await;
    assert_eq!(status["hub"]["status"]["online"], false);
}

#[tokio::test]
async fn pipe_handshake_validates_bearer_and_uses_remote_loopback() {
    use tokio_tungstenite::tungstenite::handshake::server::{Request, Response};
    let endpoint = Endpoint::direct("ssh://user@work?daemonPort=7000", &"a".repeat(32)).unwrap();
    assert_eq!(endpoint.address(), "SSH · user@work");
    let (client, server) = tokio::io::duplex(64 * 1024);
    let receive = tokio::spawn(async move {
        let mut ws = tokio_tungstenite::accept_hdr_async(server, |req: &Request, res: Response| {
            assert_eq!(req.headers()["host"], "127.0.0.1:7000");
            assert_eq!(
                req.headers()["authorization"],
                format!("Bearer {}", "a".repeat(32))
            );
            assert_eq!(req.uri().path(), "/v1/ws");
            Ok(res)
        })
        .await
        .unwrap();
        let message = ws.next().await.unwrap().unwrap();
        let greeting: Value = serde_json::from_str(message.to_text().unwrap()).unwrap();
        assert_eq!(greeting["type"], "hello");
        assert!(strings(&greeting["capabilities"]).contains("project.list.request"));
        let response = json!({"type":"server_info","info":{"server_id":"remote","protocol":{"major":1,"minor":0}},
            "negotiated_capabilities":[SINGLE,"project.list.request"]});
        ws.send(Message::text(response.to_string())).await.unwrap();
    });
    let (read, write) = tokio::io::split(client);
    let pipe = tokio::io::join(read, write);
    let request = bearer_request(&endpoint).unwrap();
    let (socket, _) = client_async_with_config(request, pipe, None).await.unwrap();
    let (_, server) = greet(
        Peer {
            socket: Box::new(socket),
            _tunnel: None,
        },
        endpoint.address(),
    )
    .await
    .unwrap();
    assert_eq!(server.id, "remote");
    assert!(server.supports("project.list"));
    receive.await.unwrap();
}

#[cfg(unix)]
async fn embedded_provider(p: &mut Probe, fixture: &crate::fixture::Fixture, workspace: &str) {
    const METHOD: &str = "provider.connection";
    let params = |action: Value| json!({"provider":"ait-agent","action":action});
    let list = params(json!({"type":"list"}));
    assert_eq!(p.rpc(METHOD, list.clone()).await["connections"], json!([]));
    let mut connection = json!({"api":"openai-completions","name":"Local","baseUrl":fixture.model_url,"apiKey":"offline-model-secret"});
    let test = params(json!({"type":"test","connection":connection}));
    assert_eq!(p.rpc(METHOD, test).await["connections"], json!([]));
    assert_eq!(p.rpc(METHOD, list.clone()).await["connections"], json!([]));
    let save = params(json!({"type":"save","connection":connection}));
    let data = p.rpc(METHOD, save).await;
    assert!(!data.to_string().contains("offline-model-secret"));
    let binding = &data["connections"][0]["id"];
    assert!(binding.is_string());
    assert_eq!(
        data["connections"][0]["models"],
        json!(["model-alpha", "model-beta"])
    );
    assert_eq!(data["connections"][0]["manual"], false);
    let refreshed = p
        .rpc(METHOD, params(json!({"type":"refresh","id":binding})))
        .await;
    assert_eq!(refreshed["connections"][0]["id"], *binding);
    connection["apiKey"] = json!("rotated-model-secret");
    connection["model"] = json!("model-alpha");
    connection["additionalModels"] = json!(["model-beta"]);
    assert_eq!(
        p.rpc(
            METHOD,
            params(json!({"type":"test","connection":connection}))
        )
        .await["connections"],
        json!([])
    );
    let edit = params(json!({"type":"save","connection":connection,"replaceId":binding}));
    let updated = p.rpc(METHOD, edit).await;
    assert!(!updated.to_string().contains("rotated-model-secret"));
    let entry = &updated["connections"][0];
    assert_ne!(entry["id"], *binding);
    assert_eq!(entry["manual"], true);
    assert!(entry["id"].is_string());
    let cwd = fixture.cwd.to_string_lossy();
    let models = p
        .rpc(
            "provider.models.list",
            json!({"provider":"ait-agent","cwd":cwd}),
        )
        .await;
    let model = &models["models"][0];
    assert_eq!(model["metadata"]["connectionId"], entry["id"], "{models}");
    assert_eq!(model["metadata"]["remoteModelId"], "model-alpha");
    let create = json!({"workspaceId":workspace,"config":{"provider":"ait-agent","cwd":cwd,"model":model["id"],"modeId":"read-only"},"idempotencyKey":"test-embedded-create","clientMessageId":"test-embedded-input","initialPrompt":"Reply OK."});
    let agent = p.rpc("agent.create", create).await;
    let id = agent["agent"]["id"].as_str().unwrap();
    let turn = p
        .rpc("agent.finish.wait", json!({"agentId":id,"timeoutMs":10000}))
        .await;
    assert_eq!(turn["lastMessage"], "Offline response", "{turn}");
    p.rpc("agent.archive", json!({"agentId":id})).await;
    p.rpc(METHOD, params(json!({"type":"delete","id":entry["id"]})))
        .await;
    assert_eq!(p.rpc(METHOD, list).await["connections"], json!([]));
}
