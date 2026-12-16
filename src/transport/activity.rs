//! Check the owned host directly. A window can be looking at a remote
//! host, and its directory may not include every terminal or workspace.
use super::*;

pub async fn busy(endpoint: Endpoint) -> Result<bool> {
    timeout(Duration::from_secs(3), check(endpoint))
        .await
        .context("The daemon did not report activity in time.")?
}

async fn check(endpoint: Endpoint) -> Result<bool> {
    let (mut client, events) = Client::start(
        &Handle::current(),
        LocalDaemon::default(),
        Target::Direct(endpoint),
    );
    let terminal_host = match events.recv().await? {
        Event::Connected(server) => server.features.contains("terminal-host-v1"),
        _ => bail!("Could not reach the local daemon."),
    };
    let agents = client.request(
        "agent.list",
        json!({
            "scope":"active",
            "filter":{"statuses":["running","initializing"]},
            "page":{"limit":1}
        }),
    )?;
    loop {
        match events.recv().await? {
            Event::Response(id, response) => {
                let response = response.map_err(anyhow::Error::msg)?;
                ensure!(response["error"].is_null(), "Host activity is unavailable.");
                if id == agents {
                    if !response["entries"]
                        .as_array()
                        .context("Missing agent list")?
                        .is_empty()
                    {
                        return Ok(true);
                    }
                    // With an independent terminal host, PTYs survive daemon exits.
                    if terminal_host {
                        return Ok(false);
                    }
                    client.request("terminal.list", json!({}))?;
                } else {
                    let terminals = response["terminals"]
                        .as_array()
                        .context("Missing terminal list")?;
                    return Ok(terminals
                        .iter()
                        .any(|t| t["activity"]["state"] == "working"));
                }
            }
            Event::Disconnected(error) => bail!(error),
            _ => {}
        }
    }
}
