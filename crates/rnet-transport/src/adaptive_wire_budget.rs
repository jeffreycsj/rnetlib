//! Queue admission and accounting for KCP records. Called only by the endpoint owner task.
use super::DatagramWire;
use crate::kcp::KcpEngine;
use rnet_core::{ErrorCode, Result, RnetError, Transport};
use std::net::SocketAddr;

impl DatagramWire {
    pub(crate) fn check_send_capacity(
        &mut self,
        peer: SocketAddr,
        bytes: usize,
        control: bool,
    ) -> Result<()> {
        if self.kind != Transport::Kcp {
            return Ok(());
        }
        let runtime_limit = if control {
            self.max_runtime_queued_bytes
        } else {
            self.max_runtime_queued_bytes
                .saturating_sub((self.max_runtime_queued_bytes / 16).min(64 * 1024))
        };
        let session_limit = if control {
            self.max_session_queued_bytes
        } else {
            self.max_session_queued_bytes
                .saturating_sub((self.max_session_queued_bytes / 16).min(4 * 1024))
        };
        let total = self.kcp_queued_bytes;
        let engine = self.engine(peer)?;
        let added = engine.queued_bytes_for(bytes);
        if total.saturating_add(added) > runtime_limit
            || engine.queued_bytes().saturating_add(added) > session_limit
        {
            return Err(RnetError::new(
                ErrorCode::WouldBlock,
                "KCP unacknowledged-byte budget is full",
            ));
        }
        Ok(())
    }

    pub(super) fn queue_kcp(
        &mut self,
        peer: SocketAddr,
        bytes: &[u8],
        control: bool,
    ) -> Result<()> {
        self.check_send_capacity(peer, bytes.len(), control)?;
        let engine = self.engine(peer)?;
        let before = engine.queued_bytes();
        let result = engine.send(bytes);
        let after = engine.queued_bytes();
        self.reconcile_kcp_bytes(before, after);
        result
    }

    pub(super) fn reconcile_kcp_bytes(&mut self, before: usize, after: usize) {
        self.kcp_queued_bytes = self
            .kcp_queued_bytes
            .saturating_sub(before)
            .saturating_add(after);
    }
}
