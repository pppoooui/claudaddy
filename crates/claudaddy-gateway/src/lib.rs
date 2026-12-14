pub mod fake_dns;
pub mod netstack;
pub mod node_uri;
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
pub use node_uri::{
    ParsedProxyNode, SubscriptionNodeItem, SubscriptionParseReport, build_singbox_config_json,
    build_singbox_config_json_with_auth, extract_clash_proxy_provider_urls, is_singbox_node_spec,
    parse_proxy_node, parse_subscription_nodes, parse_subscription_nodes_with_warnings,
    validate_any_proxy_spec, validate_singbox_outbound,
};
pub use probe::{DEFAULT_IP_PROBE_URL, ProxyProbeResult, probe_static_proxy};
pub use proxy_spec::{
    EgressRoute, GatewayError, GatewayResult, ProxyScheme, StaticProxySpec,
    build_direct_translator_client, build_upstream_http_client, detect_host_system_proxy,
    parse_scutil_proxy_output, percent_decode_rfc3986, resolve_egress_route,
};
pub use tunnel::{
    TunnelStream, TunnelTarget, dial_tunnel, is_blocked_ip, is_blocked_private_ipv4,
    validate_public_hostname,
};
