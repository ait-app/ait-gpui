//! Ait Desktop. The only runtime peer is an Ait v1 daemon.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]
#[cfg(all(unix, any(test, feature = "ui-smoke")))]
mod fixture;
mod graphics;
mod host;
mod launch;
mod model;
mod online;
mod speech;
mod transport;
mod ui;

use anyhow::Result;

fn main() -> Result<()> {
    let Some(launch) = launch::Launch::parse(std::env::args_os().skip(1), launch::local_folders())?
    else {
        return Ok(());
    };
    #[cfg(all(unix, feature = "ui-smoke"))]
    if launch.native && std::env::var_os("AIT_GPUI_TEST_CHILD").is_none() {
        return ui::smoke::native();
    }
    #[cfg(target_os = "linux")]
    if launch.opengl && !launch.check {
        graphics::prefer_opengl()?;
    }
    graphics::init();
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(3)
        .enable_all()
        .build()?;
    if launch.smoke {
        #[cfg(all(unix, feature = "ui-smoke"))]
        return ui::smoke::verify(&runtime);
        #[cfg(not(all(unix, feature = "ui-smoke")))]
        anyhow::bail!("--ui-smoke requires the ui-smoke feature on a Unix system.");
    }
    let daemon = host::LocalDaemon::default();
    let result = if launch.check {
        daemon.configure(model::Preferences::load().listen);
        runtime.block_on(check(daemon.clone()))
    } else {
        ui::run(
            runtime.handle().clone(),
            daemon.clone(),
            launch.destinations,
        );
        Ok(())
    };
    runtime.block_on(daemon.shutdown());
    result
}

/// Read-only connection diagnostic. Never print tokens, paths or directory entries.
async fn check(daemon: host::LocalDaemon) -> Result<()> {
    use transport::Event;
    let (mut client, events) = transport::Client::start(
        &tokio::runtime::Handle::current(),
        daemon,
        host::Target::startup(),
    );
    let mut dir = model::Directory::default();
    let mut waiting = std::collections::HashMap::new();
    loop {
        match events.recv().await? {
            Event::Connected(server) => {
                println!("Connected to Ait {} at {}", server.version, server.address);
                for (name, params) in [
                    ("project.list", serde_json::json!({"sync":{}})),
                    ("workspace.list", serde_json::json!({"sync":{}})),
                    (
                        "agent.list",
                        serde_json::json!({"scope":"active","includeObserved":true,"sync":{}}),
                    ),
                ] {
                    waiting.insert(client.request(name, params)?, name);
                }
            }
            Event::Response(id, response) => {
                let Some(name) = waiting.remove(&id) else {
                    continue;
                };
                let payload = response.map_err(anyhow::Error::msg)?;
                let count = match name {
                    "project.list" => {
                        dir.projects.sync(&payload)?;
                        dir.projects.rows.len()
                    }
                    "workspace.list" => {
                        dir.workspaces.sync(&payload)?;
                        dir.workspaces.rows.len()
                    }
                    "agent.list" => {
                        dir.agents.sync(&payload)?;
                        dir.agents.rows.len()
                    }
                    _ => continue,
                };
                println!("{name} returned {count} entries");
                if waiting.is_empty() {
                    return Ok(());
                }
            }
            Event::Disconnected(message) => anyhow::bail!(message),
            _ => {}
        }
    }
}
