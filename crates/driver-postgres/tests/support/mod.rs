//! Shared by the live tests and the benchmarks: a TCP proxy that adds
//! round-trip time.
//!
//! It holds every chunk of bytes for half the round-trip time in each
//! direction before passing it on. Chunks are delayed, not serialised, so
//! bandwidth is not limited: this models distance, not a slow link.

use std::time::Duration;

async fn delayed_pipe(
    mut from: tokio::net::tcp::OwnedReadHalf,
    mut to: tokio::net::tcp::OwnedWriteHalf,
    one_way: Duration,
) {
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<(tokio::time::Instant, Vec<u8>)>();
    let writer = tokio::spawn(async move {
        while let Some((at, bytes)) = rx.recv().await {
            // tokio's timer has 1 ms resolution; at 0 ms skip it, so the
            // baseline is the proxy hop alone.
            if !one_way.is_zero() {
                tokio::time::sleep_until(at + one_way).await;
            }
            if to.write_all(&bytes).await.is_err() {
                break;
            }
        }
        let _ = to.shutdown().await;
    });
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        match from.read(&mut buf).await {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                if tx
                    .send((tokio::time::Instant::now(), buf[..n].to_vec()))
                    .is_err()
                {
                    break;
                }
            }
        }
    }
    drop(tx);
    let _ = writer.await;
}

/// Starts a proxy to `host:port` that adds `rtt` of round-trip time and
/// returns its local port. It runs until the test's runtime shuts down.
pub async fn latency_proxy(host: String, port: u16, rtt: Duration) -> u16 {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let local = listener.local_addr().unwrap().port();
    let one_way = rtt / 2;
    tokio::spawn(async move {
        while let Ok((client, _)) = listener.accept().await {
            let server = tokio::net::TcpStream::connect((host.as_str(), port))
                .await
                .unwrap();
            client.set_nodelay(true).unwrap();
            server.set_nodelay(true).unwrap();
            let (cr, cw) = client.into_split();
            let (sr, sw) = server.into_split();
            tokio::spawn(delayed_pipe(cr, sw, one_way));
            tokio::spawn(delayed_pipe(sr, cw, one_way));
        }
    });
    local
}
