use anyhow::{Context, anyhow};
use google_cloud_secretmanager_v1::client::SecretManagerService;
use tracing::{debug, info};

/// Access Google Cloud Secret.
pub async fn access_apikey(client: SecretManagerService, name: &str) -> anyhow::Result<String> {
    debug!("Collecting secret from {name}");

    let request_result = client
        .access_secret_version()
        .set_name(name)
        .send()
        .await
        .context("Failed to request secret version")?;
    let payload = request_result
        .payload
        .ok_or_else(|| anyhow!("no data found in secret {name}"))?;
    let secret_text = String::from_utf8(payload.data.to_vec())
        .context("failed to convert secret payload into utf8 string")?;

    info!("Collected secret from {name}");

    Ok(secret_text)
}
