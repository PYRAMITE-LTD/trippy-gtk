//! The privileged half of trippy-gtk.
//!
//! This small process is the only one which needs `CAP_NET_RAW`. It opens the raw sockets, drops
//! the effective privileges, and then streams statistics to the GUI. See `trippy_gtk_protocol`.
#![forbid(unsafe_code)]

use std::collections::HashMap;
use std::io::Write;
use std::process;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use trippy_core::{
    Builder, Dscp, Extension as CoreExtension, FlowId, Hop as CoreHop, IcmpExtensionParseMode,
    IcmpPacketType, MultipathStrategy, NatStatus, PortDirection, Protocol as CoreProtocol, State,
    Tracer,
};
use trippy_gtk_protocol::{
    Command, Event, Extension, FlowData, FlowSummary, Hop, Multipath, Nat, Ports, Protocol,
    TraceRequest, Update,
};
use trippy_privilege::Privilege;

fn main() {
    if let Err(err) = run() {
        emit(&Event::Failed(format!("{err:#}")));
        process::exit(1);
    }
}

fn run() -> anyhow::Result<()> {
    let mut line = String::new();
    if std::io::stdin().read_line(&mut line)? == 0 {
        anyhow::bail!("this program is started by trippy-gtk and expects a request on stdin");
    }
    let request: TraceRequest = serde_json::from_str(&line)?;
    let tracer = build(&request)?;
    let reset = Arc::new(AtomicBool::new(true));

    // Started before privileges are raised so that this thread never holds them.
    std::thread::spawn({
        let (tracer, reset) = (tracer.clone(), reset.clone());
        move || {
            for line in std::io::stdin().lines().map_while(Result::ok) {
                if let Ok(Command::Clear) = serde_json::from_str(&line) {
                    tracer.clear();
                    reset.store(true, Ordering::SeqCst);
                }
            }
            process::exit(0);
        }
    });

    if !Privilege::acquire_privileges()?.has_privileges() {
        emit(&Event::MissingPrivileges);
        process::exit(2);
    }
    let sent = Mutex::new(HashMap::new());
    tracer.run_with(|_| {
        let mut sent = sent.lock().expect("lock");
        let reset = reset.swap(false, Ordering::SeqCst);
        if reset {
            sent.clear();
        }
        emit(&Event::Update(make_update(&tracer, reset, &mut sent)));
    })?;
    Ok(())
}

/// Write an event, exiting if the GUI has gone away.
fn emit(event: &Event) {
    let mut line = serde_json::to_vec(event).expect("serialize");
    line.push(b'\n');
    let mut stdout = std::io::stdout().lock();
    if stdout
        .write_all(&line)
        .and_then(|()| stdout.flush())
        .is_err()
    {
        process::exit(0);
    }
}

fn build(req: &TraceRequest) -> anyhow::Result<Tracer> {
    Ok(Builder::new(req.target)
        .interface(req.interface.clone())
        .source_addr(req.source)
        .protocol(match req.protocol {
            Protocol::Icmp => CoreProtocol::Icmp,
            Protocol::Udp => CoreProtocol::Udp,
            Protocol::Tcp => CoreProtocol::Tcp,
        })
        .multipath_strategy(match req.multipath {
            Multipath::Classic => MultipathStrategy::Classic,
            Multipath::Paris => MultipathStrategy::Paris,
            Multipath::Dublin => MultipathStrategy::Dublin,
        })
        .port_direction(match req.ports {
            Ports::None => PortDirection::None,
            Ports::FixedSrc(src) => PortDirection::new_fixed_src(src),
            Ports::FixedDest(dest) => PortDirection::new_fixed_dest(dest),
            Ports::FixedBoth(src, dest) => PortDirection::new_fixed_both(src, dest),
        })
        .icmp_extension_parse_mode(if req.icmp_extensions {
            IcmpExtensionParseMode::Enabled
        } else {
            IcmpExtensionParseMode::Disabled
        })
        .packet_size(req.packet_size)
        .payload_pattern(req.payload_pattern)
        .tos(req.tos)
        .read_timeout(Duration::from_millis(req.read_timeout))
        .tcp_connect_timeout(Duration::from_millis(req.min_round_duration))
        .trace_identifier(req.trace_id)
        .first_ttl(req.first_ttl)
        .max_ttl(req.max_ttl)
        .grace_duration(Duration::from_millis(req.grace_duration))
        .max_inflight(req.max_inflight)
        .initial_sequence(req.initial_sequence)
        .min_round_duration(Duration::from_millis(req.min_round_duration))
        .max_round_duration(Duration::from_millis(req.max_round_duration))
        .max_samples(req.max_samples)
        .max_flows(req.max_flows)
        .drop_privileges(true)
        .build()?)
}

fn make_update(tracer: &Tracer, reset: bool, sent: &mut HashMap<u64, usize>) -> Update {
    let state = tracer.snapshot();
    let flows: Vec<_> = state
        .flows()
        .iter()
        .map(|&(_, id)| FlowSummary {
            id: id.0,
            rounds: state.round_count(id),
        })
        .collect();
    let changed = std::iter::once(0)
        .chain(flows.iter().map(|flow| flow.id))
        .filter(|&id| {
            let rounds = state.round_count(FlowId(id));
            sent.insert(id, rounds) != Some(rounds)
        })
        .map(|id| flow_data(&state, FlowId(id)))
        .collect();
    Update {
        reset,
        source: tracer.source_addr(),
        round_flow: state.round_flow_id().0,
        flows,
        changed,
    }
}

fn flow_data(state: &State, id: FlowId) -> FlowData {
    FlowData {
        id: id.0,
        rounds: state.round_count(id),
        target_ttl: state.target_hop(id).ttl(),
        hops: state
            .hops_for_flow(id)
            .iter()
            .map(|hop| convert_hop(hop, state.is_in_round(hop, id)))
            .collect(),
    }
}

fn convert_hop(hop: &CoreHop, in_round: bool) -> Hop {
    Hop {
        ttl: hop.ttl(),
        in_round,
        addrs: hop.addrs_with_counts().map(|(a, n)| (*a, *n)).collect(),
        last_addr: hop.last_addr(),
        sent: hop.total_sent(),
        recv: hop.total_recv(),
        failed: hop.total_failed(),
        forward_loss: hop.total_forward_loss(),
        backward_loss: hop.total_backward_loss(),
        loss_pct: hop.loss_pct(),
        forward_loss_pct: hop.forward_loss_pct(),
        last: hop.last_ms(),
        best: hop.best_ms(),
        worst: hop.worst_ms(),
        avg: hop.avg_ms(),
        stddev: hop.stddev_ms(),
        jitter: hop.jitter_ms(),
        jmax: hop.jmax_ms(),
        javg: hop.javg_ms(),
        jinta: hop.jinta(),
        src_port: hop.last_src_port(),
        dest_port: hop.last_dest_port(),
        sequence: hop.last_sequence(),
        icmp_type: hop.last_icmp_packet_type().map(|typ| match typ {
            IcmpPacketType::TimeExceeded(code) => ("TE".into(), Some(code.0)),
            IcmpPacketType::EchoReply(code) => ("ER".into(), Some(code.0)),
            IcmpPacketType::Unreachable(code) => ("DU".into(), Some(code.0)),
            IcmpPacketType::NotApplicable => ("NA".into(), None),
        }),
        nat: match hop.last_nat_status() {
            NatStatus::NotApplicable => Nat::NotApplicable,
            NatStatus::NotDetected => Nat::NotDetected,
            NatStatus::Detected => Nat::Detected,
        },
        dscp: hop.dscp().map(|dscp| match dscp {
            Dscp::Other(other) => format!("0x{other:02x}"),
            known => format!("{known:?}"),
        }),
        ecn: hop.ecn().map(|ecn| format!("{ecn:?}")),
        extensions: hop.extensions().map(|exts| {
            exts.extensions
                .iter()
                .flat_map(|ext| match ext {
                    CoreExtension::Mpls(stack) => stack
                        .members
                        .iter()
                        .map(|m| Extension::Mpls {
                            label: m.label,
                            exp: m.exp,
                            bos: m.bos,
                            ttl: m.ttl,
                        })
                        .collect::<Vec<_>>(),
                    CoreExtension::Unknown(u) => vec![Extension::Unknown {
                        class: u.class_num,
                        subtype: u.class_subtype,
                        bytes: u.bytes.clone(),
                    }],
                })
                .collect()
        }),
        samples: hop
            .samples()
            .iter()
            .map(|d| d.as_secs_f32() * 1000.0)
            .collect(),
    }
}
