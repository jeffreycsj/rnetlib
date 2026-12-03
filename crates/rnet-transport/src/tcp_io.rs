//! Cancellable, bounded TCP writes. A timed-out partial record cannot be retried;
//! callers must tear down the stream and its Noise state on any write error.
use crate::state::Shared;
use rnet_core::{ErrorCode, Handle, Result, RnetError};
use std::future::Future;
use std::ops::{Deref, DerefMut};
use std::sync::Arc;
use std::time::Duration;
use tokio::net::TcpStream;
use tokio::sync::Notify;

pub(crate) async fn bounded_write<T>(
    operation: impl Future<Output = Result<T>>,
    timeout: Duration,
    closed: &Notify,
) -> Result<T> {
    tokio::select! {
        biased;
        _ = closed.notified() => Err(RnetError::new(ErrorCode::Cancelled, "TCP session closed during write")),
        result = tokio::time::timeout(timeout, operation) => result
            .map_err(|_| RnetError::new(ErrorCode::Timeout, "TCP record write deadline expired"))?,
    }
}

/// Keep write and close policy with the socket, including handshake/control replies.
pub(crate) struct TcpIo {
    pub(crate) socket: TcpStream,
    pub(crate) closed: Arc<Notify>,
    pub(crate) write_timeout: Duration,
}

impl TcpIo {
    pub(crate) fn new(socket: TcpStream, shared: &Shared, session: Handle) -> Result<Self> {
        let closed = shared
            .sessions
            .lock()
            .expect("session table poisoned")
            .get(session)
            .ok_or_else(|| RnetError::new(ErrorCode::Cancelled, "TCP session already closed"))?
            .closed
            .clone();
        Ok(Self {
            socket,
            closed,
            write_timeout: shared.config.tcp_write_timeout,
        })
    }
}
impl Deref for TcpIo {
    type Target = TcpStream;
    fn deref(&self) -> &Self::Target {
        &self.socket
    }
}
impl DerefMut for TcpIo {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.socket
    }
}

#[cfg(test)]
mod tests {
    use super::bounded_write;
    use rnet_core::{ErrorCode, Result};
    use std::time::Duration;
    use tokio::io::AsyncWriteExt;
    use tokio::sync::Notify;

    #[tokio::test]
    async fn blocked_partial_record_has_a_fixed_deadline() {
        let (mut writer, _reader) = tokio::io::duplex(8);
        let closed = Notify::new();
        let result = tokio::time::timeout(
            Duration::from_millis(300),
            bounded_write(
                async {
                    writer.write_all(&[0; 1024]).await?;
                    Ok(())
                },
                Duration::from_millis(20),
                &closed,
            ),
        )
        .await;
        assert_eq!(
            result
                .expect("blocked record outlived write deadline")
                .unwrap_err()
                .code(),
            ErrorCode::Timeout
        );
    }

    #[tokio::test]
    async fn close_cancels_blocked_write_even_before_it_starts() {
        for preclosed in [false, true] {
            let closed = Notify::new();
            if preclosed {
                closed.notify_one();
            }
            let operation = bounded_write(
                std::future::pending::<Result<()>>(),
                Duration::from_secs(30),
                &closed,
            );
            let (result, _) = tokio::join!(
                tokio::time::timeout(Duration::from_millis(300), operation),
                async {
                    if !preclosed {
                        tokio::task::yield_now().await;
                        closed.notify_one();
                    }
                }
            );
            assert_eq!(
                result
                    .expect("close did not cancel write")
                    .unwrap_err()
                    .code(),
                ErrorCode::Cancelled
            );
        }
    }
}
