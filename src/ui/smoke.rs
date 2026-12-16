//! Run with the opt-in ui-smoke feature on the main thread. Native GPU
//! resources and platform text shaping run against a disposable Ait host.
use super::*;
#[path = "smoke/bot.rs"]
mod bot_test;
#[path = "smoke/drafts.rs"]
mod draft_test;
#[path = "smoke/forge.rs"]
mod forge_test;
#[path = "smoke/launch.rs"]
mod launch_test;
mod preview;
mod sessions;
#[path = "smoke/split.rs"]
mod split_test;
#[path = "smoke/timeline.rs"]
mod timeline_test;
#[cfg(target_os = "macos")]
#[path = "smoke/browser.rs"]
mod web_test;
use crate::fixture::Fixture;
use anyhow::{Context as _, Result, ensure};
use gpui::{AnyWindowHandle, HeadlessAppContext, test::TestWindowExt};
use std::{path::PathBuf, sync::Arc};

struct Harness {
    app: HeadlessAppContext,
    window: AnyWindowHandle,
    view: Entity<Desktop>,
    screenshots: Option<PathBuf>,
}

impl Harness {
    fn open(runtime: &tokio::runtime::Runtime, fixture: &Fixture) -> Result<Self> {
        let screens = std::env::var_os("AIT_SCREENSHOTS_DIR").map(PathBuf::from);
        if let Some(path) = &screens {
            std::fs::create_dir_all(path)?;
        }
        let platform = gpui::platform::current_platform(true);
        let mut app = HeadlessAppContext::with_platform(
            platform.text_system(),
            Arc::new(gpui::assets::AllAssets),
            gpui::platform::current_headless_renderer,
        );
        app.update(|cx| {
            gpui::init(cx);
            language::apply(Language::English, cx);
            commands::install(cx, &Preferences::default());
            apply_theme(Appearance::Light, None, cx);
        });
        let services = Services {
            runtime: runtime.handle().clone(),
            daemon: LocalDaemon::default(),
            #[cfg(target_os = "macos")]
            tray: Default::default(),
            quit_choice: Default::default(),
            delivered: Default::default(),
            credentials: Rc::new(saved_hosts::CredentialStore::memory()),
            prefs: Default::default(),
            windows: Default::default(),
            account: Default::default(),
            ephemeral: true,
        };
        let mut view = None;
        let window = app.open_window(size(px(1340.), px(846.)), |w, cx| {
            w.activate_window();
            let desktop = cx.new(|cx| Desktop::new(services, fixture.target.clone(), None, w, cx));
            view = Some(desktop.clone());
            cx.new(|cx| gpui::base::Root::new(desktop, w, cx))
        })?;
        let mut harness = Self {
            app,
            window: window.into(),
            view: view.unwrap(),
            screenshots: screens,
        };
        harness.frame()?;
        Ok(harness)
    }
    fn verify_history_tools(&mut self, fixture: &Fixture) -> Result<()> {
        self.click("agent-menu")?;
        self.choose("Agent account usage")?;
        self.until(
            "read session limits without changing the host report",
            |s| {
                s.overview.usage.is_empty()
                    && s.modal.as_ref().is_some_and(|m| {
                        m.reader_has("private@example.test") && m.reader_has("25% used")
                    })
            },
        )?;
        self.snapshot("agent-usage")?;
        self.press("escape")?;
        self.click("agent-menu")?;
        self.choose("Export conversation")?;
        self.snapshot("export")?;
        self.press("escape")?;
        let export = fixture.cwd.parent().unwrap().join("thread.md");
        self.update(|s, _, _| {
            s.download_to(
                DownloadSource::Export {
                    agent: s.agent_id().unwrap().to_owned(),
                    format: "markdown",
                    scope: "conversation",
                },
                export.clone(),
            )
        })?;
        self.until("saved conversation", |s| {
            s.transfer.is_none() && export.exists()
        })?;
        let exported = std::fs::read_to_string(&export)?;
        ensure!(
            exported.contains("Describe this branch")
                && exported.contains("approved")
                && !exported.contains("Manual draft"),
            "Export must contain only persisted history"
        );
        self.click("agent-menu")?;
        self.choose("Jump to prompt")?;
        self.until("prompt index", |s| s.modal.is_some())?;
        self.snapshot("prompts")?;
        self.choose("Describe this branch")?;
        self.until("prompt selected in timeline", |s| {
            s.timeline.highlighted.is_some() && s.modal.is_none()
        })?;
        self.snapshot("highlighted")?;
        let (original, first) = self.update(|s, _, _| {
            let index = s
                .timeline
                .entries
                .iter()
                .position(|e| e.body() == "Describe this branch")
                .unwrap();
            (s.tab().clone(), index)
        })?;
        self.click(("fork", first))?;
        self.until("fork from a user prompt stops before the reply", |s| {
            s.tab() == &Tab::New
                && s.drafts[&s.draft_key].attachments.first().is_some_and(|a| {
                    let body = text(&a.payload, "text");
                    body.contains("Describe this branch")
                        && !body.contains("Echo:")
                        && !body.contains("approved")
                })
        })?;
        self.click(("detach", 0usize))?;
        self.update(|s, w, cx| {
            let context = format!(
                "<chat-history-summary>\n\n{}\nMost recent question\n</chat-history-summary>",
                "old line\n".repeat(21_000)
            );
            let fork = Fork::from_payload(json!({
                "type":"text", "contextKind":"chat_history", "mimeType":"text/plain", "text":context
            }))
            .unwrap();
            s.choose_context(Rc::new(fork), None, w, cx);
        })?;
        self.snapshot("fork-options")?;
        self.choose("Keep only recent messages")?;
        self.until("kept recent messages without sending", |s| {
            s.drafts[&s.draft_key].attachments.first().is_some_and(|a| {
                let body = text(&a.payload, "text");
                body.contains("omitted")
                    && body.contains("Most recent question")
                    && body.len() < 34 * 1024
            })
        })?;
        self.click(("detach", 0usize))?;
        self.update(|s, w, cx| s.open_tab(original, w, cx))?;
        self.until("restored draft after forking", |s| {
            !s.timeline.loading
                && !s.timeline.entries.is_empty()
                && s.drafts[&s.draft_key].text == "Manual draft"
        })?;

        // Model a short loaded tail with the first prompt on an earlier page.
        self.update(|s, _, cx| {
            let seq = s
                .timeline
                .entries
                .iter()
                .find(|e| e.body() == "Describe this branch")
                .unwrap()
                .end;
            s.timeline.entries.retain(|entry| entry.start > seq);
            s.timeline.older = true;
            cx.notify();
        })?;
        self.click("agent-menu")?;
        self.choose("Jump to prompt")?;
        self.choose("Describe this branch")?;
        self.until("opened prompt outside loaded history", |s| {
            s.modal
                .as_ref()
                .is_some_and(|m| m.reader_has("Describe this branch"))
                && !s
                    .timeline
                    .entries
                    .iter()
                    .any(|e| e.body() == "Describe this branch")
        })?;
        self.press("escape")?;
        self.update(|s, _, _| s.load_timeline(false))?;
        self.until("restored contiguous history", |s| {
            !s.timeline.loading
                && s.timeline
                    .entries
                    .iter()
                    .any(|e| e.body() == "Describe this branch")
        })?;
        self.press(if cfg!(target_os = "macos") {
            "cmd-f"
        } else {
            "ctrl-f"
        })?;
        self.until("find in conversation shortcut", |s| s.modal.is_some())?;
        self.input("approved")?;
        self.click("submit-dialog")?;
        self.choose("Assistant")?;
        self.until("search located the assistant response", |s| {
            s.timeline.highlighted.is_some_and(|(seq, _)| {
                s.timeline
                    .entries
                    .iter()
                    .any(|entry| entry.contains(seq) && entry.body().contains("approved"))
            })
        })?;
        ensure!(
            self.update(|s, _, _| s.drafts[&s.draft_key].text == "Manual draft")?,
            "Navigating history changed the draft"
        );
        self.verify_long_history()
    }

    fn verify_speech(&mut self) -> Result<()> {
        self.click("microphone")?;
        self.choose("Dictate into draft")?;
        self.click("submit-dialog")?;
        self.until("host acknowledged synthetic dictation", |s| {
            s.recorded(false)
        })?;
        self.snapshot("dictating")?;
        self.click("speech-stop")?;
        self.until("cancelled dictation preserved text", |s| {
            s.speech.is_none() && s.drafts[&s.draft_key].text == "Manual draft"
        })?;
        self.click("microphone")?;
        self.choose("Dictate into draft")?;
        self.click("submit-dialog")?;
        self.until("second microphone session", |s| s.recorded(false))?;
        self.click("speech-finish")?;
        self.until("dictation appended without sending", |s| {
            s.speech.is_none()
                && s.drafts[&s.draft_key].text == "Manual draft dictated text"
                && !s.drafts[&s.draft_key].sending
        })?;
        self.click("microphone")?;
        self.choose("Voice conversation")?;
        self.click("submit-dialog")?;
        // The Codex stub deliberately supplies an invalid WebRTC SDP.
        self.until(
            "rejected native voice session released the microphone",
            |s| {
                s.speech.is_none()
                    && s.notice
                        .as_ref()
                        .is_some_and(|(message, error, _)| *error && message.contains("realtime"))
                    && s.drafts[&s.draft_key].text == "Manual draft dictated text"
            },
        )?;
        self.update(|s, w, cx| s.focus_composer(w, cx))?;
        self.press(if cfg!(target_os = "macos") {
            "cmd-a"
        } else {
            "ctrl-a"
        })?;
        self.input("Manual draft")?;
        Ok(())
    }

    fn verify_voice_call(&mut self) -> Result<()> {
        if std::env::var_os("AIT_TEST_CLAUDE").is_none() {
            eprintln!(
                "Skipping full voice call. Set AIT_TEST_CLAUDE to the offline Claude fixture."
            );
            return Ok(());
        }
        self.update(|s, _, _| {
            let params = json!({
                "workspaceId":s.workspace,"config":{"provider":"claude","cwd":s.cwd(),"title":"Offline voice"},
                "idempotencyKey":uuid::Uuid::new_v4().to_string()
            });
            s.rpc("agent.create", params, |s, value, w, cx| {
                let id = s.dir.agents.put(&value["agent"]).unwrap();
                s.open_tab(Tab::Agent(id), w, cx);
            });
        })?;
        self.until("offline voice agent", |s| {
            s.agent()
                .is_some_and(|a| a.provider == "claude" && !a.running())
        })?;
        self.input("Unsent")?;
        self.click("microphone")?;
        self.choose("Voice conversation")?;
        self.click("submit-dialog")?;
        self.until(
            "synthetic speech round trip and two playback acknowledgments",
            |s| s.recorded(true),
        )?;
        self.click("speech-mute")?;
        self.snapshot("voice-call")?;
        self.click("speech-mute")?;
        self.click("speech-stop")?;
        self.until("call ended without changing the draft", |s| {
            s.speech.is_none() && s.drafts[&s.draft_key].text == "Unsent"
        })?;
        self.click("microphone")?;
        self.choose("Dictate into draft")?;
        self.click("submit-dialog")?;
        self.until("dictating before changing tabs", |s| s.recorded(false))?;
        self.press("ctrl-tab")?;
        self.until("switching tabs released the microphone", |s| {
            s.speech.is_none()
        })?;
        Ok(())
    }

    fn verify_terminal_search(&mut self) -> Result<()> {
        self.click("pty")?;
        self.input("printf 'test-%s\\n' needle; seq 1 120; printf 'test-%s\\n' needle")?;
        self.press("enter")?;
        self.until("terminal history for find", |s| {
            s.terminal.contents().contains("120") && s.terminal.contents().contains("test-needle")
        })?;
        self.press(if cfg!(target_os = "macos") {
            "cmd-f"
        } else {
            "ctrl-f"
        })?;
        self.input("TEST-NEEDLE")?;
        self.until("terminal search found two matches", |s| {
            s.terminal
                .find_status()
                .is_some_and(|(msg, offset)| msg == "2 / 2" && offset == 0)
        })?;
        self.press("enter")?;
        self.until("search wraps to the first matching terminal row", |s| {
            s.terminal
                .find_status()
                .is_some_and(|(msg, offset)| msg == "1 / 2" && offset > 0)
                && s.terminal.contents().contains("test-needle")
        })?;
        self.snapshot("terminal-find")?;
        self.click("previous-match")?;
        self.until("previous match wrapped back to the bottom", |s| {
            s.terminal
                .find_status()
                .is_some_and(|(msg, offset)| msg == "2 / 2" && offset == 0)
        })?;
        self.press("escape")?;
        self.input("printf 'shell-%s\\n' restored")?;
        self.press("enter")?;
        self.until("closing find returned input to PTY", |s| {
            s.terminal.find_status().is_none()
                && s.terminal.contents().contains("shell-restored")
                && !s.terminal.contents().contains("TEST-NEEDLE")
        })?;
        Ok(())
    }

    fn verify_terminal_mouse(&mut self, fixture: &Fixture) -> Result<()> {
        let reply = fixture.cwd.join("native-pointer.dat");
        std::fs::write(
            fixture.cwd.join("native-pointer.sh"),
            r#"settings=$(stty -g)
trap 'stty "$settings"; printf "\033[?1006l\033[?1000l"' EXIT
stty -echo -icanon min 0 time 35
printf '\033[?1000h\033[?1006h'
dd bs=128 count=2 of=native-pointer.dat 2>/dev/null
"#,
        )?;
        self.input("/bin/sh native-pointer.sh")?;
        self.press("enter")?;
        self.until("program enabled SGR mouse", |s| {
            s.terminal.mouse_reporting()
        })?;
        self.click("pty")?;
        self.until("program left mouse mode", |s| {
            !s.terminal.mouse_reporting() && reply.is_file()
        })?;
        let bytes = std::fs::read_to_string(&reply)?;
        let cells = bytes
            .strip_prefix("\x1b[<0;")
            .and_then(|v| v.split_once('M'))
            .context("Missing mouse press")?;
        let (x, y) = cells
            .0
            .split_once(';')
            .context("Missing cell coordinates")?;
        ensure!(
            x.parse::<u16>()? > 0
                && y.parse::<u16>()? > 0
                && cells.1 == format!("\x1b[<0;{x};{y}m"),
            "Mouse release did not match its press"
        );
        eprintln!("✓ PTY received press and release on cell {x}, {y}");
        Ok(())
    }

    fn verify_keybindings(&mut self) -> Result<()> {
        self.press("cmd-/")?;
        self.snapshot("shortcuts")?;
        self.choose("Show keyboard shortcuts")?;
        self.choose("Unassign shortcut")?;
        self.press("escape")?;
        self.press("cmd-/")?;
        self.until("shortcut unassigned", |s| {
            s.modal.is_none() && s.key_hint(Binding::ShowShortcuts).is_empty()
        })?;
        self.click("sidebar-shortcuts")?;
        self.choose("Show keyboard shortcuts")?;
        self.choose("Reset to default")?;
        self.press("escape")?;
        self.press("cmd-/")?;
        self.choose("Toggle sidebar")?;
        self.choose("Rebind shortcut")?;
        self.press("cmd-k")?;
        self.press("g")?;
        self.snapshot("capture-key")?;
        self.press("cmd-alt-j")?;
        self.press("escape")?;
        self.press("cmd-b")?;
        self.until("old shortcut inactive", |s| {
            s.sidebar_open && s.modal.is_none()
        })?;
        self.press("cmd-alt-j")?;
        self.until("new shortcut active", |s| !s.sidebar_open)?;
        self.press("cmd-k")?;
        self.choose("Keyboard shortcuts")?;
        self.choose("Toggle sidebar")?;
        self.choose("Rebind shortcut")?;
        self.press("escape")?;
        self.press("cmd-alt-j")?;
        self.until("cancelled rebind", |s| s.sidebar_open)?;
        self.press("cmd-/")?;
        self.choose("Reset all shortcuts")?;
        self.press("enter")?;
        self.press("escape")?;
        self.press("cmd-b")?;
        self.until("default restored", |s| {
            !s.sidebar_open && s.services.prefs.borrow().keybindings.is_empty()
        })?;
        self.press("cmd-b")?;
        Ok(())
    }
    fn verify_saved_hosts(&mut self) -> Result<()> {
        self.click("hosts")?;
        self.choose("Save this connection")?;
        self.input("Test server")?;
        self.click("submit-dialog")?;
        self.until("saved direct connection", |s| {
            s.services.prefs.borrow().saved_hosts.len() == 1
        })?;
        ensure!(
            self.update(|s, _, _| {
                let Target::Direct(endpoint) = &s.connection.target else {
                    return false;
                };
                let text = serde_json::to_string(&*s.services.prefs.borrow()).unwrap();
                !text.contains(&endpoint.token)
            })?,
            "The preferences contain the API token"
        );
        self.click("hosts")?;
        self.choose("Test server")?;
        self.choose("Rename")?;
        self.press(if cfg!(target_os = "macos") {
            "cmd-a"
        } else {
            "ctrl-a"
        })?;
        self.input("Office desktop")?;
        self.click("submit-dialog")?;
        self.until("renamed connection", |s| {
            s.services.prefs.borrow().saved_hosts[0].name == "Office desktop"
        })?;
        self.click("hosts")?;
        self.choose("Office desktop")?;
        self.snapshot("saved-host")?;
        self.choose("Connect")?;
        self.until("reconnected with saved token and checked identity", |s| {
            s.connection.ready
                && matches!(&s.connection.target, Target::Direct(endpoint)
                if endpoint.verify_server("different host").is_err())
        })?;
        self.click("hosts")?;
        self.choose("Office desktop")?;
        self.choose("Forget connection")?;
        self.click("submit-dialog")?;
        self.until("forgot connection and removed stored token", |s| {
            s.services.prefs.borrow().saved_hosts.is_empty()
                && s.services.credentials.memory_is_empty()
                && s.connection.online()
        })?;
        Ok(())
    }

    fn verify_provider_settings(&mut self, fixture: &Fixture) -> Result<()> {
        self.app.update_window(self.window, |_, w, cx| {
            w.scroll(
                "metadata-model",
                gpui::ScrollDelta::Pixels(point(px(0.), px(-520.))),
                cx,
            );
        })?;
        self.frame()?;
        self.frame()?;
        self.until("provider status", |s| {
            array(&s.overview.status, "providers")
                .iter()
                .any(|e| e["provider"] == "codex")
                && s.catalog
                    .get("codex")
                    .is_some_and(|e| e["status"] == "ready")
        })?;
        let initial = self.update(|s, _, _| (s.selection.clone(), s.tab().clone()))?;
        self.snapshot("provider-list")?;
        self.click("provider-codex")?;
        self.snapshot("provider-settings")?;
        self.choose("Browse models")?;
        self.choose("offline-model")?;
        self.snapshot("provider-model")?;
        self.press("escape")?;
        self.click("provider-codex")?;
        self.choose("Run diagnostic")?;
        self.until("Codex diagnostic", |s| s.modal.is_some())?;
        self.snapshot("provider-diagnostic")?;
        self.press("escape")?;
        self.click("provider-codex")?;
        self.choose("Manage model presets")?;
        self.choose("New model preset")?;
        self.input("Settings preset")?;
        self.click("submit-dialog")?;
        self.until("saved a preset in settings", |s| {
            s.notice
                .as_ref()
                .is_some_and(|(msg, _, _)| msg == "Model preset saved")
        })?;
        self.click("provider-codex")?;
        self.choose("Manage model presets")?;
        self.choose("Settings preset")?;
        self.choose("View preset")?;
        self.snapshot("provider-preset")?;
        self.press("escape")?;
        self.click("provider-codex")?;
        self.choose("Prompt suggestions")?;
        self.click("submit-dialog")?;
        self.until("disabled Codex suggestions independently", |s| {
            s.overview.config["providers"]["codex"]["promptSuggestions"] == false
                && s.overview.config["promptSuggestions"] == true
        })?;
        self.click("provider-codex")?;
        self.choose("Prompt suggestions")?;
        self.click("submit-dialog")?;
        self.until("restored Codex suggestions", |s| {
            s.overview.config["providers"]["codex"]["promptSuggestions"] == true
        })?;
        if self.update(|s, _, _| s.supports("provider.connection"))? {
            self.click("provider-ait-agent")?;
            self.choose("Model providers")?;
            self.verify_model_providers(fixture)?;
        }
        ensure!(
            self.update(|s, _, _| s.selection == initial.0 && s.tab() == &initial.1)?,
            "Browsing provider settings changed the active tab or draft parameters"
        );
        Ok(())
    }
    fn verify_model_providers(&mut self, fixture: &Fixture) -> Result<()> {
        self.until("empty AIT Agent model list", |s| {
            s.modal
                .as_ref()
                .is_some_and(|m| m.picker_has("Add model provider"))
        })?;
        self.choose("Add model provider")?;
        self.snapshot("provider-types")?;
        self.choose("OpenAI · Chat Completions")?;
        self.input("Local demo")?;
        self.press("tab")?;
        self.press("cmd-a")?;
        self.input(&fixture.model_url)?;
        self.click("submit-dialog")?;
        self.until("confirm the local endpoint before key entry", |s| {
            s.modal
                .as_ref()
                .is_some_and(|m| m.form_has(&fixture.model_url))
        })?;
        self.input("offline-model-secret")?;
        self.snapshot("model-key")?;
        self.click("submit-dialog")?;
        self.until("discovery succeeded and host key storage explained", |s| {
            s.modal
                .as_ref()
                .is_some_and(|m| m.form_has("unencrypted file"))
        })?;
        self.click("submit-dialog")?;
        self.until("model provider saved", |s| {
            s.modal.as_ref().is_some_and(|m| m.picker_has("Local demo"))
        })?;
        self.choose("Local demo")?;
        self.choose("Models")?;
        self.until("both discovered models", |s| {
            s.modal
                .as_ref()
                .is_some_and(|m| m.reader_has("model-alpha") && m.reader_has("model-beta"))
        })?;
        self.press("escape")?;
        self.until("catalog adopted AIT Agent connection", |s| {
            s.catalog.get("ait-agent").is_some_and(|v| {
                array(v, "models")
                    .iter()
                    .any(|m| m["metadata"]["remoteModelId"] == "model-beta")
            })
        })?;
        // The focused run starts on an empty draft. In the full run the
        // current agent and tab must be left alone while settings is open.
        if self.update(|s, _, _| s.page == Page::Workspace && s.tab().is_draft())? {
            self.click("provider")?;
            self.choose("AIT Agent")?;
            self.choose("Local demo")?;
            self.until("model picker scoped to one AIT Agent connection", |s| {
                s.modal
                    .as_ref()
                    .is_some_and(|m| m.picker_has("model-alpha") && m.picker_has("model-beta"))
            })?;
            self.choose("model-alpha")?;
            self.click("mode")?;
            self.choose("Read only")?;
            self.until("selected AIT Agent in read-only mode", |s| {
                s.selection.provider == "ait-agent"
                    && s.selection.mode == "read-only"
                    && s.selection
                        .model_info(&s.catalog)
                        .is_some_and(|m| m["metadata"]["remoteModelId"] == "model-alpha")
            })?;
            self.input("Run the offline model check")?;
            self.press("enter")?;
            self.until("embedded agent streamed an offline reply", |s| {
                s.timeline
                    .entries
                    .iter()
                    .any(|e| e.body() == "Offline response")
            })?;
            self.snapshot("ait-agent")?;
        }
        self.update(|s, w, cx| s.model_connections(w, cx))?;
        self.until("model provider available to edit", |s| {
            s.modal.as_ref().is_some_and(|m| m.picker_has("Local demo"))
        })?;
        self.choose("Local demo")?;
        self.choose("Edit connection")?;
        self.choose("OpenAI · Chat Completions")?;
        self.press("tab")?;
        self.press("tab")?;
        self.input("model-alpha, model-beta")?;
        self.click("submit-dialog")?;
        self.until("manual test cost shown for the same destination", |s| {
            s.modal
                .as_ref()
                .is_some_and(|m| m.form_has(&fixture.model_url) && m.form_has("charge"))
        })?;
        self.input("rotated-model-secret")?;
        self.click("submit-dialog")?;
        self.until(
            "manual model replied before replacing the connection",
            |s| {
                s.modal
                    .as_ref()
                    .is_some_and(|m| m.form_has("another model"))
            },
        )?;
        self.click("submit-dialog")?;
        self.until("model key replaced", |s| {
            s.modal.as_ref().is_some_and(|m| m.picker_has("Local demo"))
        })?;
        self.choose("Local demo")?;
        self.choose("Remove connection")?;
        self.click("submit-dialog")?;
        self.until("connection removed from the test host", |s| {
            s.modal
                .as_ref()
                .is_some_and(|m| m.picker_has("Add model provider") && !m.picker_has("Local demo"))
        })?;
        self.press("escape")?;
        ensure!(self.update(|s, _, _| {
            let settings = serde_json::to_string(&*s.services.prefs.borrow()).unwrap();
            !settings.contains("offline-model-secret") && !settings.contains("rotated-model-secret")
        })?);
        Ok(())
    }

    fn verify_windows(&mut self) -> Result<()> {
        let (services, target, workspace) = self.update(|s, w, cx| {
            s.open_tab(Tab::New, w, cx);
            (
                s.services.clone(),
                s.connection.target.clone(),
                s.workspace.clone(),
            )
        })?;
        self.input("First draft")?;
        self.update(|s, _, _| s.save_preferences())?;
        let first = (self.window, self.view.clone());
        let mut second = None;
        let other = self.app.open_window(size(px(1120.), px(778.)), |w, cx| {
            w.activate_window();
            let desktop = cx.new(|cx| Desktop::new(services, target, Some(workspace), w, cx));
            second = Some(desktop.clone());
            cx.new(|cx| gpui::base::Root::new(desktop, w, cx))
        })?;
        self.view = second.unwrap();
        self.window = other.into();
        self.until("second window layout and draft", |s| {
            s.connection.ready
                && s.panel == Panel::Files
                && s.tab() == &Tab::New
                && s.drafts
                    .get(&s.draft_key)
                    .is_some_and(|d| d.text == "First draft")
                && s.view().is_some_and(|v| {
                    v.tabs.contains(&Tab::File("README.md".into())) && v.tabs.contains(&Tab::Note)
                })
        })?;
        self.press(if cfg!(target_os = "macos") {
            "cmd-a"
        } else {
            "ctrl-a"
        })?;
        self.update(|s, _, cx| s.set_language(Language::Japanese, cx))?;
        self.frame()?;
        ensure!(
            self.app.update(|cx| {
                let other = first.1.read(cx);
                let current = self.view.read(cx);
                other.composer.read(cx).value() == "First draft"
                    && current.composer.read(cx).value() == "First draft"
                    && Binding::Settings.label() == "設定"
            }),
            "Changing language changed a draft in another window"
        );
        self.update(|s, _, cx| s.set_language(Language::English, cx))?;
        self.input("Revised in the second window")?;
        self.until("independent text input", |s| {
            s.drafts[&s.draft_key].text == "Revised in the second window"
        })?;
        self.update(|s, w, cx| s.open_tab(Tab::File("README.md".into()), w, cx))?;
        self.until("second editor loaded", |s| {
            s.view()
                .is_some_and(|v| v.editors.contains_key(s.tab()) && !v.loads.contains_key(s.tab()))
        })?;
        self.input("Unsaved edit in other window")?;
        self.until("dirty editor in second window", Desktop::has_edits)?;
        self.update(|s, w, cx| {
            s.open_tab(Tab::Note, w, cx);
            s.save_preferences();
        })?;
        self.until("second notepad loaded", |s| {
            s.view().is_some_and(|v| v.editors.contains_key(&Tab::Note))
        })?;
        self.input("Second window has unsaved notes")?;
        self.until("unsaved note in second window", |s| {
            s.view()
                .is_some_and(|v| v.editors.get(&Tab::Note).is_some_and(|d| d.dirty))
        })?;
        let second = self.view.clone();
        (self.window, self.view) = first;
        self.update(|s, w, cx| {
            w.activate_window();
            s.on_active(w, cx);
        })?;
        ensure!(
            self.update(|s, _, cx| {
                cx.notify();
                !s.can_archive(&BTreeSet::from([s.workspace.clone()]), cx)
                    && s.can_archive(&BTreeSet::from(["other".to_string()]), cx)
            })?,
            "Archive must protect unsaved work in other windows for the same workspace"
        );
        eprintln!("✓ Archive guard checks affected windows");
        ensure!(
            self.update(|s, _, cx| {
                s.checkout_available(cx).is_err()
                    && s.edited_files(cx, |path| path == "README.md")
                    && !s.edited_files(cx, |path| path == "docs/shortcuts.md")
            })?,
            "An inactive editor must protect the checkout and only its own path"
        );
        eprintln!("✓ Git and file operations check inactive tabs in the other window");
        self.snapshot("archive-warning")?;
        self.click("clear-notice")?;
        self.until("shared draft on focus with independent active tab", |s| {
            s.tab() == &Tab::New && s.drafts[&s.draft_key].text == "Revised in the second window"
        })?;
        ensure!(
            self.app.update(|cx| second.read(cx).tab() == &Tab::Note),
            "Tab leaked across windows"
        );
        self.app
            .update_window(other.into(), |_, w, _| w.remove_window())?;
        drop(second);
        self.update(|s, w, cx| {
            s.show_page(Page::Board, w, cx);
            s.connect(w, cx);
        })?;
        self.until("reconnect stays on task board", |s| {
            s.page == Page::Board && s.connection.online() && s.connection.ready
        })?;
        self.click("back")?;
        self.until("workspace streams restored on return", |s| {
            s.page == Page::Workspace && s.connection.subscriptions.contains_key(&Stream::Terminals)
        })?;
        Ok(())
    }
    fn frame(&mut self) -> Result<()> {
        self.app.run_until_parked();
        self.app.update_window(self.window, |_, w, cx| {
            w.simulate_next_frame(cx);
            w.render_frame(cx)
        })?;
        self.app.advance_clock(Duration::from_millis(16));
        Ok(())
    }
    fn update<R>(&mut self, f: impl FnOnce(&mut Desktop, &mut Window, &mut Cx) -> R) -> Result<R> {
        let value = self.app.update_window(self.window, |_, w, cx| {
            self.view.update(cx, |s, cx| f(s, w, cx))
        })?;
        self.frame()?;
        Ok(value)
    }
    fn click(&mut self, id: impl Into<ElementId>) -> Result<()> {
        self.app
            .update_window(self.window, |_, w, cx| w.click(id, cx))?;
        self.frame()
    }
    fn resize(&mut self, width: f32, height: f32) -> Result<()> {
        self.app
            .update_window(self.window, |_, w, _| w.resize(size(px(width), px(height))))?;
        self.app
            .simulate_window_scale_factor_change(self.window, 2.0);
        self.frame()?;
        self.frame()
    }
    fn press(&mut self, key: &str) -> Result<()> {
        #[cfg(not(target_os = "macos"))]
        let key = &key.replacen("cmd-", "ctrl-", 1);
        self.app
            .update_window(self.window, |_, w, cx| w.press(key, cx))?;
        self.frame()
    }
    fn input(&mut self, text: &str) -> Result<()> {
        self.app
            .update_window(self.window, |_, w, cx| w.input(text, cx))?;
        self.frame()
    }
    fn choose(&mut self, query: &str) -> Result<()> {
        self.until(query, |s| s.modal.is_some())?;
        self.input(query)?;
        self.press("enter")
    }
    fn until(&mut self, label: &str, condition: impl Fn(&Desktop) -> bool) -> Result<()> {
        let start = Instant::now();
        loop {
            self.frame()?;
            if self.app.update(|cx| condition(self.view.read(cx))) {
                break;
            }
            if start.elapsed() > Duration::from_secs(18) {
                self.snapshot("failure")?;
                let info = self.app.update(|cx| {
                    let s = self.view.read(cx);
                    format!(
                        "page={:?} tab={:?} host={:?} error={:?} notice={:?}",
                        s.page,
                        s.tab(),
                        s.connection.error,
                        s.overview.error,
                        s.notice
                    )
                });
                anyhow::bail!("Timed out at {label}, {info}")
            }
            std::thread::sleep(Duration::from_millis(12));
        }
        eprintln!("✓ {label}");
        Ok(())
    }
    fn snapshot(&mut self, name: &str) -> Result<()> {
        self.frame()?;
        self.frame()?;
        if let Some(dir) = &self.screenshots {
            let image = self.app.capture_screenshot(self.window)?;
            image::DynamicImage::ImageRgba8(image)
                .thumbnail(1340, 900)
                .save(dir.join(format!("{name}.png")))?;
        }
        Ok(())
    }
}

pub fn verify(runtime: &tokio::runtime::Runtime) -> Result<()> {
    let fixture = runtime.block_on(Fixture::start());
    let exercise = run(runtime, &fixture);
    runtime.block_on(fixture.shutdown());
    exercise
}

fn run(runtime: &tokio::runtime::Runtime, fixture: &Fixture) -> Result<()> {
    let mut h = Harness::open(runtime, fixture)?;
    h.until("authenticated empty directory", |s| s.connection.ready)?;
    h.snapshot("welcome")?;
    h.verify_keybindings()?;
    h.verify_saved_hosts()?;
    // Have the offline provider include image inputs when persisting its history.
    std::fs::write(fixture.cwd.join("behavior"), "rich-user-images")?;
    std::fs::write(
        fixture.cwd.join("README.md"),
        "# Ait GPUI\n\nNative desktop\n",
    )?;
    std::fs::create_dir(fixture.cwd.join("docs"))?;
    std::fs::write(
        fixture.cwd.join("docs/shortcuts.md"),
        "# Keyboard shortcuts\n\n- Open project\n- Find file\n- New terminal\n",
    )?;
    h.press(if cfg!(target_os = "macos") {
        "cmd-o"
    } else {
        "ctrl-o"
    })?;
    h.until("browse the host home directory", Desktop::file_result_ready)?;
    h.input("worksp")?;
    h.until("search host directories", Desktop::file_result_ready)?;
    h.press("enter")?;
    h.until("browse the project folder", Desktop::file_result_ready)?;
    h.snapshot("project-folders")?;
    h.press("enter")?;
    h.until("project and workspace", |s| {
        s.workspace().is_some() && s.tab() == &Tab::New
    })?;
    ensure!(
        h.update(|s, _, _| s.cwd() == fixture.cwd.to_string_lossy())?,
        "The directory picker opened the wrong project"
    );
    h.until("model discovery", |s| {
        s.catalog
            .get("codex")
            .is_some_and(|e| e["status"] == "ready")
    })?;
    h.update(|s, w, cx| {
        s.selection = Selection::for_provider(s.catalog.get("codex").unwrap());
        s.focus_composer(w, cx);
    })?;
    if std::env::var_os("AIT_TEST_MODEL_CONNECTIONS_ONLY").is_some() {
        h.update(|s, w, cx| s.model_connections(w, cx))?;
        return h.verify_model_providers(fixture);
    }
    if std::env::var_os("AIT_TEST_BOT_ONLY").is_some() {
        return h.verify_bot();
    }
    if std::env::var_os("AIT_TEST_PTY_STARTUP_ONLY").is_some() {
        return h.verify_shell_startup(fixture);
    }
    h.snapshot("composer")?;
    h.verify_preview()?;
    let pid = h.update(|s, _, _| s.workspace().unwrap().project_id.clone())?;
    h.update(|s, _, _| {
        use base64::{Engine as _, engine::general_purpose::STANDARD};
        let icon = STANDARD.encode(include_bytes!("../../assets/icon.png"));
        s.set_project_icon(pid.clone(), json!({"type":"upload","data":icon}));
    })?;
    h.until("custom project icon", |s| {
        s.dir.projects.rows[&pid]
            .project_custom_icon_revision
            .is_some()
            && s.project_icons.get(&pid).is_some()
    })?;
    h.click(format!("add-{pid}"))?;
    h.choose("Use automatic icon")?;
    h.click("submit-dialog")?;
    h.until("automatic project icon", |s| {
        s.dir.projects.rows[&pid]
            .project_custom_icon_revision
            .is_none()
            && s.project_icons.get(&pid).is_none()
    })?;
    if h.update(|s, _, _| s.notice.is_some())? {
        h.click("clear-notice")?;
    }
    h.update(|s, w, cx| s.focus_composer(w, cx))?;
    h.input("Review @short")?;
    h.until("inline workspace file search", Desktop::has_candidates)?;
    h.snapshot("suggestions")?;
    h.press("tab")?;
    h.until("inserted quoted file path", |s| {
        s.drafts
            .get(&s.draft_key)
            .is_some_and(|d| d.text == "Review \"docs/shortcuts.md\"" && !d.sending)
    })?;
    ensure!(
        h.update(|s, _, _| s.dir.agents.rows.is_empty())?,
        "Accepting a mention started an agent"
    );
    h.verify_drafts()?;
    h.press(if cfg!(target_os = "macos") {
        "cmd-a"
    } else {
        "ctrl-a"
    })?;
    h.press("backspace")?;
    h.click("menu")?;
    h.choose("Workspace labels")?;
    h.choose("Create and assign")?;
    h.input("Review")?;
    h.click("submit-dialog")?;
    h.choose("sky")?;
    h.until("assigned a live label", |s| {
        s.workspace()
            .is_some_and(|w| w.labels.contains(&"Review".to_owned()))
            && s.dir.labels.contains_key("Review")
    })?;
    h.click("agent-config")?;
    h.choose("Agent profiles")?;
    h.choose("Save current")?;
    h.input("Offline profile")?;
    h.snapshot("profile")?;
    h.click("submit-dialog")?;
    h.until("profile round trip", |s| {
        s.overview.config["agentProfiles"][0]["name"] == "Offline profile"
    })?;
    h.click("model")?;
    h.choose("Model presets")?;
    h.choose("Save as model preset")?;
    h.input("Offline preset")?;
    h.click("submit-dialog")?;
    h.until("preset saved", |s| {
        s.notice
            .as_ref()
            .is_some_and(|(msg, _, _)| msg == "Model preset saved")
    })?;
    h.click("model")?;
    h.choose("Model presets")?;
    h.choose("Offline preset")?;
    h.choose("Use this preset")?;
    h.until("draft preset selected", |s| {
        s.selection
            .preset
            .as_ref()
            .is_some_and(|p| p.name == "Offline preset")
    })?;
    if h.update(|s, _, _| s.notice.is_some())? {
        h.click("clear-notice")?;
    }
    h.click("agent-config")?;
    h.choose("System prompt")?;
    h.input("Use the existing project style.")?;
    h.press("enter")?;
    h.input("Run relevant checks.")?;
    h.snapshot("instructions")?;
    h.click("submit-dialog")?;
    let prompt = "Use the existing project style.\nRun relevant checks.";
    ensure!(
        h.update(|s, _, _| s.drafts[&s.draft_key].system_prompt == prompt)?,
        "Multiline instructions were lost"
    );
    h.input("Describe this branch")?;
    ensure!(
        h.update(|s, _, _| s.drafts[&s.draft_key].text == "Describe this branch")?,
        "Input failed"
    );
    h.press("enter")?;
    h.until("agent creation and streamed answer", |s| {
        s.timeline
            .entries
            .iter()
            .any(|e| e.body() == "Echo: Describe this branch")
    })?;
    ensure!(
        std::fs::read_to_string(fixture.cwd.join("native-requests.jsonl"))?
            .lines()
            .filter_map(|line| serde_json::from_str::<Value>(line).ok())
            .any(|msg| msg["method"] == "thread/start"
                && msg["params"]["developerInstructions"]
                    .as_str()
                    .is_some_and(|v| v.contains(prompt))),
        "Agent instructions did not reach the offline provider"
    );
    let original = h.update(|s, _, _| s.view().unwrap().tabs.clone())?;
    ensure!(original.len() == 2 && original[0] == Tab::New);
    let active_stream =
        h.update(|s, _, _| s.connection.subscriptions.get(&Stream::Timeline).cloned())?;
    h.app.update_window(h.window, |_, w, cx| {
        w.drag_to(("tab", 1usize), ("tab", 0usize), cx)
    })?;
    h.frame()?;
    h.until("dragged agent tab and retained subscription", |s| {
        s.view().unwrap().tabs[0] == original[1]
            && s.tab() == &original[1]
            && s.connection.subscriptions.get(&Stream::Timeline) == active_stream.as_ref()
    })?;
    h.press("ctrl-shift-pagedown")?;
    h.until("keyboard restored tab position", |s| {
        s.view().is_some_and(|v| v.tabs == original)
    })?;
    h.input("command-actions")?;
    ensure!(
        h.update(|s, _, _| s.drafts[&s.draft_key].text == "command-actions")?,
        "Composer lost focus after reordering tabs"
    );
    h.press("enter")?;
    h.until("streamed shell tool and completion", |s| {
        s.timeline.entries.iter().any(|e| e.kind() == "tool_call")
            && s.timeline
                .entries
                .iter()
                .any(|e| e.body() == "Echo: command-actions")
            && s.agent().is_some_and(|a| !a.running())
    })?;
    let shell = h
        .update(|s, _, _| {
            s.timeline
                .entries
                .iter()
                .rposition(|e| e.kind() == "tool_call" && e.item["detail"]["type"] == "shell")
        })?
        .ok_or_else(|| anyhow::anyhow!("Missing shell command"))?;
    h.click(("event", shell))?;
    h.until("changes settled after the agent turn", |s| {
        s.view()
            .is_some_and(|v| !v.diff_loading && !v.diff.is_empty())
    })?;
    h.update(|s, _, _| s.notice = None)?;
    h.snapshot("conversation")?;
    h.verify_math()?;
    if std::env::var_os("AIT_TEST_MATH_ONLY").is_some() {
        return Ok(());
    }
    h.click(("event", shell))?;
    h.update(|s, w, cx| s.focus_composer(w, cx))?;
    h.input("permit-command")?;
    h.click("send")?;
    h.until("interactive approval", |s| {
        s.agent().is_some_and(|a| !a.pending_permissions.is_empty())
    })?;
    h.snapshot("permission")?;
    h.click(("nav", Page::Board as usize))?;
    let mut jobs = vec![];
    for (title, input) in [
        ("Check the build", "hang"),
        ("Review shortcuts", "List shortcuts"),
        ("Update the guide", "Update guide"),
    ] {
        h.update(|s, _, _| {
            let workspace = s.workspace().unwrap();
            s.rpc(
                "agent.create",
                json!({
                    "workspaceId":workspace.id,
                    "config":{"provider":"codex","cwd":workspace.cwd,"title":title},
                    "idempotencyKey":uuid::Uuid::new_v4().to_string(),
                    "clientMessageId":uuid::Uuid::new_v4().to_string(),
                    "initialPrompt":input
                }),
                |_, _, _, _| {},
            )
        })?;
        h.until(title, |s| {
            s.dir.agents.rows.values().any(|a| {
                a.name() == title
                    && if input == "hang" {
                        a.running()
                    } else {
                        a.bucket() == Bucket::Review
                    }
            })
        })?;
        jobs.push(h.update(|s, _, _| {
            s.dir
                .agents
                .rows
                .values()
                .find(|a| a.name() == title)
                .unwrap()
                .id
                .clone()
        })?);
    }
    h.click(format!("task-{}", jobs[2]))?;
    h.click("mark-read")?;
    h.until("acknowledged task", |s| {
        s.dir.agents.rows[&jobs[2]].bucket() == Bucket::Done
    })?;
    h.click("dismiss-details")?;
    h.snapshot("board")?;
    let agent = h.update(|s, _, _| s.agent_id().unwrap().to_owned())?;
    h.click(format!("task-{agent}"))?;
    h.snapshot("task")?;
    h.click(("permission", 0usize))?;
    h.until("approved from task details", |s| {
        s.agent()
            .is_some_and(|a| a.pending_permissions.is_empty() && !a.running())
    })?;
    h.click(format!("task-{}", jobs[0]))?;
    h.click("stop-task")?;
    h.click("submit-dialog")?;
    h.until("stopped a background task", |s| {
        !s.dir.agents.rows[&jobs[0]].running()
    })?;
    h.click("back")?;
    h.until("permission result", |s| {
        s.timeline
            .entries
            .iter()
            .any(|e| e.body() == "Echo: approved")
    })?;
    h.update(|s, w, cx| s.focus_composer(w, cx))?;
    h.until("suggestion available for an empty draft", |s| {
        s.suggestion() == Some("run the tests")
    })?;
    h.press("tab")?;
    h.until("tab accepts once without sending", |s| {
        s.suggestion().is_none()
            && s.drafts[&s.draft_key].text == "run the tests"
            && !s.drafts[&s.draft_key].sending
    })?;
    h.press(if cfg!(target_os = "macos") {
        "cmd-a"
    } else {
        "ctrl-a"
    })?;
    h.input("Manual draft")?;
    ensure!(
        h.update(|s, _, _| s.suggestion().is_none())?,
        "Suggestion obscured the draft"
    );
    h.verify_history_tools(fixture)?;
    h.verify_speech()?;
    h.until("live changes panel", |s| {
        s.view().is_some_and(|v| !v.diff.is_empty())
    })?;
    let chat = h.update(|s, _, _| s.tab().clone())?;
    for _ in 0..2 {
        h.app
            .update_window(h.window, |_, w, cx| w.right_click(("change", 0usize), cx))?;
        h.frame()?;
        h.choose("Add to chat")?;
        h.until(
            "workspace reference preserves the draft and ignores duplicates",
            |s| {
                s.tab() == &chat
                    && s.drafts.get(&s.draft_key).is_some_and(|d| {
                        d.text == "Manual draft"
                            && d.attachments.len() == 1
                            && d.attachments[0].payload["text"] == "Workspace file: README.md"
                    })
            },
        )?;
    }
    h.snapshot("file-reference")?;
    h.click(("detach", 0usize))?;
    h.click(("change", 0usize))?;
    ensure!(
        h.update(|s, _, _| s.tab() == &Tab::Changes("README.md".into()))?,
        "Diff selection failed"
    );
    h.update(|s, _, _| s.notice = None)?;
    h.snapshot("diff")?;
    h.press("cmd-f")?;
    h.input("native")?;
    h.click("submit-dialog")?;
    h.until("search in patch found a changed line", |s| {
        s.diff_hits().is_some_and(|(_, n)| n == 1)
    })?;
    h.click("next-diff")?;
    h.click("prev-diff")?;
    h.snapshot("diff-search")?;
    h.click("clear-diff")?;
    h.click("next-diff")?;
    h.until("navigate changed section", |s| {
        s.diff_hits()
            .is_some_and(|(row, hits)| row == 0 && hits == 0)
    })?;
    h.click("compare-mode")?;
    h.choose("to HEAD")?;
    h.until("committed comparison", |s| {
        s.view().is_some_and(|v| {
            v.diff_options.mode == Comparison::Base
                && !v.diff_loading
                && v.diff_error.is_none()
                && v.diff.is_empty()
        })
    })?;
    if h.update(|s, _, _| s.feature("checkout-diff-all-v1"))? {
        h.click("compare-mode")?;
        h.choose("All changes")?;
        h.until("all comparison", |s| {
            s.view()
                .is_some_and(|v| v.diff_options.mode == Comparison::All && !v.diff.is_empty())
        })?;
    }
    h.click("compare-mode")?;
    h.choose("Uncommitted")?;
    h.until("uncommitted comparison", |s| {
        s.view()
            .is_some_and(|v| v.diff_options.mode == Comparison::Uncommitted && !v.diff.is_empty())
    })?;
    h.click(("comment", 2usize))?;
    h.input("Check this heading.")?;
    h.snapshot("review")?;
    h.click("submit-dialog")?;
    h.until("captured review", |s| {
        s.view().is_some_and(|v| v.reviews.len() == 1)
    })?;
    h.click("review-menu")?;
    h.choose("Attach to a new agent draft")?;
    h.until("attached review to draft", |s| {
        s.tab() == &Tab::New
            && s.drafts[&s.draft_key]
                .attachments
                .first()
                .is_some_and(|a| a.payload["comments"][0]["body"] == "Check this heading.")
    })?;
    h.click(("attachment", 0usize))?;
    h.until("previewed review comment", |s| s.modal.is_some())?;
    h.press("escape")?;
    let picture = fixture.cwd.parent().unwrap().join("picture.png");
    std::fs::write(&picture, include_bytes!("../../assets/icon.png"))?;
    let sample = fixture.cwd.parent().unwrap().join("test.bin");
    std::fs::write(&sample, vec![0u8; 1_048_613])?;
    h.update(|s, w, cx| s.read_attachments(vec![picture.clone(), sample], w, cx))?;
    h.until("staged image and binary file", |s| {
        let attachments = &s.drafts[&s.draft_key].attachments;
        attachments.len() == 3 && attachments[1].image && attachments[2].file.is_some()
    })?;
    h.click(("attachment", 1usize))?;
    h.until("previewed an attached image", |s| {
        s.modal.as_ref().is_some_and(Modal::has_image)
    })?;
    h.snapshot("attachment")?;
    h.press("escape")?;
    h.click(("detach", 1usize))?;
    h.until("removed attached image", |s| {
        s.drafts[&s.draft_key].attachments.len() == 2
    })?;
    h.update(|s, w, cx| s.read_attachments(vec![picture], w, cx))?;
    h.until("reattached image after binary file", |s| {
        s.drafts[&s.draft_key]
            .attachments
            .last()
            .is_some_and(|a| a.image)
    })?;
    h.update(|s, w, cx| s.focus_composer(w, cx))?;
    h.input("Follow the review")?;
    h.press("enter")?;
    h.until("created an agent with review and file", |s| {
        s.agent_id().is_some_and(|id| id != agent)
            && s.agent().is_some_and(|a| !a.running())
            && s.timeline
                .entries
                .iter()
                .any(|e| e.kind() == "assistant_message")
    })?;
    ensure!(
        std::fs::read_to_string(fixture.cwd.join("native-requests.jsonl"))?
            .lines()
            .any(|row| row.contains("Check this heading.")
                && row.contains("Uploaded file: test.bin")),
        "Missing review or host file reference at the offline provider"
    );
    h.update(|s, _, _| s.load_timeline(false))?;
    h.until("persisted image in host history", |s| {
        !s.timeline.loading
            && s.timeline
                .entries
                .iter()
                .any(|e| e.is_user() && !e.pictures().is_empty())
    })?;
    let index = h.update(|s, _, _| {
        s.timeline
            .entries
            .iter()
            .position(|e| e.is_user() && !e.pictures().is_empty())
            .unwrap()
    })?;
    h.snapshot("history-image")?;
    h.click(format!("message-image-{index}-0"))?;
    h.until("opened image from saved history", |s| {
        s.modal.as_ref().is_some_and(Modal::has_image)
    })?;
    h.snapshot("saved-image")?;
    h.press("escape")?;
    h.update(|s, w, cx| s.focus_composer(w, cx))?;
    h.input("plan-progress")?;
    h.press("enter")?;
    h.until("latest plan from host", |s| {
        s.timeline.tasks.len() == 2
            && s.timeline.tasks[0]["completed"] == true
            && s.timeline.tasks[1]["text"] == "Second step"
            && s.agent().is_some_and(|a| !a.running())
    })?;
    h.click("task-progress")?;
    h.until("expanded task list", |s| s.expanded.contains("task-list"))?;
    h.snapshot("plan")?;
    h.click("task-progress")?;
    h.until("preset-backed agent", |s| {
        s.agent().is_some_and(|a| a.has_selected_model_preset)
    })?;
    h.click("model")?;
    h.choose("Model presets")?;
    h.choose("Offline preset")?;
    h.choose("Delete preset")?;
    h.click("submit-dialog")?;
    h.until("deleted active preset", |s| {
        s.notice
            .as_ref()
            .is_some_and(|(message, _, _)| message == "Preset deleted")
    })?;
    h.update(|s, w, cx| s.focus_composer(w, cx))?;
    h.input("Keep my draft")?;
    h.press("enter")?;
    h.until("missing preset preserved the message", |s| {
        s.modal.is_some()
            && s.drafts
                .get(&s.draft_key)
                .is_some_and(|draft| draft.text == "Keep my draft" && !draft.sending)
    })?;
    h.choose("offline-model")?;
    h.until("plain model left deleted preset", |s| {
        s.agent().is_some_and(|a| !a.has_selected_model_preset)
    })?;
    ensure!(
        !std::fs::read_to_string(fixture.cwd.join("native-requests.jsonl"))?
            .contains("Keep my draft")
    );
    h.click("tab-list")?;
    h.choose("README.md")?;
    h.until("returned to diff from tab list", |s| {
        matches!(s.tab(), Tab::Changes(_))
    })?;
    h.click(("panel", 2usize))?;
    h.click("project-settings")?;
    h.until("project configuration", |s| s.modal.is_some())?;
    h.choose("Git instructions")?;
    h.input("Use descriptive branch names")?;
    h.snapshot("project-settings")?;
    h.click("submit-dialog")?;
    h.until("saved project settings", |s| {
        s.notice
            .as_ref()
            .is_some_and(|(message, _, _)| message.starts_with("Saved project settings"))
    })?;
    let settings: Value = serde_json::from_slice(&std::fs::read(fixture.cwd.join("ait.json"))?)?;
    ensure!(
        settings["metadataGeneration"]["branchName"]["instructions"]
            == "Use descriptive branch names"
            && settings["scripts"]["probe"]["command"].is_string(),
        "Did not preserve project script configuration"
    );
    h.click(("panel", 1usize))?;
    h.click("edit-file")?;
    h.until("file editor", |s| {
        s.view()
            .is_some_and(|v| v.editors.contains_key(s.tab()) && v.tree.loaded("."))
    })?;
    h.click("tree-options")?;
    h.choose("Hide hidden files")?;
    h.until("hidden paths excluded", |s| {
        !s.services.prefs.borrow().show_hidden && !s.explorer_contains(".git")
    })?;
    h.click("tree-options")?;
    h.choose("Sort by size")?;
    h.until("file size ordering", |s| {
        s.services.prefs.borrow().file_sort == FileSort::Size
    })?;
    h.update(|s, w, cx| s.reveal_file("docs/shortcuts.md", w, cx))?;
    h.until("revealed nested file without changing the editor", |s| {
        s.explorer_contains("docs/shortcuts.md") && s.tab() == &Tab::File("README.md".into())
    })?;
    h.snapshot("file-tree")?;
    h.click("tree-options")?;
    h.choose("Show hidden files")?;
    h.until("restored hidden paths", |s| s.explorer_contains(".git"))?;
    h.click("tree-options")?;
    h.choose("Sort by name")?;
    h.input("Native file edit  ")?;
    h.until("dirty marker", Desktop::has_edits)?;
    h.snapshot("file")?;
    let unsaved = h.update(|s, _, _| s.tab().clone())?;
    h.update(|s, w, cx| s.follow_file_link("shortcuts.md#L3C2", w, cx))?;
    h.until("resolved assistant link to docs/shortcuts.md", |s| {
        s.tab() == &Tab::File("docs/shortcuts.md".into())
            && s.view().is_some_and(|v| v.editors.contains_key(s.tab()))
    })?;
    ensure!(
        h.update(|s, _, cx| s.document_location(cx))? == Some((3, 2)),
        "Editor did not follow the link's source coordinates"
    );
    h.snapshot("file-link")?;
    h.press("cmd-a")?;
    h.click("reference-file")?;
    h.choose("New agent draft")?;
    h.until("referenced the selected line range", |s| {
        s.tab().is_draft()
            && s.drafts[&s.draft_key].attachments.first().is_some_and(|a| {
                text(&a.payload, "text").starts_with("Workspace file: docs/shortcuts.md\nLines: 1-")
            })
    })?;
    h.click(("detach", 0usize))?;
    h.update(|s, w, cx| s.follow_file_link("./README.md:2", w, cx))?;
    ensure!(
        h.update(|s, _, cx| s.tab() == &unsaved
            && s.document_location(cx) == Some((2, 1))
            && s.view().is_some_and(|v| v.editors[&unsaved].dirty))?,
        "File link lost unsaved edits"
    );
    eprintln!("✓ File links preserve unsaved edits");
    h.press(if cfg!(target_os = "macos") {
        "cmd-f"
    } else {
        "ctrl-f"
    })?;
    h.frame()?;
    h.input("Native")?;
    h.snapshot("editor-search")?;
    ensure!(
        h.update(|s, _, cx| s.search_open(cx, "Native"))?,
        "File find failed"
    );
    h.press("cmd-alt-g")?;
    h.input("3:3")?;
    h.click("submit-dialog")?;
    ensure!(
        h.update(|s, _, cx| s.document_location(cx) == Some((3, 3)) && s.has_edits())?,
        "Go to line lost the dirty buffer or cursor"
    );
    h.click("goto-line")?;
    h.input("2")?;
    h.click("submit-dialog")?;
    ensure!(
        h.update(|s, _, cx| s.document_location(cx) == Some((2, 1)))?,
        "Go to line status action failed"
    );
    eprintln!("✓ Go to line in unsaved editor with Find open");
    h.press("escape")?;
    h.press(if cfg!(target_os = "macos") {
        "cmd-,"
    } else {
        "ctrl-,"
    })?;
    h.click("display-options")?;
    h.choose("Show whitespace")?;
    h.choose("Indentation")?;
    h.choose("4 spaces")?;
    h.choose("Code size")?;
    h.choose("16 px")?;
    h.choose("Code font")?;
    h.snapshot("fonts")?;
    h.choose("Default")?;
    h.snapshot("editor-settings")?;
    h.press("escape")?;
    h.click("back")?;
    h.until("display settings preserved unsaved text", |s| {
        let prefs = s.services.prefs.borrow();
        s.page == Page::Workspace
            && s.has_edits()
            && prefs.editor.whitespace
            && prefs.editor.tab_size == 4
            && prefs.code_size == 16.
    })?;
    h.snapshot("editor-custom")?;
    h.press(if cfg!(target_os = "macos") {
        "cmd-w"
    } else {
        "ctrl-w"
    })?;
    ensure!(
        h.update(|s, _, _| s.has_edits() && s.modal.is_some())?,
        "An edit was discarded"
    );
    h.click("cancel-dialog")?;
    h.update(|s, w, cx| s.busy_exit(true, false, w, cx))?;
    h.snapshot("busy-exit")?;
    h.click(("reader-option", 1usize))?;
    h.click("cancel-dialog")?;
    ensure!(
        h.update(|s, _, _| s.has_edits() && s.services.quit_choice.get().is_none())?,
        "Cancelling quit lost a document or changed daemon retention"
    );
    h.press(if cfg!(target_os = "macos") {
        "cmd-s"
    } else {
        "ctrl-s"
    })?;
    h.until("save via shortcut", |s| !s.has_edits())?;
    ensure!(std::fs::read_to_string(fixture.cwd.join("README.md"))?.contains("Native file edit"));
    h.press(if cfg!(target_os = "macos") {
        "cmd-p"
    } else {
        "ctrl-p"
    })?;
    h.input("shct")?;
    h.until("live file picker results", Desktop::file_result_ready)?;
    h.snapshot("file-search")?;
    h.press("enter")?;
    h.until("fuzzy file picker opens selection", |s| {
        s.tab() == &Tab::File("docs/shortcuts.md".into())
            && s.view().is_some_and(|v| v.editors.contains_key(s.tab()))
    })?;
    h.update(|s, w, cx| s.open_tab(Tab::File("README.md".into()), w, cx))?;
    let destination = fixture.cwd.parent().unwrap().join("readme-copy.md");
    h.update(|s, _, _| {
        s.download_to(
            DownloadSource::File("README.md".into()),
            destination.clone(),
        )
    })?;
    h.until("downloaded a saved file", |s| {
        s.transfer.is_none() && destination.is_file()
    })?;
    ensure!(std::fs::read(&destination)? == std::fs::read(fixture.cwd.join("README.md"))?);
    h.update(|s, w, cx| s.open_tab(Tab::Note, w, cx))?;
    h.until("shared notepad", |s| {
        s.view().is_some_and(|v| v.editors.contains_key(&Tab::Note))
    })?;
    h.click("new-terminal")?;
    h.until("PTY restore", |s| s.terminal.slot.is_some())?;
    h.input("printf 'smoke-%s\\n' ok")?;
    h.press("enter")?;
    h.until("PTY keyboard input and output", |s| {
        s.terminal.contents().contains("smoke-ok")
    })?;
    h.snapshot("terminal")?;
    h.verify_terminal_mouse(fixture)?;
    h.resize(800., 570.)?;
    h.until("PTY follows window resize", |s| {
        s.terminal.size_matches() && s.terminal.contents().contains("smoke-ok")
    })?;
    h.snapshot("compact-terminal")?;
    h.click("panel")?;
    h.until("compact file panel", |s| s.compact_side == Side::Right)?;
    h.click("sidebar")?;
    h.until("compact sidebar", |s| s.compact_side == Side::Left)?;
    h.until("PTY follows side panel", |s| s.terminal.size_matches())?;
    h.resize(1340., 846.)?;
    h.until("terminal refitted", |s| s.terminal.size_matches())?;
    h.verify_terminal_search()?;
    h.verify_split(fixture)?;
    h.verify_terminal_palette(fixture)?;
    h.verify_retained_terminal()?;
    for (page, name) in [
        (Page::History, "history"),
        (Page::Schedules, "schedules"),
        (Page::Shares, "sharing"),
        (Page::Usage, "usage"),
        (Page::Settings, "settings"),
        (Page::Host, "host"),
        (Page::Online, "online"),
    ] {
        h.update(|s, w, cx| s.show_page(page, w, cx))?;
        h.until(name, |s| {
            !s.overview.loading
                && match page {
                    Page::Host => s.overview.stats.is_object(),
                    Page::Settings => s.overview.config.is_object(),
                    Page::History => !s.overview.history.is_empty(),
                    Page::Usage => {
                        !s.overview.ledger.loading() && !s.overview.ledger.rows().is_empty()
                    }
                    _ => true,
                }
        })?;
        ensure!(
            h.update(|s, _, _| s.overview.error.is_none())?,
            "page {name} failed"
        );
        h.snapshot(name)?;
        if page == Page::Usage {
            for (label, group) in [
                ("By model", UsageGroup::Model),
                ("By outcome", UsageGroup::Outcome),
                ("By source", UsageGroup::Source),
                ("By day", UsageGroup::Day),
            ] {
                h.click("usage-model")?;
                h.choose(label)?;
                h.until("loaded grouped usage", |s| {
                    s.overview.ledger.group == group && !s.overview.ledger.rows().is_empty()
                })?;
            }
            h.click(("days", 30usize))?;
            h.until("updated reporting period", |s| {
                s.overview.ledger.days == 30 && !s.overview.ledger.rows().is_empty()
            })?;
            h.click(("usage-row", 0usize))?;
            h.until("cost and token reporting coverage", |s| {
                s.modal
                    .as_ref()
                    .is_some_and(|m| m.reader_has("Cache read") && m.reader_has("Cost data"))
            })?;
            h.snapshot("usage-detail")?;
            h.press("escape")?;
        }
        if page == Page::Settings {
            let prior = h.update(|s, _, cx| s.composer.read(cx).value().to_string())?;
            for (choice, expected, caption) in [
                (Language::Chinese, "设置", "settings-zh"),
                (Language::Arabic, "الإعدادات", "settings-ar"),
                (Language::Japanese, "設定", "settings-ja"),
                (Language::English, "Settings", "settings-en"),
            ] {
                h.click("language")?;
                h.choose(choice.native_name())?;
                h.until("localized settings and menus", |s| {
                    s.modal.is_none()
                        && s.services.prefs.borrow().language == choice
                        && Binding::Settings.label() == expected
                })?;
                ensure!(
                    h.update(|s, _, cx| {
                        gpui::base::LayoutDirection::global(cx).is_rtl()
                            == (choice == Language::Arabic)
                            && s.composer.read(cx).value().as_str() == prior
                    })?,
                    "Switching the interface language changed the draft or reading direction"
                );
                h.snapshot(caption)?;
            }
            h.click("default-behavior")?;
            h.choose("Steer")?;
            ensure!(
                h.update(|s, _, _| s.services.prefs.borrow().active_turn == ActiveTurn::Steer)?,
                "Default send setting did not persist"
            );
            h.app.update_window(h.window, |_, w, cx| {
                w.scroll(
                    "enter",
                    gpui::ScrollDelta::Pixels(point(px(0.), px(-550.))),
                    cx,
                );
            })?;
            h.frame()?;
            h.frame()?;
            h.snapshot("host-settings")?;
            h.click("manage-skills")?;
            h.choose("Choose skills")?;
            h.snapshot("skills")?;
            h.choose("Save and install")?;
            h.until("server skill selection", |s| {
                s.notice
                    .as_ref()
                    .is_some_and(|(msg, _, _)| msg == "Agent skills updated")
            })?;
            h.click("metadata-model")?;
            h.choose("offline-model")?;
            h.click("submit-dialog")?;
            h.until("metadata model preference", |s| {
                s.overview.config["metadataGeneration"]["providers"][0]["model"] == "offline-model"
            })?;
            h.click("host-instructions")?;
            h.input("Write clear explanations.")?;
            h.click("submit-dialog")?;
            h.until("saved host instructions", |s| {
                s.overview.config["appendSystemPrompt"] == "Write clear explanations."
            })?;
            h.click("metadata-model")?;
            h.choose("Automatic")?;
            h.click("submit-dialog")?;
            h.until("automatic metadata selection", |s| {
                s.overview.config["metadataGeneration"]["providers"] == json!([])
            })?;
            h.verify_provider_settings(fixture)?;
        }
    }
    h.update(|s, w, cx| {
        apply_theme(Appearance::Dark, Some(w), cx);
        s.open_tab(Tab::New, w, cx);
    })?;
    h.snapshot("dark")?;
    h.resize(760., 510.)?;
    h.snapshot("compact")?;
    h.click("panel")?;
    h.snapshot("compact-files")?;
    h.resize(1340., 846.)?;
    h.press(if cfg!(target_os = "macos") {
        "cmd-k"
    } else {
        "ctrl-k"
    })?;
    ensure!(
        h.update(|s, _, _| s.modal.is_some())?,
        "Command palette shortcut failed"
    );
    h.snapshot("palette")?;
    h.press(if cfg!(target_os = "macos") {
        "cmd-shift-t"
    } else {
        "ctrl-shift-t"
    })?;
    ensure!(
        h.update(|s, _, _| s.modal.is_some() && s.tab() == &Tab::New)?,
        "A workspace shortcut escaped the dialog"
    );
    h.press("escape")?;
    ensure!(
        h.update(|s, _, _| s.modal.is_none())?,
        "Escape did not dismiss palette"
    );
    h.verify_windows()?;
    h.verify_voice_call()?;
    h.verify_bot()?;
    h.press(if cfg!(target_os = "macos") {
        "cmd-n"
    } else {
        "ctrl-n"
    })?;
    h.choose("Search GitHub")?;
    h.until("host repository list", Desktop::file_result_ready)?;
    h.input("offline")?;
    h.until("GitHub search on isolated host", Desktop::file_result_ready)?;
    h.snapshot("github-search")?;
    h.press("enter")?;
    h.input("~/example checkout")?;
    h.snapshot("clone")?;
    h.click("submit-dialog")?;
    let cloned = fixture
        .cwd
        .parent()
        .unwrap()
        .join("example checkout/sample");
    h.until("cloned project opens its own workspace", |s| {
        s.cwd() == cloned.to_string_lossy()
    })?;
    ensure!(
        std::fs::read_to_string(cloned.join("README.md"))? == "Hello\n",
        "Cloned repository contents did not match HEAD"
    );
    h.verify_forge(fixture)?;
    h.verify_shortcuts()?;
    h.verify_launch()?;
    h.verify_session_browser(fixture)
}

/// If a native assertion aborts AppKit, normal quit callbacks won't run.
/// The parent knows only the child test's private data directory. Verify
/// both PID and arguments before stopping an orphan on this error path.
struct WindowTestHost(PathBuf);
impl Drop for WindowTestHost {
    fn drop(&mut self) {
        let Ok(lock) = std::fs::File::open(self.0.join("instance.lock")) else {
            return;
        };
        if !matches!(lock.try_lock(), Err(std::fs::TryLockError::WouldBlock)) {
            return;
        }
        let Some(id) = std::fs::read_to_string(self.0.join("window-test.pid"))
            .ok()
            .and_then(|s| s.parse::<i32>().ok())
            .filter(|id| *id > 1)
        else {
            return;
        };
        let Ok(info) = std::process::Command::new("/bin/ps")
            .args(["-ww", "-p", &id.to_string(), "-o", "command="])
            .output()
        else {
            return;
        };
        let marker = format!(" --data-dir {} --listen 127.0.0.1:0 ", self.0.display());
        if info.status.success() && String::from_utf8_lossy(&info.stdout).contains(&marker) {
            use nix::{
                sys::signal::{Signal, kill},
                unistd::Pid,
            };
            let _ = kill(Pid::from_raw(id), Signal::SIGTERM);
            for _ in 0..50 {
                if lock.try_lock().is_ok() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(60));
            }
        }
    }
}

/// Exercise the actual platform windows in another process. NSApplication
/// may terminate after the quit callback without unwinding Rust's stack.
pub fn native() -> Result<()> {
    let root = tempfile::Builder::new().prefix("ait-window-").tempdir()?;
    let path = root.path().canonicalize()?;
    let data = path.join("data");
    let _guard = WindowTestHost(data.clone());
    let project = path.join("Desktop project");
    std::fs::create_dir(&project)?;
    let prefs = path.join("prefs");
    let mut process = std::process::Command::new(std::env::current_exe()?);
    process
        .env_clear()
        .env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin")
        .env("HOME", &path)
        .env("SHELL", "/bin/sh")
        .env("AIT_SERVER_DATA_DIR", &data)
        .env("AIT_GPUI_HOME", &prefs)
        .env("AIT_GPUI_TEST_CHILD", "1")
        .env("AIT_SPEECH_PROVIDER", "disabled")
        .env("RUST_BACKTRACE", "1")
        .current_dir(&path)
        .arg("--window-smoke")
        .arg("--open-project")
        .arg(&project);
    if let Some(daemon) = std::env::var_os("AITD_BIN") {
        process.env("AITD_BIN", PathBuf::from(daemon).canonicalize()?);
    }
    #[cfg(target_os = "macos")]
    process.env("AIT_GPUI_TEST_PAGE", web_test::start_page()?);
    let mut child = process.spawn()?;
    let start = Instant::now();
    loop {
        if let Some(status) = child.try_wait()? {
            ensure!(status.success(), "Window process exited with {status}");
            break;
        }
        if start.elapsed() > Duration::from_secs(55) {
            let _ = child.kill();
            let _ = child.wait();
            anyhow::bail!("Native application failed to exit");
        }
        std::thread::sleep(Duration::from_millis(80));
    }
    ensure!(
        prefs.join("windows-verified").exists(),
        "Native test did not reach a connected window"
    );
    let saved: Preferences =
        serde_json::from_slice(&std::fs::read(prefs.join("preferences.json"))?)?;
    let placement = saved.placement.context("No saved window bounds")?;
    ensure!(
        (placement.width - 975.).abs() < 3.,
        "Unexpected window placement {placement:?}"
    );
    eprintln!("✓ Native windows restored and saved the resized width");
    let lock = std::fs::File::open(data.join("instance.lock"))?;
    lock.try_lock()
        .map_err(|_| anyhow::anyhow!("The owned daemon is still running after application exit"))?;
    eprintln!("✓ Native windows shared a daemon, connected and shut down cleanly");
    Ok(())
}

pub(super) fn watch_native(services: Services, cx: &mut App) {
    cx.spawn(async move |cx| {
        let mut opened = false;
        let mut resized = false;
        #[cfg(target_os = "macos")]
        let mut browser_test = web_test::Steps::default();
        #[cfg(target_os = "macos")]
        let mut tray_test = tray::TestSteps::default();
        let mut original = None;
        let mut recorded = None;
        let started = Instant::now();
        loop {
            cx.background_executor()
                .timer(Duration::from_millis(180))
                .await;
            if let Some(id) = services.daemon.owned_pid()
                && recorded != Some(id)
            {
                let dir = std::env::current_dir().unwrap().join("data");
                std::fs::write(dir.join("window-test.pid"), id.to_string()).unwrap();
                recorded = Some(id);
            }
            let done = cx.update(|cx| {
                let views = services
                    .windows
                    .borrow()
                    .iter()
                    .filter_map(|v| v.upgrade())
                    .collect::<Vec<_>>();
                if started.elapsed() > Duration::from_secs(40) {
                    eprintln!("Native connection timed out, {} windows", views.len());
                    for view in views {
                        eprintln!("Connection error {:?}", view.read(cx).connection.error);
                    }
                    cx.quit();
                    return true;
                }
                if views.is_empty()
                    || !views
                        .iter()
                        .all(|v| v.read(cx).connection.ready && v.read(cx).connection.online())
                {
                    return false;
                }
                if !opened {
                    let project = std::env::current_dir().unwrap().join("Desktop project");
                    if std::path::Path::new(views[0].read(cx).cwd()) != project {
                        return false;
                    }
                    if !resized {
                        cx.update_window(cx.windows()[0], |_, w, _| {
                            w.resize(size(px(975.), px(615.)))
                        })
                        .unwrap();
                        resized = true;
                        return false;
                    }
                    if !services
                        .prefs
                        .borrow()
                        .placement
                        .as_ref()
                        .is_some_and(|p| (p.width - 975.).abs() < 3.)
                    {
                        return false;
                    }
                    #[cfg(target_os = "macos")]
                    if !tray_test.advance(&services, &views[0], cx) {
                        return false;
                    }
                    #[cfg(target_os = "macos")]
                    if !cx
                        .update_window(cx.windows()[0], |_, w, cx| {
                            views[0].update(cx, |s, cx| browser_test.advance(s, w, cx))
                        })
                        .unwrap()
                    {
                        return false;
                    }
                    eprintln!(
                        "✓ First platform window opened a local folder from the command line"
                    );
                    services.open(Target::Local, None, cx);
                    opened = true;
                    return false;
                }
                if views.len() == 2 && cx.windows().len() == 2 {
                    for handle in cx.windows() {
                        let width = cx
                            .update_window(handle, |_, w, _| f32::from(w.bounds().size.width))
                            .unwrap();
                        assert!((width - 975.).abs() < 3., "Window width was {width}");
                    }
                    assert_eq!(views[0].read(cx).host_id(), views[1].read(cx).host_id());
                    assert!(!views[0].read(cx).host_id().is_empty());
                    assert!(
                        views
                            .iter()
                            .all(|v| v.read(cx).dir.projects.rows.len() == 1)
                    );
                    let current = views[0]
                        .read(cx)
                        .connection
                        .server
                        .as_ref()
                        .unwrap()
                        .instance
                        .clone();
                    let second = &views[1]
                        .read(cx)
                        .connection
                        .server
                        .as_ref()
                        .unwrap()
                        .instance;
                    if current != *second {
                        return false;
                    }
                    if let Some(initial) = &original {
                        if initial == &current {
                            return false;
                        }
                        eprintln!("✓ Both native windows reconnected to a new daemon instance");
                    } else {
                        let check = std::process::Command::new(std::env::current_exe().unwrap())
                            .env("AIT_GPUI_NO_SPAWN", "1")
                            .arg("--check")
                            .output()
                            .unwrap();
                        assert!(
                            check.status.success(),
                            "{}",
                            String::from_utf8_lossy(&check.stderr)
                        );
                        eprintln!("✓ Separate read-only process discovered the managed daemon");
                        original = Some(current);
                        let pid = services
                            .daemon
                            .owned_pid()
                            .expect("a daemon was not launched");
                        let handle = cx.windows()[0];
                        cx.update_window(handle, |_, w, cx| {
                            views[0].update(cx, |s, cx| s.relaunch(pid, w, cx));
                        })
                        .unwrap();
                        return false;
                    }
                    let path = PathBuf::from(std::env::var_os("AIT_GPUI_HOME").unwrap());
                    std::fs::create_dir_all(&path).unwrap();
                    std::fs::write(path.join("windows-verified"), b"ok").unwrap();
                    eprintln!("✓ Second platform window connected to the same daemon");
                    let handle = cx.windows()[0];
                    cx.update_window(handle, |_, w, cx| {
                        views[0].update(cx, |s, cx| {
                            s.quit(true, w, cx);
                            assert!(
                                s.checking_exit.is_some(),
                                "Quit skipped the local host check"
                            );
                        });
                    })
                    .unwrap();
                    return true;
                }
                false
            });
            if done {
                break;
            }
        }
    })
    .detach();
}
