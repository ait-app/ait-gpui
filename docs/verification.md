# Ait GPUI 0.1.0 verification

The development build runs on Apple Silicon macOS. The source distribution has one Cargo package and one binary target. Its dependencies resolve through the registry with the versions in `Cargo.lock`. The daemon, when present in the app bundle, is an independently built Ait executable. The [build and test guide](../README.md#verification) lists the commands and fixture paths.

## What was exercised

| Check | Coverage |
| --- | --- |
| Formatting, Clippy and unit tests | 162 unit tests passed with both default and all features on Rust 1.100.0. Clippy checked all targets and features on macOS with warnings denied. Tests cover configured hosts, protocol parsing, layout, nine languages, drafts, permissions, directory and timeline updates, font selection, equations, file handling, audio and terminal processing. |
| Daemon integration | The bundled Ait 0.3.19 daemon and a test build of `d72e44d5d` with the terminal shrink change both passed. The test used a disposable project, home and Ait data directory, offline CLI peers and a real shell. Earlier runs covered the installed 0.3.16 daemon and upstream `c13d30630`. |
| Remote workspace preview | Verified DNS on the daemon, host identity rejection, a 230 KB HTTP response, explicit redirects, cancellation and page navigation using a private loopback origin. The client never opens the destination directly. |
| Account integration | PKCE redirect, host selection, sharing, machine authorization, Hub sessions, reconnect and download flow using loopback services |
| SSH | In an isolated Debian guest, OpenSSH refused an unknown host key. After registration of the temporary key, `--check` reached a WebSocket fixture and the real 0.3.19 daemon through a Dropbear loopback server. With `AIT_GPUI_URL` set to an SSH address, the GUI opened Settings, loaded the remote AIT Agent model list and displayed [all eight provider choices](linux-ssh.png). Quitting closed OpenSSH and left the daemon running. No SSH keys or configuration from the Mac were used. |
| GPUI walkthrough | 499 checkpoints with 0.3.19 and 473 with the older test build. A previous version passed 446 checks on 0.3.16. The walkthrough exercises language changes, keyboard navigation, long conversations, permission prompts, [light](equations.png) and [dark](equations-dark.png) math rendering, session import and restoration, file and Git workflows, terminal splits, bot settings, account limits and a simulated voice call. |
| AIT Agent | A separate 59-check walkthrough selected a connection and a model, used read-only mode and received a [streamed response](ait-agent.png) from a local OpenAI Chat Completions fixture through 0.3.19. Tested discovery, key masking, test before save, manual model selection, credential replacement and removal. Validation tests cover all eight API types. Other cloud APIs were not called. |
| Workspace controls | Checked [isolation and sharing](workspace-settings.png), bot pause and resume, changing agent management scope, warnings for broader access and scripts, and rejecting a stale edit. The older host exercised the behavior without per-bot agent scope. |
| Messaging setup | Tested masked fields, QR rendering, stale replies, timeout, cancellation, denial, success and exclusion from preferences with a synthetic Telegram reply. Each daemon handled cancellation for unknown Telegram, Photon, WeChat, QQ and Feishu IDs. No real channel was set up. |
| Webhooks and GitHub Apps | Both isolated hosts reported the missing Online service without creating a channel. The walkthrough also used a synthetic receipt and a dummy PEM to check one-time copy, stale replies, form focus, project and sender selection, confirmation, cancellation and exclusion from preferences. Unit tests cover rotation, validation, host references, stale settings and matching channel identities. |
| Native windows | Actual macOS windows, local folder launch, menu bar behavior, private WebKit navigation to a loopback page, local daemon discovery, restart, reconnect, saved bounds and shutdown |
| Shell startup | A separate test ran `stty size` as the first command on each PTY. The main pane started at 44 × 24, the lower split at 44 × 10 and the right split at 46 × 35. Each matched the displayed grid. The regular walkthrough also tests resize after startup, terminal search, mouse reporting, split focus and retained tabs. |
| macOS release | Extracted the ZIP, verified metadata and the app and helper signatures, and compared both executables to the packaged files. The app started the 0.3.19 helper in an empty profile and discovered the existing Ait installation in read-only mode. An earlier build opened an isolated Git project and its README through the packaged file picker and released the owned daemon lock on quit. |
| Linux x86-64 | Passed cross-target Clippy and linked the optimized client against a Debian 12 sysroot. Compared the archived files with the originals. Ran the extracted executable under QEMU with a Debian kernel, no network interface except loopback and no shared drives. Checked version, help and a three-request `--check` against a WebSocket fixture in the guest. |
| Windows x86-64 | Cross-compiled for `x86_64-pc-windows-gnu` on macOS with MinGW libraries and Rust’s linker. Passed cross-target Clippy. Compiled GPUI’s 16 Direct3D shaders with the Windows SDK’s `fxc.exe` under Wine, verified each shader’s digest and format, then checked the extracted PE file for the complete shader set, GUI subsystem, version, DPI manifest and seven icon sizes. |

The packaging scripts produced separate full and client-only archives on macOS and Linux. Rebuilding one preserved the other. Both macOS archives passed signature and version checks. Their executable bytes matched up to the bundle-specific code signatures. Both Linux archives contained the expected files, permissions and binary contents. The client-only archives omitted the daemon. The extracted macOS app rejected a missing token, an invalid SSH port and a non-UTF-8 address without creating any local daemon state.

The Linux GUI tests used Xvfb, JWM and Mesa llvmpipe. Software Vulkan produced a blank window in this environment. With `--opengl`, the client-only build displayed [the welcome screen](linux-startup.png) and [the connection form](linux-connect.png). The full package started its own daemon, opened a [Git repository with uncommitted changes](linux-workspace.png), handled resize and keyboard input and ran a command in a [real terminal](linux-terminal.png). A second process found the active host. Quitting released it. A child process also received the original graphics environment.

The native WebKit proxy experiment on this Mac routed a named test host through its authenticated proxy but bypassed the proxy for a numeric loopback address. The shipping reader uses the daemon tunnel directly and renders static responses in GPUI. It never hands a remote address to WebKit. Interactive WebKit tabs are local only.

The two opt-in tests, `real_daemon` and `online_loopback`, were run separately from the unit tests. The integration tests use two different provider account labels to ensure a session’s limits stay separate from the host account. The fake GitHub CLI supplies repository data and records the arguments of merge actions in a temporary directory. A changed pull request head invalidates a pending confirmation. Actual repository rules and simultaneous changes between the final status lookup and the host operation remain under the forge’s control.

### Windows runtime

The extracted x64 executable passed `--version` and `--check` under Wine 11 in an isolated, emulated Debian guest. The loopback WebSocket fixture received exactly three directory requests. The diagnostic returned the expected counts of one project, two workspaces and three agents. The guest supplied Microsoft ICU 72 with an export alias for the Windows ICU entry point. These test dependencies are outside the ZIP.

GPUI initialized a Direct3D 11.1 device. Wine’s DirectWrite implementation lacked the font matching operation GPUI requested. A second test used Microsoft DWriteCore, registered DejaVu fonts and disabled Direct Composition. This got past font loading, but Wine returned `E_NOTIMPL` (`0x80004001`) when GPUI initialized Direct Manipulation. No application window opened. Native Windows, the MSVC build and the PowerShell packaging script remain unverified.

## Ait daemon and upstream fixes

The macOS app includes the Ait 0.3.19 daemon copied from the installed Ait application, with a new ad-hoc signature for this bundle. The full Linux archive includes `aitd` from the [Ait 0.3.19 release](https://github.com/ait-app/ait/releases/tag/v0.3.19). The download matched the release SHA-256 digest `4cab82ccf29d0f3bd84cfe31dc42ab4f9d865019e80b2d55c70145a336260806`. The older daemon build used for compatibility testing included the terminal change before its upstream merge. The archived patch for `d72e44d5d` is unnecessary for 0.3.19.

| Ait change | Result |
| --- | --- |
| [Resize frames for observing terminals](https://github.com/ait-app/ait/pull/1054) | Merged in Ait’s shared client. The GPUI terminal decodes resize frames directly. |
| [Host instructions at provider launch](https://github.com/ait-app/ait/pull/1055) | Merged in Ait. The integration test observes the saved host text and the agent’s own instructions exactly once at launch. Providers must support the option. An existing session keeps its launch settings. |
| [Keep the live cursor row on terminal shrink](https://github.com/ait-app/ait/pull/1059) | Merged as `2672581a3`. The terminal code matched the locally tested change. 128 Ait terminal tests passed and one Fish 4 test was skipped. The GPUI integration test verified that the 0.3.19 helper keeps the recent prompt visible after reducing a 30-row terminal to 8 rows. The original 0.3.16 daemon lost it. |

The app reuses an existing local process when available. Packaging leaves installed daemons unchanged. Passing a different `AITD_BIN` to either Unix packaging script bundles that daemon and its behavior.

## Test boundaries

No real hosted account, paid provider turn, external SSH host, physical microphone or speaker, or external messaging channel was needed for the GPUI tests. Credential-store tests used an in-memory substitute. The macOS build has an ad-hoc signature. There are no distribution credentials or account tokens in the source or the bundle. See [scope](../README.md#scope) for remaining platform and feature gaps.
