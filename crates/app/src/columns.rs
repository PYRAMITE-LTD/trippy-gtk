//! The columns of the hops table, using the column codes of trippy.

use crate::format;
use crate::session::Session;
use trippy_gtk_protocol::{Hop, Nat};

pub struct Column {
    pub code: char,
    /// The short title used as table header.
    pub title: &'static str,
    pub description: &'static str,
}

const fn column(code: char, title: &'static str, description: &'static str) -> Column {
    Column {
        code,
        title,
        description,
    }
}

pub const COLUMNS: &[Column] = &[
    column('h', "#", "Time to live"),
    column('o', "Host", "Host"),
    column('l', "Loss%", "Packet loss"),
    column('s', "Snt", "Probes sent"),
    column('r', "Recv", "Responses received"),
    column('a', "Last", "Last round trip time (ms)"),
    column('v', "Avg", "Average round trip time (ms)"),
    column('b', "Best", "Best round trip time (ms)"),
    column('w', "Wrst", "Worst round trip time (ms)"),
    column('d', "StDev", "Standard deviation (ms)"),
    column('t', "Sts", "Status"),
    column('j', "Jttr", "Jitter (ms)"),
    column('g', "Javg", "Average jitter (ms)"),
    column('x', "Jmax", "Worst jitter (ms)"),
    column('i', "Jint", "Smoothed jitter"),
    column('Q', "Seq", "Last sequence number"),
    column('S', "Sprt", "Last source port"),
    column('P', "Dprt", "Last destination port"),
    column('T', "Type", "Last ICMP packet type"),
    column('C', "Code", "Last ICMP packet code"),
    column('N', "Nat", "NAT detected"),
    column('f', "Fail", "Probes failed"),
    column('F', "Floss", "Forward loss"),
    column('B', "Bloss", "Backward loss"),
    column('D', "Floss%", "Forward loss percentage"),
    column('K', "DSCP", "Differentiated services code point"),
    column('M', "ECN", "Explicit congestion notification"),
    column('A', "ASN", "Autonomous system number"),
];

pub fn find(code: char) -> Option<&'static Column> {
    COLUMNS.iter().find(|column| column.code == code)
}

/// The text of a table cell.
pub fn cell(code: char, hop: &Hop, session: &Session) -> String {
    const NA: &str = "n/a";
    let ms = |value: Option<f64>| match value {
        Some(value) if hop.recv > 0 => format!("{value:.1}"),
        _ => String::new(),
    };
    let port = |port: u16| match port {
        0 => NA.to_string(),
        port => port.to_string(),
    };
    match code {
        'h' => hop.ttl.to_string(),
        'o' => format::host_cell(hop, session),
        'l' => format!("{:.1}%", hop.loss_pct),
        's' => hop.sent.to_string(),
        'r' => hop.recv.to_string(),
        'a' => ms(hop.last),
        'v' => ms(Some(hop.avg)),
        'b' => ms(hop.best),
        'w' => ms(hop.worst),
        'd' => ms((hop.recv > 1).then_some(hop.stddev)),
        't' => "●".to_string(),
        'j' => ms(hop.jitter),
        'g' => ms(Some(hop.javg)),
        'x' => ms(hop.jmax),
        'i' => ms(Some(hop.jinta)),
        'Q' => hop.sequence.to_string(),
        'S' => port(hop.src_port),
        'P' => port(hop.dest_port),
        'T' => hop.icmp_type.as_ref().map_or(NA.into(), |t| t.0.clone()),
        'C' => hop
            .icmp_type
            .as_ref()
            .and_then(|t| t.1)
            .map_or(NA.into(), |code| code.to_string()),
        'N' => match hop.nat {
            Nat::NotApplicable => NA,
            Nat::NotDetected => "No",
            Nat::Detected => "Yes",
        }
        .to_string(),
        'f' => hop.failed.to_string(),
        'F' => hop.forward_loss.to_string(),
        'B' => hop.backward_loss.to_string(),
        'D' => format!("{:.1}%", hop.forward_loss_pct),
        'K' => hop.dscp.clone().unwrap_or(NA.into()),
        'M' => hop.ecn.clone().unwrap_or(NA.into()),
        'A' => format::asn_cell(hop, session),
        _ => String::new(),
    }
}

/// The status of a hop, following the colors used by trippy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Ok,
    TargetLoss,
    TargetDown,
    HopLoss,
    HopSilent,
}

impl Status {
    pub const fn of(hop: &Hop, is_target: bool) -> Self {
        match (hop.recv, is_target) {
            (0, true) => Self::TargetDown,
            (0, false) => Self::HopSilent,
            (recv, true) if recv < hop.sent => Self::TargetLoss,
            (recv, false) if recv < hop.sent => Self::HopLoss,
            _ => Self::Ok,
        }
    }

    pub const fn css_class(self) -> &'static str {
        match self {
            Self::Ok => "status-ok",
            Self::TargetLoss => "status-target-loss",
            Self::TargetDown => "status-target-down",
            Self::HopLoss => "status-hop-loss",
            Self::HopSilent => "status-hop-silent",
        }
    }

    pub const fn description(self) -> &'static str {
        match self {
            Self::Ok => "Responding without loss",
            Self::TargetLoss => "Target with packet loss",
            Self::TargetDown => "Target does not respond",
            Self::HopLoss => "Intermediate hop with packet loss",
            Self::HopSilent => "Intermediate hop does not respond",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status() {
        let hop = |sent, recv| Hop {
            sent,
            recv,
            ..Hop::default()
        };
        assert_eq!(Status::of(&hop(3, 3), true), Status::Ok);
        assert_eq!(Status::of(&hop(3, 2), true), Status::TargetLoss);
        assert_eq!(Status::of(&hop(3, 0), true), Status::TargetDown);
        assert_eq!(Status::of(&hop(3, 2), false), Status::HopLoss);
        assert_eq!(Status::of(&hop(3, 0), false), Status::HopSilent);
    }
}
