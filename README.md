# Ait GPUI

A native Rust desktop client for Ait. GPUI renders the windows, project sidebar, chat, task board, file editor, diffs, terminal and settings. The application is **one Cargo package with one executable**. It uses the existing `aitd` service for projects, agents, Git and terminals. The app builds without an Ait source checkout, Node.js or Electron.

![Ait GPUI showing a conversation and the live changes panel](docs/conversation.png)

## Local packages

The builds are in `target/release/bundle`. Compare each downloaded archive’s SHA-256 digest with its entry in `SHA256SUMS` before extracting it.

| Platform | Package | Local host |
| --- | --- | --- |
| macOS on Apple Silicon | `Ait-GPUI-0.1.0-macos-arm64.zip` | Includes Ait 0.3.19 |
| macOS on Apple Silicon, client | `Ait-GPUI-0.1.0-macos-arm64-client.zip` | Supply a daemon or connect to another computer |
| Linux x86-64 | `ait-gpui-0.1.0-linux-x86_64.tar.gz` | Includes Ait 0.3.19 |
| Linux x86-64 client | `ait-gpui-0.1.0-linux-x86_64-client.tar.gz` | Supply a daemon or connect to another computer |
| Windows x64 client | `ait-gpui-0.1.0-windows-x86_64.zip` | Connect to an existing host |
| Source | `ait-gpui-0.1.0-source.tar.gz` | Builds the GPUI client |

## Start on macOS

If you have the packaged build, open **Ait GPUI.app** in `target/release/bundle/osx` or extract the macOS ZIP and open the app inside. This Apple Silicon build includes Ait’s 0.3.19 daemon. It reuses an existing host when available and leaves your Ait installation in place. The local build is ad-hoc signed. It has a separate app identifier and preferences directory from Ait Desktop.

To build from source, install Rust through rustup and the Xcode command line tools. `rust-toolchain.toml` selects Rust 1.100.0 for this checkout. Cargo uses GPUI through `gpui-kit` with versions pinned in `Cargo.lock`. The toolchain pin applies to this checkout.

```sh
cargo run --locked --release
```

1. Choose **Open folder** or **New workspace**. Browse folders on the connected host, enter a path, or search the host’s GitHub repositories and clone one. GitHub search needs an authenticated `gh` on that host.
2. Select a provider and model at the bottom of the composer. Install and sign in to a CLI provider on the host or [connect a model to AIT Agent](#ait-agent). Ait accounts are optional for local use.
3. Send a prompt. Open the **Task board** to see other agents and respond to approvals. Select the arrow on a task card to open its conversation.
4. Use the right panel to inspect changes, edit files, or run workspace scripts. Use the terminal icon for a new shell, or the tab menu for a terminal profile.

To provision a new workspace in an existing project, open the project’s **+** menu. Choose a directory, worktree or branch. After **Continue** you can open it, start a terminal, or select a model and send the first prompt. A pull or merge request opens for inspection. Workspace and project guests start agents after opening the workspace.

**New workspace** lists in-flight or interrupted requests in this window. Choose **Check status** to recover a completed launch after reconnecting. **Retry request** uses the original workspace and message IDs. Requests and their prompts stay in memory until resolved, forgotten, or the window or host changes. Closing the progress dialog leaves the operation running in the background.

Open **Display preferences** beside Workspaces to group by status, show branch names or activity, and choose the indicators for labels, changes, pull requests and services. Pinned workspaces appear once at the top. The project and label filters combine with the search box and only affect that window. The same order drives keyboard navigation. Select the **×** in the filter field to clear all filters.

The app also accepts local folders from Finder, the Linux desktop launcher or the command line. Local `file://` URLs work too. Each opens in its own window. Command-line paths are disabled when the default target is remote.

```sh
cargo run --locked --release -- --open-project . ../another-project
```

**Copy agent link** in the tab menu copies an `ait-gpui://h/…/agent/…` URL. The macOS app registers this scheme separately from Ait Desktop. The command line and **Open agent link** in the command palette also accept `ait://h/…/agent/…` URLs. Agent links only navigate to an active agent on a matching connected host. They carry no token and cannot connect to a new address.

Open `ait-gpui://usage` to view account usage. The app prefers a window connected to a host where usage is available. The command line also accepts `ait://usage`.

**A local connection uses your real Ait data.** Operations on the host, including approvals, Git changes, profile edits and terminal input, affect the same resources as other Ait clients. To try the app with separate host data and preferences, use the following command with an installed daemon.

```sh
profile=$(mktemp -d)
AIT_SERVER_DATA_DIR="$profile/host" AIT_GPUI_HOME="$profile/desktop" \
  AITD_BIN=/Applications/Ait.app/Contents/Resources/bin/aitd \
  cargo run --locked --release
```

These directories isolate Ait state. The host can still access folders and configured providers under your user account. The automated tests below use an offline provider and a temporary home.

## Connections

Open the host selector at the bottom left to switch hosts. Windows can connect to different hosts.

| Connection | How it works |
| --- | --- |
| Local | Discovers the running Ait daemon, or starts one on a loopback port on macOS and Linux. On Windows, connect to an existing host. |
| Direct | Enter a WebSocket address and daemon API token separately. A bare hostname defaults to port 7316. Use `wss://` for an encrypted connection. Plain `ws://` sends the token and session data in clear text. |
| SSH | Enter a known OpenSSH host or `ssh://user@host:22?daemonPort=7316` and a separate Ait API token. The app uses noninteractive SSH authentication with strict host-key checking. The remote daemon must already be listening on loopback. |
| Online service | Sign in through your browser to reach online hosts. Choose the default service, global service or a trusted custom HTTPS endpoint. The app keeps the account session in memory. |

**Save this connection** remembers a direct or SSH endpoint after a successful connection. The app keeps the token in the system credential store and the expected server ID in preferences. Reconnection checks that ID. **Forget connection** removes the saved entry and token. SSH uses your existing OpenSSH keys and known hosts.

**Authorize this computer** is an explicit action on the Online service page when connected to a compatible local daemon and signed in to an official service. The daemon maintains machine authorization across sign-outs and restarts. **Disconnect** revokes it. The daemon must be running for other devices to reach the host.

Local discovery uses `AIT_SERVER_DATA_DIR` or the first existing directory in `~/.ait`, `~/.ait-server-desktop`, `~/.ait-server`. New installs default to `~/.ait`. When launching a daemon the app checks `AITD_BIN`, bundled and adjacent helpers, standard Ait.app locations on macOS, and `aitd` on `PATH`.

The desktop only manages the lifetime of a daemon it launched. **Settings → Host settings** lets you edit the next listen address, restart that process or keep it running after exit. A retained process is treated as externally managed the next time you connect. An existing host stays running when GPUI quits. If work is still in progress on an app-managed host, the quit dialog offers to leave the daemon running. Restart or stop actions apply only to the process started by this client.

Desktop launchers sometimes provide only a system `PATH`. On Unix, the app can read the search path from the login shell before starting the daemon, with a timeout. Only the path is imported.

### Environment

| Variable | Purpose |
| --- | --- |
| `AITD_BIN` | Path to a compatible daemon binary. |
| `AIT_SERVER_DATA_DIR` | Ait daemon state, token and log directory. |
| `AIT_SERVER_LISTEN` | Override the local listen address, for example `127.0.0.1:0` or `[::1]:7316`. |
| `AIT_GPUI_NO_SPAWN` | Set to `1` to require an existing daemon. Unset to allow local startup. |
| `AIT_GPUI_URL` | Use a direct or SSH endpoint for the default connection. Requires `AIT_SERVER_TOKEN`. The host picker calls this **Configured host**. Invalid settings leave the client disconnected. |
| `AIT_SERVER_TOKEN` | Daemon bearer token. Local discovery normally reads Ait’s private `local-api.token`. |
| `AIT_GPUI_HOME` | Override the GPUI preferences directory. |
| `AIT_GPUI_LOGIN_PATH` | Set to `0` to skip login-shell discovery or `1` to request it explicitly. |
| `AIT_GPUI_LOG_GRAPHICS` | Set to `1` for renderer diagnostics on stderr. |

Run `AIT_GPUI_NO_SPAWN=1 cargo run --locked --release -- --check` for a read-only connection check. It prints the host version and directory counts. It does not print the token or names of projects and agents.

For an SSH connection, supply the remote daemon’s token through `AIT_SERVER_TOKEN` and set `AIT_GPUI_URL` to an address such as `ssh://dev@work:2222?daemonPort=7316`. The SSH server listens on port 2222 in this example. Its Ait daemon listens on loopback port 7316. The client uses OpenSSH’s existing host key records and noninteractive authentication. If you prefer to enter the token in a masked field, use **SSH connection** in the host picker.

Preferences include window layout, provider selection, open file paths and unsent draft **text**. The file is saved atomically as `preferences.json` under `~/Library/Application Support/Ait GPUI` on macOS, `$XDG_CONFIG_HOME/ait-gpui` or `~/.config/ait-gpui` on Linux, or `%APPDATA%\Ait GPUI` on Windows. Draft text is plaintext. Unsaved editor contents, one-off agent instructions and attachment bytes stay in memory. Saving a connection, signing in to an account and publishing a machine are separate actions.

## Workflows

### Conversations

- Start independent agent drafts. Each keeps its own text, provider settings, instructions and attachments. Drag tabs to reorder them or middle-click to close. Open the same workspace in another window to watch two conversations. The client remembers your reading position and expanded tools in up to six recent chats while connected, subject to a memory limit. It refreshes the conversation when you return.
- Type `@` to find workspace files. Type `/` for native provider commands and skills. The client checks the provider catalog before handling `/btw`, `/clear` or `/exit` on an existing agent. Archiving requires confirmation.
- Both sides of a conversation support Markdown. Write inline math as `\(x^2\)` or `$x^2$` and display math as `\[x^2\]` or `$$x^2$$`. GPUI renders supported formulas locally in [light](docs/equations.png) and [dark](docs/equations-dark.png) themes. Copying a message preserves the source. Formulas that exceed the rendering limits fall back to text.
- Queue, steer or interrupt a pending turn. Answer questions, review permission requests, inspect plans and tool output, follow child agents and open side questions. Press Tab to accept an available follow-up suggestion without sending it.
- Use the agent menu to search prompts, export Markdown or HTML, resume or import sessions, rewind a conversation, or fork at a message. Choose what to include before attaching a long conversation to a draft.
- **Tab picker → Import a session** searches saved sessions for a provider in the current folder. Search by name, prompt or session ID. **History → Native sessions** lists sessions across projects, including archived conversations that the provider can restore. The confirmation shows a prompt summary or, when supported, a full preview with older messages. Importing an archived session can restore its original Ait identity.
- **Reload agent** asks the host to stop the idle provider process and read its saved transcript. This can discard unsaved provider state. Review the warning first. Use **Refresh** for a routine update from the host.
- Paste or drop images and files, or use the attachment picker. Larger and binary files upload in acknowledged chunks. Images in replies open on demand. Source links such as `src/main.rs:42` and `README.md#L2-L8` open the workspace editor.
- On a compatible host, the microphone menu offers dictation into the draft and voice calls with a writable agent. Audio goes to the selected host and its speech provider after confirmation. Switching tabs or leaving the window stops capture. The packaged macOS app includes the microphone permission description.

### AIT Agent

On a compatible host you own, open **Settings → Providers** and choose **Details…** for **AIT Agent**. Select **Model providers → Add model provider**. Use a local, SSH, WSS or private Online connection to manage keys.

1. Choose OpenAI Chat Completions, OpenAI Responses, DeepSeek, Anthropic Messages, Azure OpenAI Responses, Google Gemini, Vertex AI Express or Amazon Bedrock ConverseStream.
2. Give the connection a unique name and check the base URL. Use HTTPS or a loopback HTTP address on the host. Enter model IDs or deployment names separated by commas. When discovery is available, leave the list blank to fetch it.
3. Check the destination before typing a key into the masked field. **Test connection** asks the host to try the key. Testing a manually specified model sends a short chat request and may incur a charge. Automatic discovery fetches the model list.
4. Confirm **Save** only if you trust the host. **The host stores the API key in a private, unencrypted file.** Select **AIT Agent**, the connection name and a model in the composer. [See an example with a local test provider](docs/ait-agent.png).

Open a saved connection to inspect its models, refresh a discovered list, replace credentials or remove the connection. After replacement or removal, select a model again for affected sessions.

### Working with a repository

- Manage projects, icons, worktrees, labels, pins, scripts and lifecycle hooks. Inspect recovery options for archived workspaces. Project configuration, shared notes and file edits use revision checks.
- Open [**Workspace settings**](docs/workspace-settings.png) from the workspace menu or the Mod+T tab picker. Check your role, agent file access, isolation and any sharing inherited from the project or host. Standalone terminals run as the host user outside agent isolation. Owners can manage sharing and pause or resume a workspace bot here.
- In **Files**, open the file tree options to sort by name, size or last change and to show or hide dotfiles. **Reveal in file tree** opens the active file’s parent folders and highlights its row.
- Use the native code editor for text up to 1 MiB and the shared notepad for up to 256 KiB. Preview images and Markdown, save copies locally, or open the local workspace in an installed editor. A download is written to a temporary file and published after it completes.
- Use **Add to chat** in the file or changes menu to reference a saved workspace file without replacing the draft. The editor also accepts selected lines. References contain paths and line numbers. Save edits first if the agent should see them.
- Compare uncommitted work, committed branch changes or all changes where supported. Search the patch or jump between changes with the arrows. Attach line comments to an agent draft for review. Inspect commits and pull requests, switch branches, stash, commit, rebase, merge, pull and push.
- For **Switch branch**, **Set base branch** and **Check out a branch**, type part of a branch name. The host searches local and origin branches in that project. An exact-name check is available for branches beyond the result limit.
- From the branch menu, search issues and pull requests. Open **Pull request status** for the current branch to inspect review threads, checks, logs and annotations. On a compatible host, owners can confirm a merge or change auto-merge. The client checks the request again after confirmation and stops when the target or review status has changed. The repository still enforces its own rules.
- Open a terminal profile or reconnect to an existing PTY. Search the local scrollback with Mod+F. Shift-drag selects text when the foreground program captures the mouse. Closing a tab leaves the process running. **End terminal** terminates it.
- Choose **Split pane down** or **Split pane right** for an independent terminal next to the active tab. Drag the divider to resize it. A side-by-side split stacks on narrow windows. **Focus mode** maximizes the active pane without changing the saved layout. Up to two recent background terminals in the same workspace can stay connected, depending on the scrollback budget. A dot indicates new output. The terminal follows the app’s light or dark theme.
- On macOS, local workspaces can open private WebKit browser tabs. GPUI owns the toolbar and tab layout. The browser blocks new windows and downloads. The app does not inject a bridge or a daemon token into web pages.
- For a remote workspace you own, choose **New browser tab** to open a static preview. Ait resolves the hostname and connects from the selected host, including for `localhost`. The same reader is available on other desktop platforms when the host supports the browser tunnel. The toolbar shows the serving host and HTTP status. Use **Links** to inspect destinations or follow a redirect, **View source** to inspect HTML or JSON, and **Mod+F** to search. The reader loads one HTTP or HTTPS resource at a time, up to 2 MiB. It runs no page scripts, stores no cookies and never falls back to local networking. The host can see the destination and plain HTTP data. Avoid sensitive URLs.

![Pull request checks and review actions in an offline Git repository](docs/pull-request.png)

### Host and app settings

- Pick models, presets, reasoning effort, permission modes and provider features. Save agent profiles, run provider diagnostics, edit host instructions and review skill changes before installation. Provider availability and configuration depend on the host. Ait 0.3.16 saves appended host instructions but does not send them to managed agents. Use a daemon containing [Ait #1055](https://github.com/ait-app/ait/pull/1055) for that behavior.
- Review the task board, usage and spending limits, resource history, schedules, shares and invitations. Host settings affect other clients. Guest controls are filtered by the share scope.
- **Usage** groups calls by provider, model, UTC day, source or outcome over the last 1, 7 or 30 days. Select a row for exact input, output and cache counts, failures, and cost coverage. A dash means the provider supplied no value. **≥** marks partial token counts and **\*** marks cost reported for only some requests. Open **Agent account usage** in the active conversation menu for the limits of the account used by that agent. Its limits can differ from the host account.
- **Settings → Desktop → Language** follows system preferences by default. You can choose Arabic, English, French, Japanese, Korean, Brazilian Portuguese, Russian, Simplified Chinese or Spanish. The main controls, desktop menus and common actions change across windows. Text from the host and your projects keeps its original language. Some explanatory text, dialogs, diagnostics and less common actions still use English.
- Set appearance, type sizes, code font, indentation, wrapping and notification preferences. On macOS the optional menu bar item keeps the app available after the last window closes. Use **Quit Ait** to exit.
- To try the workspace bot, enable **Settings → About → Experimental workspace bot** and choose **Workspace bot** from the tab picker. The host runs the bot. Hiding its tab leaves it running. Owners can pause it, edit memory, change permissions, review tickets, answer a blocked worker and manage channels. Review tool permissions before connecting a channel.

### Workspace bot permissions

Open **Tool access → What the Bot can do** during setup or from the bot’s settings. **Observe** lets the bot inspect work and use the notepad. **Assistant** adds starting and stopping agents, schedules and agent management. On hosts with scoped permissions, Assistant limits prompting and configuration to agents the bot started. **On older hosts, agent management covers all agents in the workspace.** Check the displayed scope before saving.

**Manager** can manage all agents, run scripts and create worktrees on hosts with that capability. Terminal input requires a separate choice. Review the provider modes the bot can assign to agents, especially modes that skip approvals. The client checks for changes by other clients before saving permissions. Another client can still make a change between that check and the host’s write.

### Messaging channels

Choose **Workspace bot → Settings → Channels → Add channel** on a host you own. Available methods depend on the connected daemon.

- **Pair** offers a QR code for Telegram, Feishu, WeChat or QQ. Telegram requires a BotFather token. Photon iMessage requires a project ID, API key and sending identity. For Photon, send the displayed code from that identity using iMessage. QR codes are rendered locally and expire. Dismiss a waiting code to request cancellation.
- **Connect** verifies an app ID and secret through the host for Lark, Feishu or QQ. Successful verification enables the channel even if you close the progress window. The host stores the credentials. For account setup, use a local connection, SSH, WSS or a trusted Online host.
- Pairing or connecting can allow anyone who can message that bot to request work. Group access is a separate choice where available. Photon processes iMessage content through its service. Removing the channel leaves a line assignment in place, and older daemon versions may be unable to open the updated data.
- To start disabled, choose the Telegram or Feishu option marked **Starts disabled** and use a credential already configured on the host such as `env:AIT_SERVER_CREDENTIAL_MY_BOT`. Keep the secret on the host.

**Webhook** requests an endpoint from the Ait Online service. Creating a webhook enables it immediately. Copy the URL and one-time secret before closing the receipt. Anyone with both values can send requests to the bot. To replace a lost or exposed secret, open the channel and choose **Rotate secret**. Update existing senders because the old secret stops working immediately. Copying sends a value to your system clipboard, which other apps and clipboard history can read.

**GitHub App** connects pull request reviews to projects on this host. Enter your app’s client ID, add each repository under its Ait project and list the GitHub users allowed to request reviews. Use one app installation for all the repositories in a channel. Select the status language and choose **Review settings**. On a compatible host, select a local PEM file or paste the key from the clipboard. Confirm the host and allowed senders before sending the key to the host for storage. A host without key upload support uses a credential reference and installation ID. After creation, copy the URL and secret to your GitHub App’s webhook settings.

When editing a GitHub channel, you can keep the saved key. The app checks whether the channel changed before submitting your edits. Other clients can still change the channel between that check and the host’s write.

![Task board with approval details on a disposable host](docs/task-board.png)

### Keyboard shortcuts

Use Command for Mod on macOS and Control on other platforms. The table lists defaults. Open **Settings → Keyboard shortcuts → Customize** or select the keyboard icon in the sidebar to record, unassign or reset an app shortcut. Changes apply across all windows. Editing, numeric jumps, composer focus, message submission and quit shortcuts are fixed.

| Shortcut | Action |
| --- | --- |
| Mod+/ | Show keyboard shortcuts |
| Mod+K | Command palette |
| Mod+Shift+P / Mod+Shift+Backspace | Pin or unpin / confirm workspace archive |
| Mod+[ or Mod+] | Previous or next workspace |
| Mod+1 through Mod+9 | Jump to a workspace in sidebar order |
| Command+Option+1 through 9 on Mac, Alt+1 through 9 elsewhere | Jump to a tab |
| Mod+L | Focus the composer or the current browser’s address bar |
| Mod+N / Mod+Shift+N | New workspace / new window |
| Mod+O / Mod+P | Open a project folder / find a workspace file |
| Mod+Shift+O | Open in a local editor |
| Mod+F / Mod+Alt+F | Find in a conversation, terminal, patch or editor / replace in the editor |
| Mod+Alt+G | Go to line, optionally with a column, such as `12:4` |
| Mod+Alt+T | Cycle through system, light and dark appearances |
| Mod+\\ / Mod+Shift+\\ | Split terminal right / down |
| Mod+Shift+F | Toggle focus mode |
| Mod+T | Tab picker |
| Mod+Shift+A / Mod+Shift+T | New agent / new terminal |
| Mod+B / Mod+E / Mod+. | Toggle the sidebar / workspace panel / both |
| Mod+Shift+E / Mod+Shift+G | Show files / changes |
| Mod+Shift+B | New browser tab or workspace preview |
| Mod+Alt+B / Mod+Alt+Shift+F | Task board / search conversations |
| Ctrl+Tab / Ctrl+Shift+Tab | Next / previous tab |
| Ctrl+Shift+PageUp / PageDown | Move the tab left / right |
| Mod+Enter | Send a message |
| Mod+S / Mod+R | Save / refresh |
| Mod+W / Mod+Shift+W | Close tab / window |
| Mod+, / Mod+Q | Settings / quit |

## Build a macOS app

```sh
AITD_BIN=/Applications/Ait.app/Contents/Resources/bin/aitd ./scripts/package-macos.sh
```

The script builds the optimized client, copies the supplied daemon into `Contents/Helpers`, installs the app icon and licenses, and verifies the local signature. It writes the app to `target/release/bundle/osx` and a versioned ZIP to `target/release/bundle`. Omit `AITD_BIN` to make a separate `-client.zip` without a daemon. The unpacked app always reflects the last build. Distribution through Gatekeeper requires separate Developer ID signing and notarization.

## Build on Linux or Windows

### Linux

For local use on Linux x86-64, extract `ait-gpui-0.1.0-linux-x86_64.tar.gz` and run `bin/ait-gpui`. Keep `bin/aitd` beside the client. The included daemon is Ait 0.3.19. Install Git and at least one monospace font on the host. Use the smaller `-client.tar.gz` archive to supply your own daemon or [connect to another host](docs/linux-connect.png).

To build from source, install a C/C++ toolchain, CMake, pkg-config and development headers for ALSA, Wayland, X11/XCB, xkbcommon, FreeType and Fontconfig. Use a desktop with a working graphics driver. Build a Linux package with the following command.

```sh
./scripts/package-linux.sh
```

The `-client.tar.gz` archive in `target/release/bundle` includes the client, a desktop entry, the app icon and licenses. Extract it and run `bin/ait-gpui`. Set `AITD_BIN` when packaging to create a separate archive that includes a Linux daemon of the same architecture. The launcher expects `ait-gpui` on the desktop session’s `PATH`. To package an existing build, pass the path to the Linux executable as the script’s only argument.

If Vulkan leaves a blank window, choose **Start with OpenGL** from the desktop launcher or run `bin/ait-gpui --opengl`. This option uses the Vulkan loader’s driver filter. It was tested on Debian 12 with Mesa llvmpipe. If you have no local daemon, choose **Connect to host** to enter a remote address.

### Windows

The Windows x64 ZIP contains an **experimental, unsigned client**. Extract the folder and start `ait-gpui.exe`. Connect to an existing host. The version and connection checks passed under Wine with a test-only ICU runtime. Wine could not open the GPUI window. The GUI still needs verification on a Windows desktop. See the [Windows test details](docs/verification.md#windows-runtime).

To build on Windows, use Rust MSVC, the Visual Studio C++ build tools and a Windows SDK with `rc.exe` and `fxc.exe`. Run the following script in an x64 Developer PowerShell. It builds the executable with its icon and version information and writes a portable ZIP under `target\release\bundle`.

```powershell
.\scripts\package-windows.ps1
```

For development, use `cargo run --locked`. GPUI compiles Direct3D shaders during the build. Set `GPUI_FXC_PATH` if the SDK compiler is outside its usual location. Cross-builds require `GPUI_SHADERS_DIR` containing the 16 compiled shader objects for the exact version of `gpui-pre-d3d11` in the lockfile. A successful cross-target debug check alone does not generate those objects.

## Verification

See the [verification notes](docs/verification.md) for the tested environments, the local helper and the limits of the offline fixtures.

```sh
cargo fmt --all -- --check
cargo clippy --locked --all-targets --all-features -- -D warnings
cargo test --locked
```

The additional tests use temporary loopback ports. The native window test briefly opens two windows and starts a separate process to check daemon discovery. Use a compatible trusted `aitd` binary and Ait’s offline Codex fixture for the full suite.

```sh
export AITD_BIN=/Applications/Ait.app/Contents/Resources/bin/aitd
export AIT_TEST_CODEX="$PWD/../ait/crates/provider/codex/tests/fixtures/codex_app_server.py"
export AIT_TEST_CLAUDE="$PWD/../ait/crates/provider/claude/tests/fixtures/claude_code.py"

cargo test --locked online_loopback -- --ignored
cargo test --locked real_daemon -- --ignored
cargo run --locked --features ui-smoke -- --window-smoke
AIT_SCREENSHOTS_DIR="$PWD/target/ui-smoke" \
  cargo run --locked --features ui-smoke -- --ui-smoke
AIT_TEST_PTY_STARTUP_ONLY=1 cargo run --locked --features ui-smoke -- --ui-smoke
AIT_TEST_MODEL_CONNECTIONS_ONLY=1 cargo run --locked --features ui-smoke -- --ui-smoke
```

The screenshots above come from the GPUI test renderer with disposable Ait data. The browser callback and Hub tests run against a local simulated account service. They require no live account. The test host uses offline provider fixtures, a local Git repository for clone tests, dummy credentials and synthetic microphone and speaker data. A temporary `gh` fixture produces issue, review and check data and records merge requests locally. The tests also check cancellation and a head revision change during confirmation. Set `AIT_TEST_HOST_PROMPT=1` when running `real_daemon` against a host containing #1055 to assert delivery of both host and agent instructions. Set `AIT_TEST_RESIZE_TAIL=1` on a host with the terminal shrink fix to check the visible PTY prompt after a 30-to-8-row resize. The Claude fixture enables the full voice round trip in the interface test.

### Code layout

| Path | Responsibility |
| --- | --- |
| `src/host` and `src/host.rs` | Host selection, daemon discovery, process ownership and SSH |
| `src/transport` | Ait single-connection v1, request routing, file chunks and PTY frames |
| `src/online` | Browser sign-in, machine authorization and account Hub sessions |
| `src/speech` and `src/speech.rs` | Audio device streams, conversion and playback acknowledgments |
| `src/model` | Directory projections, board state, timelines, configuration and preferences |
| `src/ui` | GPUI window state, actions, views, terminal and editor |
| `src/model/language.rs`, `src/ui/language.rs` and `assets/interface.tsv` | Locale selection and translations of desktop controls |
| `src/fixture.rs` and `src/ui/smoke.rs` | Opt-in integration and window tests |

## Scope

Developed on Apple Silicon macOS. The current integration suite passed against the Ait 0.3.19 helper and a local build of `d72e44d5d` with the terminal shrink fix. Earlier runs covered Ait 0.3.16 and upstream `c13d30630`. Running a newer packaged helper does not upgrade an already running host.

Both x86-64 Linux packages ran on an emulated Debian 12 desktop with X11 and OpenGL. The highest glibc symbol version referenced by the client is 2.35. See the [workspace](docs/linux-workspace.png) and [terminal](docs/linux-terminal.png) screenshots. Physical Linux GPUs and Wayland remain untested. The Windows x64 package was cross-compiled on macOS. The native MSVC build, PowerShell packaging and a real Windows desktop still need testing.

The tests use a simulated Online service, offline provider fixtures and synthetic audio. SSH was tested with an isolated loopback server. External SSH hosts, hosted accounts, physical audio hardware and external messaging services require separate testing.

This version omits remote desktop control, interactive remote web apps, browser automation, provider-specific WebRTC voice, the WidgetKit extension and automatic app updates.

The Ait brand assets, many of the interface translations and the source license come from the original Ait project. Equations use `latex-rust` and STIX Two Math. See the [source license](LICENSE), [Lucide icon license](assets/LICENSE-LUCIDE) and [STIX font license](assets/LICENSE-STIX).
