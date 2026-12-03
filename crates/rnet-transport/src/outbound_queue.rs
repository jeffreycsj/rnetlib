//! Independent bounded lanes for internal controls and application sends.
use crate::state::{Outbound, OutboundKind};
use std::net::SocketAddr;
use tokio::sync::mpsc;

pub(crate) const CONTROL_SLOTS: usize = 64;
pub(crate) const CONTROL_BURST: u8 = 8;
pub(crate) const CONTROL_RUNTIME_BYTES: usize = 64 * 1024;
pub(crate) const CONTROL_SESSION_BYTES: usize = 4 * 1024;

pub(crate) trait Item {
    fn is_control(&self) -> bool;
}
impl Item for Outbound {
    fn is_control(&self) -> bool {
        self.kind == OutboundKind::GameControl
    }
}
impl Item for (SocketAddr, Outbound) {
    fn is_control(&self) -> bool {
        self.1.is_control()
    }
}

pub(crate) struct Sender<T> {
    data: mpsc::Sender<T>,
    control: mpsc::Sender<T>,
}
pub(crate) struct Receiver<T> {
    data: mpsc::Receiver<T>,
    control: mpsc::Receiver<T>,
    burst: u8,
}
impl<T> Clone for Sender<T> {
    fn clone(&self) -> Self {
        Self {
            data: self.data.clone(),
            control: self.control.clone(),
        }
    }
}
pub(crate) fn channel<T: Item>(capacity: usize) -> (Sender<T>, Receiver<T>) {
    let (data, data_rx) = mpsc::channel(capacity);
    let (control, control_rx) = mpsc::channel(CONTROL_SLOTS);
    (
        Sender { data, control },
        Receiver {
            data: data_rx,
            control: control_rx,
            burst: 0,
        },
    )
}
impl<T: Item> Sender<T> {
    pub(crate) fn try_send(&self, item: T) -> Result<(), mpsc::error::TrySendError<T>> {
        if item.is_control() {
            self.control.try_send(item)
        } else {
            self.data.try_send(item)
        }
    }
    pub(crate) fn capacity(&self) -> usize {
        self.data.capacity()
    }
    pub(crate) fn is_closed(&self) -> bool {
        self.data.is_closed()
    }
}
impl<T: Item> Receiver<T> {
    pub(crate) async fn recv(&mut self) -> Option<T> {
        self.recv_with_limits(true, true).await
    }
    /// Disabling data pickup cannot block the independent control lane behind a slow peer.
    /// Both lanes preserve FIFO; when both are ready, at most eight controls bypass data.
    pub(crate) async fn recv_with_limits(&mut self, data: bool, control: bool) -> Option<T> {
        let result = if self.burst < CONTROL_BURST {
            tokio::select! { biased;
                Some(item) = self.control.recv(), if control => Some(item),
                Some(item) = self.data.recv(), if data => Some(item),
                else => None,
            }
        } else {
            tokio::select! { biased;
                Some(item) = self.data.recv(), if data => Some(item),
                Some(item) = self.control.recv(), if control => Some(item),
                else => None,
            }
        };
        if let Some(item) = result.as_ref() {
            self.record(item);
        }
        result
    }
    fn record(&mut self, item: &T) {
        self.burst = if item.is_control() {
            self.burst.saturating_add(1).min(CONTROL_BURST)
        } else {
            0
        };
    }
    #[cfg(test)]
    pub(crate) fn try_recv(&mut self) -> Result<T, mpsc::error::TryRecvError> {
        let result = if self.burst < CONTROL_BURST {
            self.control.try_recv().or_else(|_| self.data.try_recv())
        } else {
            self.data.try_recv().or_else(|_| self.control.try_recv())
        };
        if let Ok(item) = result.as_ref() {
            self.record(item);
        }
        result
    }
}
