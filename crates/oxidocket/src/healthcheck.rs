// SPDX-License-Identifier: MPL-2.0

//! `oxidocket healthcheck`: a tiny HTTP client for the container
//! `HEALTHCHECK`, so the runtime image needs no curl or wget.

use std::{net::SocketAddr, time::Duration};

use anyhow::{Context, bail};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

const TIMEOUT: Duration = Duration::from_secs(3);

/// `GET /healthz` on the given listen address (a wildcard bind address is
/// probed over loopback). Succeeds only on HTTP 200.
pub async fn probe(listen: SocketAddr) -> anyhow::Result<()> {
    let mut addr = listen;
    if addr.ip().is_unspecified() {
        addr.set_ip(if addr.is_ipv4() {
            std::net::Ipv4Addr::LOCALHOST.into()
        } else {
            std::net::Ipv6Addr::LOCALHOST.into()
        });
    }
    let status_line = tokio::time::timeout(TIMEOUT, async {
        let mut stream = tokio::net::TcpStream::connect(addr).await?;
        stream
            .write_all(b"GET /healthz HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
            .await?;
        let mut buf = [0u8; 64];
        let n = stream.read(&mut buf).await?;
        anyhow::Ok(String::from_utf8_lossy(&buf[..n]).into_owned())
    })
    .await
    .context("healthcheck timed out")?
    .with_context(|| format!("connecting to {addr}"))?;

    let status = status_line.split_whitespace().nth(1).unwrap_or_default();
    if status != "200" {
        bail!("unhealthy: /healthz returned {status:?}");
    }
    Ok(())
}
