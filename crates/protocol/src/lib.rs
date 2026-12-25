//! Messages exchanged between the unprivileged GUI and the privileged tracing helper.
//!
//! The GUI writes one [`TraceRequest`] followed by any number of [`Command`]s to the stdin of the
//! helper, which replies with a stream of [`Event`]s on stdout. Each message is a line of JSON.
//! The helper exits when its stdin is closed.

use serde::{Deserialize, Serialize};
use std::net::IpAddr;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Protocol {
    Icmp,
    Udp,
    Tcp,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Multipath {
    Classic,
    Paris,
    Dublin,
}

/// Which ports are fixed for the trace.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Ports {
    None,
    FixedSrc(u16),
    FixedDest(u16),
    FixedBoth(u16, u16),
}

/// Everything needed to start a trace. Durations are in milliseconds.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TraceRequest {
    pub target: IpAddr,
    pub source: Option<IpAddr>,
    pub interface: Option<String>,
    pub protocol: Protocol,
    pub multipath: Multipath,
    pub ports: Ports,
    pub trace_id: u16,
    pub packet_size: u16,
    pub payload_pattern: u8,
    pub tos: u8,
    pub icmp_extensions: bool,
    pub read_timeout: u64,
    pub first_ttl: u8,
    pub max_ttl: u8,
    pub grace_duration: u64,
    pub max_inflight: u8,
    pub initial_sequence: u16,
    pub min_round_duration: u64,
    pub max_round_duration: u64,
    pub max_samples: usize,
    pub max_flows: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Command {
    /// Discard all data recorded so far.
    Clear,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Event {
    /// The helper lacks the `CAP_NET_RAW` capability.
    MissingPrivileges,
    /// Tracing stopped with an error.
    Failed(String),
    /// A round of tracing completed.
    Update(Update),
}

/// The changes made to the trace by one round.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Update {
    /// Previously received data is obsolete and must be discarded.
    pub reset: bool,
    pub source: Option<IpAddr>,
    /// The flow which the latest round belongs to.
    pub round_flow: u64,
    /// All known flows.
    pub flows: Vec<FlowSummary>,
    /// The state of each flow which changed. Flow 0 combines all flows.
    pub changed: Vec<FlowData>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct FlowSummary {
    pub id: u64,
    pub rounds: usize,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct FlowData {
    pub id: u64,
    pub rounds: usize,
    /// The ttl of the target hop for the latest round.
    pub target_ttl: u8,
    pub hops: Vec<Hop>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Nat {
    #[default]
    NotApplicable,
    NotDetected,
    Detected,
}

/// Statistics for one hop. Times are in milliseconds.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Hop {
    pub ttl: u8,
    /// Was this hop part of the latest round?
    pub in_round: bool,
    /// The addresses which responded, and how often.
    pub addrs: Vec<(IpAddr, usize)>,
    /// The address which responded most recently.
    pub last_addr: Option<IpAddr>,
    pub sent: usize,
    pub recv: usize,
    pub failed: usize,
    pub forward_loss: usize,
    pub backward_loss: usize,
    pub loss_pct: f64,
    pub forward_loss_pct: f64,
    pub last: Option<f64>,
    pub best: Option<f64>,
    pub worst: Option<f64>,
    pub avg: f64,
    pub stddev: f64,
    pub jitter: Option<f64>,
    pub jmax: Option<f64>,
    pub javg: f64,
    pub jinta: f64,
    pub src_port: u16,
    pub dest_port: u16,
    pub sequence: u16,
    /// Abbreviated ICMP packet type, such as `TE`, and its code.
    pub icmp_type: Option<(String, Option<u8>)>,
    pub nat: Nat,
    pub dscp: Option<String>,
    pub ecn: Option<String>,
    pub extensions: Option<Vec<Extension>>,
    /// Round trip times, most recent first. Zero means no response.
    pub samples: Vec<f32>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Extension {
    Mpls {
        label: u32,
        exp: u8,
        bos: u8,
        ttl: u8,
    },
    Unknown {
        class: u8,
        subtype: u8,
        bytes: Vec<u8>,
    },
}
