//! Private, network-independent Ait data for opt-in end-to-end tests.
//! No credentials, workspace paths or provider state are inherited.
use crate::host::{Endpoint, Target};
use std::{path::PathBuf, process::Stdio, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, BufReader},
    time::timeout,
};

pub struct Fixture {
    pub cwd: PathBuf,
    pub target: Target,
    pub model_url: String,
    child: tokio::process::Child,
    speech: tokio::task::JoinHandle<()>,
    _root: tempfile::TempDir,
}
impl Fixture {
    pub async fn start() -> Self {
        let temp = tempfile::Builder::new()
            .prefix("ait-test-")
            .tempdir_in("/tmp")
            .unwrap();
        let dir = temp.path().canonicalize().unwrap();
        let cwd = dir.join("workspace");
        std::fs::create_dir(&cwd).unwrap();
        let git = |args: &[&str]| {
            assert!(
                std::process::Command::new("git")
                    .current_dir(&cwd)
                    .env("HOME", &dir)
                    .env("GIT_CONFIG_NOSYSTEM", "1")
                    .args(args)
                    .status()
                    .unwrap()
                    .success(),
                "git {args:?}"
            );
        };
        git(&["init", "--quiet", "-b", "main"]);
        std::fs::create_dir_all(cwd.join(".git/info")).unwrap();
        std::fs::write(
            cwd.join(".git/info/exclude"),
            "/native-*\n/behavior\n/claude-*\n",
        )
        .unwrap();
        git(&["config", "user.email", "offline@example.test"]);
        git(&["config", "user.name", "Offline fixture"]);
        std::fs::write(cwd.join("README.md"), "Hello\n").unwrap();
        std::fs::write(
            cwd.join("ait.json"),
            r#"{"scripts":{"probe":{"command":"printf 'script-ok'"}}}"#,
        )
        .unwrap();
        git(&["add", "README.md", "ait.json"]);
        git(&["commit", "--quiet", "-m", "Initial"]);
        git(&["branch", "trial"]);
        let fixture =
            PathBuf::from(std::env::var_os("AIT_TEST_CODEX").expect("Set AIT_TEST_CODEX"))
                .canonicalize()
                .unwrap();
        assert_eq!(
            fixture.file_name().unwrap(),
            "codex_app_server.py",
            "Use Ait's offline fixture only"
        );
        std::os::unix::fs::symlink(fixture, dir.join("codex")).unwrap();
        if let Some(path) = std::env::var_os("AIT_TEST_CLAUDE") {
            let cli = PathBuf::from(path).canonicalize().unwrap();
            assert_eq!(
                cli.file_name().unwrap(),
                "claude_code.py",
                "Use Ait's offline fixture only"
            );
            std::os::unix::fs::symlink(cli, dir.join("claude")).unwrap();
        }
        let path = offline_github(&dir, &cwd);
        let (model_url, speech) = offline_api().await;
        let token = uuid::Uuid::new_v4().to_string();
        let mut child =
            tokio::process::Command::new(std::env::var_os("AITD_BIN").expect("Set AITD_BIN"))
                .args(["--listen", "127.0.0.1:0", "--data-dir"])
                .arg(dir.join("state"))
                .current_dir(&dir)
                .env_clear()
                .env("HOME", &dir)
                .env("PATH", path)
                .env("SHELL", "/bin/sh")
                .env("AIT_SERVER_TOKEN", &token)
                .env("AIT_SERVER_CODEX_BIN", dir.join("codex"))
                .env("AIT_SERVER_CLAUDE_BIN", dir.join("claude"))
                .env("CLAUDE_CONFIG_DIR", dir.join("claude-config"))
                .env("AIT_SERVER_SKILLS_HOME", dir.join("skills"))
                .env("AIT_SERVER_SKILLS_BUNDLE", dir.join("bundle"))
                .env("AIT_SPEECH_PROVIDER", "openai")
                .env("AIT_SPEECH_BASE_URL", &model_url)
                .env("AIT_SPEECH_API_KEY", "offline-only")
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::piped())
                .kill_on_drop(true)
                .spawn()
                .unwrap();
        let mut log = BufReader::new(child.stderr.take().unwrap()).lines();
        let address = timeout(Duration::from_secs(20), async {
            loop {
                let line = log.next_line().await.unwrap().expect("daemon exited");
                if let Some((_, address)) = line.split_once("daemon ready listen=") {
                    break address.trim().to_owned();
                }
            }
        })
        .await
        .unwrap();
        tokio::spawn(async move { while let Ok(Some(_)) = log.next_line().await {} });
        Self {
            cwd,
            target: Target::Direct(Endpoint::direct(&address, &token).unwrap()),
            child,
            model_url,
            speech,
            _root: temp,
        }
    }
    /// A pre-existing session. The Codex listing client runs in the host home.
    /// Session reads use the project directory.
    pub fn seed_session(&self) -> String {
        use serde_json::json;
        let key = uuid::Uuid::new_v4().to_string();
        let metadata = json!({
            "id":key, "cwd":self.cwd, "name":"Review the onboarding guide",
            "preview":"Are the steps complete?",
            "createdAt":1_700_000_000, "updatedAt":1_700_000_120,
            "model":"offline-model","reasoningEffort":"high","status":{"type":"idle"}
        });
        let history = json!([{
            "id":"guide", "status":"completed", "startedAt":1_700_000_000,
            "items":[
                {"type":"userMessage","id":"question","content":[{"type":"text","text":"Are the steps complete?"}]},
                {"type":"agentMessage","id":"response","text":"Add a section on verifying the installation."}
            ]
        }]);
        for root in [&*self.cwd, self.cwd.parent().unwrap()] {
            std::fs::write(
                root.join(format!("native-session-{key}.json")),
                metadata.to_string(),
            )
            .unwrap();
            std::fs::write(
                root.join(format!("native-history-{key}.json")),
                history.to_string(),
            )
            .unwrap();
        }
        key
    }

    pub async fn shutdown(mut self) {
        self.speech.abort();
        let child = &mut self.child;
        nix::sys::signal::kill(
            nix::unistd::Pid::from_raw(child.id().unwrap() as i32),
            nix::sys::signal::Signal::SIGTERM,
        )
        .unwrap();
        timeout(Duration::from_secs(10), child.wait())
            .await
            .unwrap()
            .unwrap();
    }
}

/// Exercise the host's gh adapter and real Git clone without credentials or
/// network access. The test HOME maps a single GitHub URL to the scratch repo.
fn offline_github(home: &std::path::Path, repo: &std::path::Path) -> std::ffi::OsString {
    use std::os::unix::fs::PermissionsExt;
    let bin = home.join(".test-bin");
    std::fs::create_dir(&bin).unwrap();
    let gh = bin.join("gh");
    std::fs::write(&gh, r#"#!/bin/sh
case "$1 $2" in
    'config get') echo https ;;
    'issue list') echo '[{"number":7,"title":"Getting started guide","body":"Show installation steps","url":"https://github.com/offline/sample/issues/7","state":"OPEN","labels":[{"name":"docs"}],"updatedAt":"2026-02-01T00:00:00Z"}]' ;;
    'pr list') echo '[{"number":12,"title":"Improve the documentation","body":"Show installation steps","url":"https://github.com/offline/sample/pull/12","state":"OPEN","labels":[{"name":"docs"}],"updatedAt":"2026-02-01T00:00:00Z","baseRefName":"base","headRefName":"main"}]' ;;
    'pr view')
        value='{"number":12,"url":"https://github.com/offline/sample/pull/12","title":"Improve the documentation","state":"OPEN","isDraft":false,"baseRefName":"base","headRefName":"main","headRefOid":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","createdAt":"2026-01-01T00:00:00Z","mergedAt":null,"reviewDecision":"APPROVED","mergeable":"MERGEABLE","statusCheckRollup":[{"__typename":"CheckRun","name":"Documentation build","status":"COMPLETED","conclusion":"FAILURE","detailsUrl":"https://example.invalid/checks/76","databaseId":76}]}'
        if [ -f "$HOME/new-head" ]; then
            echo "$value" | sed 's/aaaaaaaa/bbbbbbbb/g'
        else
            echo "$value"
        fi ;;
    'api graphql') echo '{"data":{"repository":{"pullRequest":{"number":12,"reviews":{"nodes":[{"id":"review","state":"APPROVED","body":"Ready for release","url":"https://example.invalid/review","submittedAt":"2026-02-02T01:00:00Z","author":{"login":"Alex"}}],"pageInfo":{"hasNextPage":false}},"comments":{"nodes":[],"pageInfo":{"hasNextPage":false}},"reviewThreads":{"nodes":[{"id":"thread","path":"README.md","line":1,"startLine":1,"isResolved":true,"isOutdated":false,"comments":{"nodes":[{"id":"comment","body":"Consider a heading","url":"https://example.invalid/thread","createdAt":"2026-01-02T00:00:00Z","author":{"login":"Robin"},"pullRequestReview":{"id":"review"}}],"pageInfo":{"hasNextPage":false}}}],"pageInfo":{"hasNextPage":false}}}}}}' ;;
    'api repos/offline/sample/check-runs/76')
        echo '{"id":76,"name":"Documentation build","status":"completed","conclusion":"failure","html_url":"https://example.invalid/checks/76","output":{"title":"Link check","summary":"Broken documentation link"}}' ;;
    'api repos/offline/sample/check-runs/76/annotations?per_page=20')
        echo '[{"path":"README.md","start_line":1,"end_line":1,"annotation_level":"failure","message":"Missing introduction","title":"Links"}]' ;;
    'pr merge') printf '%s\n' "$*" >> "$HOME/offline-merges" ;;
    'repo list'|'search repos')
        echo '[{"id":"123","name":"sample","nameWithOwner":"offline/sample","fullName":"offline/sample","description":"An offline repository","isPrivate":true,"updatedAt":"2026-01-01T00:00:00Z","url":"https://github.com/offline/sample"}]' ;;
    *) exit 2 ;;
esac
"#).unwrap();
    std::fs::set_permissions(&gh, std::fs::Permissions::from_mode(0o700)).unwrap();
    let ignore = home.join(".config/git");
    std::fs::create_dir_all(&ignore).unwrap();
    std::fs::write(ignore.join("ignore"), "/native-*\n/behavior\n/claude-*\n").unwrap();
    std::fs::write(home.join(".gitconfig"),format!(
        "[protocol]\n\tallow = never\n[protocol \"file\"]\n\tallow = always\n[url \"{}\"]\n\tinsteadOf = https://github.com/offline/sample.git\n",
        url::Url::from_file_path(repo).unwrap()
    )).unwrap();
    std::env::join_paths(
        std::iter::once(bin).chain(std::env::split_paths(&std::env::var_os("PATH").unwrap())),
    )
    .unwrap()
}

/// Loopback speech service for the opt-in daemon tests. Accept only a WAV body
/// from the isolated host and synthesize silence for the offline agent's reply.
async fn offline_api() -> (String, tokio::task::JoinHandle<()>) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}/v1", listener.local_addr().unwrap());
    let task = tokio::spawn(async move {
        while let Ok((socket, _)) = listener.accept().await {
            let mut reader = BufReader::new(socket);
            let mut line = String::new();
            reader.read_line(&mut line).await.unwrap();
            let post = line.trim() == "POST /v1/audio/transcriptions HTTP/1.1";
            let synthesize = line.trim() == "POST /v1/audio/speech HTTP/1.1";
            let models = line.trim() == "GET /v1/models HTTP/1.1";
            let chat = line.trim() == "POST /v1/chat/completions HTTP/1.1";
            let mut model_key = false;
            let mut authorized = false;
            let mut size = 0;
            loop {
                line.clear();
                if reader.read_line(&mut line).await.unwrap() == 0 || line == "\r\n" {
                    break;
                }
                let Some((name, value)) = line.trim().split_once(": ") else {
                    continue;
                };
                if name.eq_ignore_ascii_case("content-length") {
                    size = value.parse::<usize>().unwrap();
                }
                if name.eq_ignore_ascii_case("authorization") {
                    authorized = value == "Bearer offline-only";
                    model_key = matches!(
                        value,
                        "Bearer offline-model-secret" | "Bearer rotated-model-secret"
                    );
                }
            }
            if (models || chat) && model_key && size < 1024 * 1024 {
                let mut request = vec![0; size];
                reader.read_exact(&mut request).await.unwrap();
                let (mime, data) = if models {
                    (
                        "application/json",
                        r#"{"data":[{"id":"model-alpha"},{"id":"model-beta"}]}"#.to_owned(),
                    )
                } else {
                    let body: serde_json::Value = serde_json::from_slice(&request).unwrap();
                    assert_eq!(body["stream"], true);
                    assert_eq!(body["model"], "model-alpha");
                    let chunk = |delta: serde_json::Value, finish: serde_json::Value| {
                        let item = serde_json::json!({"id":"chat-local","model":"model-alpha","created":1234567890,"object":"chat.completion.chunk","choices":[{"index":0,"delta":delta,"finish_reason":finish}]});
                        format!("data: {item}\n\n")
                    };
                    let first = chunk(
                        serde_json::json!({"role":"assistant","content":"Offline "}),
                        serde_json::Value::Null,
                    );
                    let second = chunk(
                        serde_json::json!({"content":"response"}),
                        serde_json::json!("stop"),
                    );
                    (
                        "text/event-stream",
                        format!("{first}{second}data: [DONE]\n\n"),
                    )
                };
                let reply = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: {mime}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{data}",
                    data.len()
                );
                let _ = reader.get_mut().write_all(reply.as_bytes()).await;
                continue;
            }
            if !(post || synthesize) || !authorized || !(44..65536).contains(&size) {
                continue;
            }
            let mut body = vec![0u8; size];
            reader.read_exact(&mut body).await.unwrap();
            if synthesize {
                let input: serde_json::Value = serde_json::from_slice(&body).unwrap();
                assert_eq!(input["input"], "Claude: dictated text");
                assert_eq!(input["response_format"], "pcm");
                let stream = reader.get_mut();
                stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nContent-Length: 24004\r\nConnection: close\r\n\r\n").await.unwrap();
                stream.write_all(&[0; 24004]).await.unwrap();
                continue;
            }
            if !body
                .windows(12)
                .any(|b| &b[..4] == b"RIFF" && &b[8..] == b"WAVE")
            {
                continue;
            }
            let json = r#"{"text":"dictated text"}"#;
            let reply = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{json}",
                json.len()
            );
            let _ = reader.get_mut().write_all(reply.as_bytes()).await;
        }
    });
    (endpoint, task)
}
