//! Text shown for hops, following the formats of the trippy TUI.

use crate::config::{AddressMode, AsMode, ExtensionMode, GeoIpMode};
use crate::session::Session;
use itertools::Itertools;
use std::net::IpAddr;
use trippy_dns::{AsInfo, DnsEntry, Resolved, Resolver, Unresolved};
use trippy_gtk_protocol::{Extension, Hop, Nat};

pub fn host_cell(hop: &Hop, session: &Session) -> String {
    let settings = session.settings();
    if hop.recv == 0 {
        "No response".to_string()
    } else if settings.is_hidden(hop.ttl) {
        "**Hidden**".to_string()
    } else {
        visible_addrs(hop, settings.max_addrs())
            .map(|(addr, count)| address(addr, count, hop, session))
            .join("\n")
    }
}

/// The addresses to show, limited to the most frequent ones if there is a maximum.
fn visible_addrs(hop: &Hop, max: Option<usize>) -> impl Iterator<Item = (IpAddr, usize)> {
    let mut addrs = hop.addrs.clone();
    if let Some(max) = max {
        addrs.sort_by_key(|&(_, count)| std::cmp::Reverse(count));
        addrs.truncate(max);
    }
    addrs.into_iter()
}

pub fn dns_entry(addr: IpAddr, session: &Session) -> DnsEntry {
    if session.settings().as_info() {
        session.resolver().lazy_reverse_lookup_with_asinfo(addr)
    } else {
        session.resolver().lazy_reverse_lookup(addr)
    }
}

fn address(addr: IpAddr, count: usize, hop: &Hop, session: &Session) -> String {
    let settings = session.settings();
    let mut text = match settings.tui.tui_address_mode {
        AddressMode::Ip => addr.to_string(),
        AddressMode::Host => hostname(dns_entry(addr, session), settings.tui.tui_as_mode),
        AddressMode::Both => format!(
            "{} ({addr})",
            hostname(dns_entry(addr, session), settings.tui.tui_as_mode)
        ),
    };
    let geo = session
        .geoip()
        .lookup(addr)
        .unwrap_or_default()
        .and_then(|geo| match settings.tui.tui_geoip_mode {
            GeoIpMode::Off => None,
            GeoIpMode::Short => Some(geo.short_name()),
            GeoIpMode::Long => Some(geo.long_name()),
            GeoIpMode::Location => Some(geo.location()),
        });
    let nat = (hop.nat == Nat::Detected).then(|| "NAT".to_string());
    let share = (hop.addrs.len() > 1)
        .then(|| format!("{:.1}%", count as f64 / hop.recv.max(1) as f64 * 100.0));
    let ext = hop
        .extensions
        .as_ref()
        .and_then(|ext| extensions(ext, settings.tui.tui_icmp_extension_mode));
    for part in [geo, ext, nat, share].into_iter().flatten() {
        text.push_str(&format!(" [{part}]"));
    }
    text
}

fn hostname(entry: DnsEntry, mode: AsMode) -> String {
    match entry {
        DnsEntry::Resolved(Resolved::Normal(_, hosts)) => hosts.join(" "),
        DnsEntry::Resolved(Resolved::WithAsInfo(_, hosts, info)) => {
            with_as_info(&info, mode, &hosts.join(" "))
        }
        DnsEntry::NotFound(Unresolved::Normal(ip)) | DnsEntry::Pending(ip) => ip.to_string(),
        DnsEntry::NotFound(Unresolved::WithAsInfo(ip, info)) => {
            with_as_info(&info, mode, &ip.to_string())
        }
        DnsEntry::Failed(ip) => format!("Failed: {ip}"),
        DnsEntry::Timeout(ip) => format!("Timeout: {ip}"),
    }
}

fn with_as_info(info: &AsInfo, mode: AsMode, host: &str) -> String {
    if info.asn.is_empty() {
        return host.to_string();
    }
    let detail = match mode {
        AsMode::Asn => return format!("AS{} {host}", info.asn),
        AsMode::Prefix => &info.prefix,
        AsMode::CountryCode => &info.cc,
        AsMode::Registry => &info.registry,
        AsMode::Allocated => &info.allocated,
        AsMode::Name => &info.name,
    };
    format!("AS{} [{detail}] {host}", info.asn)
}

pub fn asn_cell(hop: &Hop, session: &Session) -> String {
    let settings = session.settings();
    if hop.recv == 0 || !settings.as_info() {
        return "n/a".into();
    }
    if settings.is_hidden(hop.ttl) {
        return "****".into();
    }
    visible_addrs(hop, settings.max_addrs())
        .map(|(addr, _)| match dns_entry(addr, session) {
            DnsEntry::Resolved(Resolved::WithAsInfo(_, _, info))
            | DnsEntry::NotFound(Unresolved::WithAsInfo(_, info))
                if !info.asn.is_empty() =>
            {
                format!("AS{}", info.asn)
            }
            DnsEntry::Pending(_) => String::new(),
            DnsEntry::Failed(_) | DnsEntry::Timeout(_) => "?????".into(),
            _ => "n/a".into(),
        })
        .join("\n")
}

fn extensions(extensions: &[Extension], mode: ExtensionMode) -> Option<String> {
    let text = match mode {
        ExtensionMode::Off => return None,
        ExtensionMode::Mpls => {
            let labels = extensions
                .iter()
                .filter_map(|ext| match ext {
                    Extension::Mpls { label, .. } => Some(label),
                    Extension::Unknown { .. } => None,
                })
                .join(", ");
            if labels.is_empty() {
                return None;
            }
            format!("labels: {labels}")
        }
        ExtensionMode::Full => extensions
            .iter()
            .filter(|ext| matches!(ext, Extension::Mpls { .. }))
            .map(extension)
            .join(", "),
        ExtensionMode::All => extensions.iter().map(extension).join(", "),
    };
    Some(text).filter(|text| !text.is_empty())
}

fn extension(ext: &Extension) -> String {
    match ext {
        Extension::Mpls {
            label,
            exp,
            bos,
            ttl,
        } => format!("mpls(label={label}, ttl={ttl}, exp={exp}, bos={bos})"),
        Extension::Unknown {
            class,
            subtype,
            bytes,
        } => format!(
            "unknown(class={class}, subtype={subtype}, object={:02x})",
            bytes.iter().format(" ")
        ),
    }
}

/// Label and value pairs describing one address of a hop.
pub fn details(hop: &Hop, addr: IpAddr, session: &Session) -> Vec<(&'static str, String)> {
    let not_found = || "not found".to_string();
    let entry = dns_entry(addr, session);
    let host = match &entry {
        DnsEntry::Pending(_) => "awaited".to_string(),
        DnsEntry::Failed(_) => "lookup failed".to_string(),
        DnsEntry::Timeout(_) => "lookup timed out".to_string(),
        entry => {
            let names = entry.hostnames().join(" ");
            if names.is_empty() { not_found() } else { names }
        }
    };
    let mut rows = vec![("Address", addr.to_string()), ("Host", host)];
    if session.settings().as_info() {
        match entry {
            DnsEntry::Resolved(Resolved::WithAsInfo(_, _, info))
            | DnsEntry::NotFound(Unresolved::WithAsInfo(_, info))
                if !info.asn.is_empty() =>
            {
                rows.push(("AS", format!("AS{} {}", info.asn, info.name)));
                rows.push((
                    "AS info",
                    format!("{} {} {}", info.prefix, info.registry, info.allocated),
                ));
            }
            DnsEntry::Pending(_) => rows.push(("AS", "awaited".into())),
            _ => rows.push(("AS", not_found())),
        }
    }
    match session.geoip().lookup(addr).unwrap_or_default() {
        Some(geo) => {
            rows.push(("Location", geo.long_name()));
            if geo.coordinates().is_some() {
                rows.push(("Position", geo.location()));
            }
        }
        None if session.geoip().is_enabled() => rows.push(("Location", not_found())),
        None => rows.push(("Location", "no GeoIP database set".into())),
    }
    if let Some(ext) = &hop.extensions {
        rows.push(("Extensions", ext.iter().map(extension).join("\n")));
    }
    if hop.nat == Nat::Detected {
        rows.push(("NAT", "detected".into()));
    }
    if let Some(&(_, count)) = hop.addrs.iter().find(|(a, _)| *a == addr)
        && hop.addrs.len() > 1
    {
        rows.push(("Responses", format!("{count} of {}", hop.recv)));
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extension_modes() {
        let ext = [
            Extension::Mpls {
                label: 48320,
                exp: 0,
                bos: 1,
                ttl: 1,
            },
            Extension::Unknown {
                class: 1,
                subtype: 2,
                bytes: vec![0x0b, 0xc8],
            },
        ];
        let text = |mode| extensions(&ext, mode);
        assert_eq!(text(ExtensionMode::Off), None);
        assert_eq!(text(ExtensionMode::Mpls).unwrap(), "labels: 48320");
        assert_eq!(
            text(ExtensionMode::Full).unwrap(),
            "mpls(label=48320, ttl=1, exp=0, bos=1)"
        );
        assert_eq!(
            text(ExtensionMode::All).unwrap(),
            "mpls(label=48320, ttl=1, exp=0, bos=1), unknown(class=1, subtype=2, object=0b c8)"
        );
        assert_eq!(extensions(&ext[1..], ExtensionMode::Mpls), None);
    }

    #[test]
    fn as_info() {
        let info = AsInfo {
            asn: "15169".into(),
            cc: "US".into(),
            ..AsInfo::default()
        };
        assert_eq!(with_as_info(&info, AsMode::Asn, "h"), "AS15169 h");
        assert_eq!(
            with_as_info(&info, AsMode::CountryCode, "h"),
            "AS15169 [US] h"
        );
        assert_eq!(with_as_info(&AsInfo::default(), AsMode::Asn, "h"), "h");
    }
}
