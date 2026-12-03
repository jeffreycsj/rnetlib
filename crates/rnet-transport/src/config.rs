use rnet_core::ErrorCode;
use rnet_core::Result;
use rnet_core::RnetError;
use rnet_core::Transport;
use rnet_security::Keypair;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Runtime-wide policy for capabilities that weaken transport security.
/// Compatibility presets are deliberately not part of the current API.
///
/// ```compile_fail,E0599
/// let _ = rnet_transport::SecurityPolicy::compatibility();
/// ```
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SecurityPolicy {
    /// Allows local server sessions to select business records without confidentiality or
    /// integrity after authenticated setup. Clients follow the authenticated server's mode;
    /// this is not a client-side minimum encryption requirement.
    pub allow_plaintext_business_data: bool,
    /// Server-led rekey time threshold, measured from tracker creation/last rekey request;
    /// `None` disables this trigger. Automatic requests run only in stable encrypted mode.
    /// A configured duration must be positive and form a valid monotonic deadline.
    pub rekey_after: Option<Duration>,
    /// Outgoing encrypted frame/control-byte threshold for server-led rekey; `None` disables
    /// this trigger. Excludes outer encryption overhead and retransmissions. A configured value
    /// must be positive. Either enabled trigger can request a rekey in stable encrypted mode.
    pub rekey_after_bytes: Option<u64>,
}

impl SecurityPolicy {
    /// Disallows server plaintext business mode and requests rekey after one hour or 1 GiB.
    /// This is a secure default policy, not a deployment qualification or delivery guarantee.
    pub const fn production() -> Self {
        Self {
            allow_plaintext_business_data: false,
            rekey_after: Some(Duration::from_secs(60 * 60)),
            rekey_after_bytes: Some(1024 * 1024 * 1024),
        }
    }
}

/// Thread-safe callback used by clients to authenticate a server's static Noise public key.
/// Invoked by I/O workers before sending join credentials; `false` rejects the peer. Calls
/// for different connections may overlap. Keep it fast, nonblocking and non-panicking;
/// perform any trust-store refresh outside the callback. The key is borrowed for the call.
pub type PeerVerifier = Arc<dyn Fn(&[u8; 32]) -> bool + Send + Sync + 'static>;

/// Runtime-wide client identity and server trust policy used by unified connections.
#[derive(Clone)]
pub struct ClientSecurity {
    pub(crate) local_key: Keypair,
    pub(crate) peer_verifier: PeerVerifier,
}

impl std::fmt::Debug for ClientSecurity {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ClientSecurity")
            .field("local_public_key", &self.local_key.public)
            .field("peer_verifier", &"<callback>")
            .finish()
    }
}

impl ClientSecurity {
    /// Creates a client policy that accepts only one exact 32-byte server public key.
    /// Takes ownership of both inputs. A pin of any other length rejects every peer rather
    /// than disabling verification; this constructor does not return a validation error.
    pub fn pinned(local_key: Keypair, expected_server_public: Vec<u8>) -> Self {
        let verifier =
            Arc::new(move |actual: &[u8; 32]| expected_server_public.as_slice() == actual);
        Self {
            local_key,
            peer_verifier: verifier,
        }
    }

    /// Creates a client policy backed by an application trust callback.
    /// The runtime retains both the identity and callback. See [`PeerVerifier`] for threading
    /// and return-value semantics; accepting a key does not authorize a business identity.
    pub fn with_verifier(local_key: Keypair, peer_verifier: PeerVerifier) -> Self {
        Self {
            local_key,
            peer_verifier,
        }
    }
}

/// Immutable runtime limits and socket policy, validated at construction.
///
/// Use [`Self::default`] or [`Self::production`] and override individual fields. Counts and
/// byte limits must be positive; timeout durations must be positive and representable as
/// monotonic deadlines. Queue budgets do not cap total process memory, kernel buffers or
/// all cryptographic/KCP allocations. Modifying the original config cannot retune a runtime.
#[derive(Clone, Debug)]
pub struct RuntimeConfig {
    /// Tokio I/O worker count; default is available CPU parallelism, with a minimum of one.
    pub worker_threads: usize,
    /// Runtime-wide queued event count limit; lifecycle events may evict data/control events.
    pub event_queue_capacity: usize,
    /// Bounded outgoing channel slots: per TCP session, shared per UDP/KCP endpoint.
    /// Internal game controls have an additional independent 64-slot lane.
    pub write_queue_capacity: usize,
    /// Maximum application frame body in bytes, in `1..=u32::MAX`; excludes framing.
    /// Join credentials have the additional 60 KiB ceiling, and UDP must fit one datagram.
    pub max_body_len: usize,
    /// Datagram buffer/MTU ceiling in bytes, from the protocol header length through 65,507.
    /// Wire and encryption overhead reduce usable UDP payload; KCP fragments larger frames.
    /// Values too small for KCP/security overhead may fail later during endpoint setup.
    pub max_datagram_size: usize,
    /// Maximum bytes retained by the application event queue.
    pub max_event_bytes: usize,
    /// Application send-byte ceiling, including worker-held reservations. Internal game controls
    /// may use up to 64 KiB additional runtime headroom; metrics include that headroom usage.
    /// Excludes socket buffers and KCP's separately bounded unacknowledged data.
    pub max_runtime_queued_bytes: usize,
    /// Per-session application send-byte ceiling, at most `max_runtime_queued_bytes`.
    /// Internal game controls may use up to 4 KiB additional headroom within the runtime cap.
    pub max_session_queued_bytes: usize,
    /// Server-side plaintext permission and automatic rekey triggers; clients follow the server.
    pub security_policy: SecurityPolicy,
    /// Maximum number of concurrently open listeners and client endpoints in one runtime.
    pub max_endpoints: usize,
    /// Maximum pending session-route reservations across the runtime. Stateless datagram
    /// preflight/early Noise peer state is separately bounded by endpoint/admission limits.
    pub max_pending_handshakes: usize,
    /// Maximum pending plus established sessions owned by one listener endpoint.
    pub max_sessions_per_endpoint: usize,
    /// Per-listener active admission cap for one IPv4 address or IPv6 prefix across its
    /// selected transport. UDP/KCP acquire source permits after address-cookie validation.
    pub max_sessions_per_ip: usize,
    /// Per-listener source token refill rate in new admissions/second, for TCP/UDP/KCP.
    pub handshake_rate_per_ip: u32,
    /// Per-listener source token-bucket capacity (initial and maximum handshake burst).
    pub handshake_burst_per_ip: u32,
    /// Prefix width in `0..=128` for IPv6 source admission; IPv4 is accounted per address.
    pub ipv6_admission_prefix_bits: u8,
    /// Timeout used for transport handshake/auth phases and server security transitions.
    /// Some phases receive separate deadlines; this is not a hard total connection deadline.
    pub handshake_timeout: Duration,
    /// TCP attempt cap and total caller-resolved connection budget; also bounds datagram
    /// address fallback. Does not include subsequent game version negotiation.
    pub connect_timeout: Duration,
    /// Total deadline for one host-name resolution operation.
    pub dns_timeout: Duration,
    /// Disables Nagle's algorithm for latency-sensitive TCP messages.
    pub tcp_nodelay: bool,
    /// Maximum elapsed time for one complete TCP record write, including handshake/control
    /// traffic. Partial progress does not extend it; expiry closes the stream, never retries
    /// a partial record. Positive, default 5 seconds. Local close cancels independently.
    pub tcp_write_timeout: Duration,
    /// Established TCP inactivity limit, refreshed by a complete accepted record or completed
    /// business/control write. Partial reads do not refresh it. Positive, default 120 seconds;
    /// this is resource reclamation, not a substitute for authenticated game heartbeats.
    pub tcp_idle_timeout: Duration,
    /// Requested kernel TCP send-buffer size; `None` preserves the operating-system default.
    pub tcp_send_buffer_bytes: Option<usize>,
    /// Requested kernel TCP receive-buffer size; `None` preserves the operating-system default.
    pub tcp_recv_buffer_bytes: Option<usize>,
    /// Idle reclamation interval for established UDP/KCP peers, refreshed by accepted receive
    /// or successful outgoing wire activity; not an unresponsive-peer heartbeat timeout.
    pub datagram_idle_timeout: Duration,
}

impl Default for RuntimeConfig {
    fn default() -> Self {
        Self {
            worker_threads: std::thread::available_parallelism()
                .map(usize::from)
                .unwrap_or(1),
            event_queue_capacity: 4096,
            write_queue_capacity: 256,
            max_body_len: 1024 * 1024,
            max_datagram_size: 1200,
            max_event_bytes: 64 * 1024 * 1024,
            max_runtime_queued_bytes: 256 * 1024 * 1024,
            max_session_queued_bytes: 4 * 1024 * 1024,
            security_policy: SecurityPolicy::production(),
            max_endpoints: 1024,
            max_pending_handshakes: 16_384,
            max_sessions_per_endpoint: 16_384,
            max_sessions_per_ip: 256,
            handshake_rate_per_ip: 100,
            handshake_burst_per_ip: 200,
            ipv6_admission_prefix_bits: 64,
            handshake_timeout: Duration::from_secs(5),
            connect_timeout: Duration::from_secs(5),
            dns_timeout: Duration::from_secs(5),
            tcp_nodelay: true,
            tcp_write_timeout: Duration::from_secs(5),
            tcp_idle_timeout: Duration::from_secs(120),
            tcp_send_buffer_bytes: None,
            tcp_recv_buffer_bytes: None,
            datagram_idle_timeout: Duration::from_secs(120),
        }
    }
}

impl RuntimeConfig {
    /// Returns the same secure policy and resource limits as `Default`.
    pub fn production() -> Self {
        Self::default()
    }

    pub(crate) fn validate(&self) -> Result<()> {
        let now = Instant::now();
        if self.worker_threads == 0
            || self.event_queue_capacity == 0
            || self.write_queue_capacity == 0
            || self.max_body_len == 0
            || self.max_body_len > u32::MAX as usize
            || self.max_datagram_size < rnet_protocol::HEADER_LEN
            || self.max_datagram_size > 65_507
            || self.max_event_bytes == 0
            || self.max_runtime_queued_bytes == 0
            || self.max_session_queued_bytes == 0
            || self.max_session_queued_bytes > self.max_runtime_queued_bytes
            || self.max_endpoints == 0
            || self.max_pending_handshakes == 0
            || self.max_sessions_per_endpoint == 0
            || self.max_sessions_per_ip == 0
            || self.handshake_rate_per_ip == 0
            || self.handshake_burst_per_ip == 0
            || self.ipv6_admission_prefix_bits > 128
            || self.handshake_timeout.is_zero()
            || now.checked_add(self.handshake_timeout).is_none()
            || self.connect_timeout.is_zero()
            || now.checked_add(self.connect_timeout).is_none()
            || self.dns_timeout.is_zero()
            || now.checked_add(self.dns_timeout).is_none()
            || self.tcp_write_timeout.is_zero()
            || now.checked_add(self.tcp_write_timeout).is_none()
            || self.tcp_idle_timeout.is_zero()
            || now.checked_add(self.tcp_idle_timeout).is_none()
            || self.tcp_send_buffer_bytes == Some(0)
            || self.tcp_recv_buffer_bytes == Some(0)
            || self.datagram_idle_timeout.is_zero()
            || now.checked_add(self.datagram_idle_timeout).is_none()
            || self
                .security_policy
                .rekey_after
                .is_some_and(|duration| duration.is_zero() || now.checked_add(duration).is_none())
            || self.security_policy.rekey_after_bytes == Some(0)
        {
            return Err(RnetError::new(
                ErrorCode::InvalidArgument,
                "invalid runtime capacity or size limit",
            ));
        }
        Ok(())
    }
}

#[derive(Clone, Debug)]
// The endpoint task requires an authenticated role; public callers use ServerConfig or
// ClientConfig and cannot construct a role-less endpoint or bypass the handshake.
pub(crate) struct EndpointConfig {
    pub transport: Transport,
    pub bind_addr: Option<SocketAddr>,
    pub remote_addr: Option<SocketAddr>,
    pub security: EndpointSecurity,
}

/// Configuration for a server listener.
///
/// The transport is selected once when the listener is created. Application sends only refer to
/// a session, so callers cannot accidentally change a live session from TCP to UDP or KCP.
#[derive(Clone, Debug)]
pub struct ServerConfig {
    /// TCP, UDP, or KCP; fixed for every session accepted by this listener.
    pub transport: Transport,
    /// Numeric local address on which the server receives connections.
    pub bind_addr: SocketAddr,
    /// Server Noise identity copied into the endpoint task.
    pub local_key: Keypair,
    /// Initial protection of business records; authenticated control is always encrypted.
    pub initial_security: rnet_protocol::control::SecurityMode,
}

/// Configuration for a client connection.
///
/// Security is deliberately absent: the client follows the server's authenticated policy. The
/// runtime-level [`ClientSecurity`] supplies client identity and server trust verification.
#[derive(Clone)]
pub struct ClientConfig {
    /// TCP, UDP, or KCP; must match the server listener.
    pub transport: Transport,
    /// Optional numeric local address. For UDP/KCP, `None` selects a wildcard address matching
    /// the remote IP family and an OS-assigned port; an explicit address is preserved.
    /// TCP also binds an explicit address before connecting; `None` lets the OS choose.
    /// An explicit TCP bind must match the remote IP family; failure never falls back to another
    /// address. Port zero requests an OS-assigned port for every transport.
    pub bind_addr: Option<SocketAddr>,
    /// Numeric server address.
    pub remote_addr: SocketAddr,
    /// Opaque bytes delivered to the server's authentication event inside the Noise handshake.
    /// May be empty; limited to `min(max_body_len, 60 KiB)`. Treat as sensitive credentials.
    pub join_payload: Vec<u8>,
}

impl std::fmt::Debug for ClientConfig {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ClientConfig")
            .field("transport", &self.transport)
            .field("bind_addr", &self.bind_addr)
            .field("remote_addr", &self.remote_addr)
            .field("join_payload_len", &self.join_payload.len())
            .finish()
    }
}

/// Client configuration for a DNS host name or textual IP address.
#[derive(Clone)]
pub struct HostClientConfig {
    /// Optional local numeric address; port zero requests an ephemeral port. Resolution
    /// only tries matching IP families; an explicit bind is never silently replaced.
    pub bind_addr: Option<SocketAddr>,
    /// TCP, UDP, or KCP; fixed for the endpoint and must match the listener.
    pub transport: Transport,
    /// Nonempty DNS name or textual IP, not a URL with scheme/path or an embedded port.
    pub host: String,
    /// Remote service port, from 1 through 65,535; supplied separately from `host`.
    pub port: u16,
    /// Owned handshake credential bytes with the same limits as [`ClientConfig::join_payload`].
    pub join_payload: Vec<u8>,
}

impl std::fmt::Debug for HostClientConfig {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("HostClientConfig")
            .field("bind_addr", &self.bind_addr)
            .field("transport", &self.transport)
            .field("host", &self.host)
            .field("port", &self.port)
            .field("join_payload_len", &self.join_payload.len())
            .finish()
    }
}

/// Client configuration with caller-resolved candidates in retry order.
#[derive(Clone)]
pub struct ResolvedClientConfig {
    /// TCP, UDP, or KCP; fixed across all address attempts.
    pub transport: Transport,
    /// Nonempty ordered server candidates. TCP retries connection failures; UDP/KCP retry
    /// setup in place, including rebinding for a different IP family. No DNS lookup is done.
    pub remote_addrs: Vec<SocketAddr>,
    /// Owned handshake credential bytes with the same limits as [`ClientConfig::join_payload`].
    pub join_payload: Vec<u8>,
}

impl std::fmt::Debug for ResolvedClientConfig {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ResolvedClientConfig")
            .field("transport", &self.transport)
            .field("remote_addrs", &self.remote_addrs)
            .field("join_payload_len", &self.join_payload.len())
            .finish()
    }
}

impl From<ServerConfig> for EndpointConfig {
    fn from(config: ServerConfig) -> Self {
        Self::server(
            config.transport,
            config.bind_addr,
            config.local_key,
            config.initial_security,
        )
    }
}

impl From<ClientConfig> for EndpointConfig {
    fn from(config: ClientConfig) -> Self {
        Self::client(
            config.transport,
            config.bind_addr,
            config.remote_addr,
            config.join_payload,
        )
    }
}

#[derive(Clone)]
pub(crate) enum EndpointSecurity {
    AdaptiveServer {
        local_key: Keypair,
        initial_mode: rnet_protocol::control::SecurityMode,
    },
    AdaptiveClient {
        join_payload: Vec<u8>,
    },
}

impl std::fmt::Debug for EndpointSecurity {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::AdaptiveServer {
                local_key,
                initial_mode,
            } => formatter
                .debug_struct("AdaptiveServer")
                .field("local_key", local_key)
                .field("initial_mode", initial_mode)
                .finish(),
            Self::AdaptiveClient { join_payload } => formatter
                .debug_struct("AdaptiveClient")
                .field("join_payload_len", &join_payload.len())
                .finish(),
        }
    }
}

impl EndpointConfig {
    /// Creates a unified server listener whose initial data protection is server controlled.
    pub fn server(
        transport: Transport,
        bind_addr: SocketAddr,
        local_key: Keypair,
        initial_mode: rnet_protocol::control::SecurityMode,
    ) -> Self {
        Self {
            transport,
            bind_addr: Some(bind_addr),
            remote_addr: None,
            security: EndpointSecurity::AdaptiveServer {
                local_key,
                initial_mode,
            },
        }
    }

    /// Creates a unified client connection. Security is negotiated and verified automatically.
    /// For UDP/KCP, an omitted bind address uses the remote IP family and an OS-assigned port.
    pub fn client(
        transport: Transport,
        bind_addr: Option<SocketAddr>,
        remote_addr: SocketAddr,
        join_payload: Vec<u8>,
    ) -> Self {
        let bind_addr = bind_addr.or_else(|| {
            (transport != Transport::Tcp).then(|| {
                SocketAddr::new(
                    if remote_addr.is_ipv4() {
                        std::net::Ipv4Addr::UNSPECIFIED.into()
                    } else {
                        std::net::Ipv6Addr::UNSPECIFIED.into()
                    },
                    0,
                )
            })
        });
        Self {
            transport,
            bind_addr,
            remote_addr: Some(remote_addr),
            security: EndpointSecurity::AdaptiveClient { join_payload },
        }
    }
}

#[cfg(test)]
mod endpoint_debug_tests {
    use super::{ClientConfig, EndpointConfig, ServerConfig};
    use rnet_core::Transport;
    use rnet_security::Keypair;

    #[test]
    fn internal_endpoint_debug_keeps_credentials_private() {
        let secret = b"private-credential-marker".to_vec();
        let client: EndpointConfig = ClientConfig {
            transport: Transport::Tcp,
            bind_addr: None,
            remote_addr: "127.0.0.1:1".parse().unwrap(),
            join_payload: secret.clone(),
        }
        .into();
        assert!(!format!("{client:?}").contains(&format!("{secret:?}")));
        let key = Keypair::generate().unwrap();
        let private = format!("{:?}", key.private);
        let server: EndpointConfig = ServerConfig {
            transport: Transport::Tcp,
            bind_addr: "127.0.0.1:0".parse().unwrap(),
            local_key: key,
            initial_security: rnet_protocol::control::SecurityMode::Encrypted,
        }
        .into();
        assert!(!format!("{server:?}").contains(&private));
    }
}
