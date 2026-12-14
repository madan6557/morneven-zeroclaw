//! Optional transport for the local Morneven agent runner.

pub fn enabled() -> bool {
    cfg!(unix) && std::env::var_os("MORNEVEN_AGENT_SOCKET").is_some()
}

#[cfg(unix)]
pub async fn request(input: ::serde_json::Value, timeout_secs: u64) -> anyhow::Result<String> {
    use std::time::Duration;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::UnixStream;

    let endpoint = std::env::var_os("MORNEVEN_AGENT_SOCKET")
        .ok_or_else(|| anyhow::anyhow!("Morneven agent runner is disabled"))?;
    tokio::time::timeout(Duration::from_secs(timeout_secs), async {
        let mut stream = UnixStream::connect(std::path::PathBuf::from(endpoint)).await?;
        let wire = ::serde_json::to_vec(&input)?;
        anyhow::ensure!(wire.len() < 65_536, "Morneven agent request is too large");
        stream.write_all(&wire).await?;
        stream.shutdown().await?;
        let mut output = Vec::new();
        stream.take(131_072).read_to_end(&mut output).await?;
        let response: ::serde_json::Value = ::serde_json::from_slice(&output)?;
        response["text"]
            .as_str()
            .filter(|text| !text.trim().is_empty())
            .map(str::to_owned)
            .ok_or_else(|| anyhow::anyhow!("Morneven agent runner did not return a response"))
    })
    .await?
}

#[cfg(not(unix))]
pub async fn request(_input: ::serde_json::Value, _timeout_secs: u64) -> anyhow::Result<String> {
    anyhow::bail!("Morneven agent runner requires a Unix socket")
}
