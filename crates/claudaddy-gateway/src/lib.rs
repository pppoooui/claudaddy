pub mod fake_dns;
pub mod netstack;
pub mod probe;
pub mod proxy_spec;
pub mod tunnel;

pub use fake_dns::FakeDnsTable;
#[cfg(unix)]
pub use netstack::RunningUnixGateway;
pub use netstack::{
    GATEWAY_IP, GATEWAY_MAC, GUEST_IP, GatewayStats, GatewayStatsSnapshot, HostForwardSpec,
    ZeroLeakGatewayConfig, ZeroLeakRouter,
};
pub use probe::{DEFAULT_IP_PROBE_URL, ProxyProbeResult, probe_static_proxy};
pub use proxy_spec::{
    GatewayError, GatewayResult, ProxyScheme, StaticProxySpec, build_direct_translator_client,
    build_upstream_http_client,
};
pub use tunnel::{TunnelTarget, dial_tunnel, is_blocked_private_ipv4};
