//! Settings, layered from (lowest to highest priority):
//!
//! 1. the defaults of trippy
//! 2. the user's `trippy.toml`, found in the same places as trippy looks for it (never written)
//! 3. `trippy-gtk/settings.toml`, holding only what was changed in the GUI
//! 4. command line arguments

use anyhow::{Context, anyhow, bail};
use gtk::glib;
use jiff::fmt::friendly::SpanParser;
use serde::{Deserialize, Deserializer};
use std::collections::BTreeMap;
use std::net::IpAddr;
use std::path::PathBuf;
use std::time::Duration;
use toml::{Table, Value};
use trippy_dns::{IpAddrFamily, ResolveMethod};
use trippy_gtk_protocol::{Multipath, Ports, Protocol, TraceRequest};

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct Settings {
    pub strategy: Strategy,
    pub dns: Dns,
    pub tui: Display,
    pub bindings: BTreeMap<String, String>,
    pub gui: Gui,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct Strategy {
    pub protocol: Protocol,
    pub addr_family: AddrFamily,
    pub target_port: Option<u16>,
    pub source_port: Option<u16>,
    pub source_address: Option<IpAddr>,
    pub interface: Option<String>,
    #[serde(deserialize_with = "duration")]
    pub min_round_duration: Duration,
    #[serde(deserialize_with = "duration")]
    pub max_round_duration: Duration,
    #[serde(deserialize_with = "duration")]
    pub grace_duration: Duration,
    #[serde(deserialize_with = "duration")]
    pub read_timeout: Duration,
    pub initial_sequence: u16,
    pub multipath_strategy: Multipath,
    pub max_inflight: u8,
    pub first_ttl: u8,
    pub max_ttl: u8,
    pub packet_size: u16,
    pub payload_pattern: u8,
    pub tos: u8,
    pub icmp_extensions: bool,
    pub max_samples: usize,
    pub max_flows: usize,
}

impl Default for Strategy {
    fn default() -> Self {
        Self {
            protocol: Protocol::Icmp,
            addr_family: AddrFamily::System,
            target_port: None,
            source_port: None,
            source_address: None,
            interface: None,
            min_round_duration: Duration::from_secs(1),
            max_round_duration: Duration::from_secs(1),
            grace_duration: Duration::from_millis(100),
            read_timeout: Duration::from_millis(10),
            initial_sequence: 33434,
            multipath_strategy: Multipath::Classic,
            max_inflight: 24,
            first_ttl: 1,
            max_ttl: 64,
            packet_size: 84,
            payload_pattern: 0,
            tos: 0,
            icmp_extensions: false,
            max_samples: 256,
            max_flows: 64,
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct Dns {
    pub dns_resolve_method: DnsMethod,
    pub dns_resolve_all: bool,
    pub dns_lookup_as_info: bool,
    #[serde(deserialize_with = "duration")]
    pub dns_timeout: Duration,
    #[serde(deserialize_with = "duration")]
    pub dns_ttl: Duration,
}

impl Default for Dns {
    fn default() -> Self {
        Self {
            dns_resolve_method: DnsMethod::System,
            dns_resolve_all: false,
            dns_lookup_as_info: false,
            dns_timeout: Duration::from_secs(5),
            dns_ttl: Duration::from_secs(300),
        }
    }
}

/// The `[tui]` section of `trippy.toml`, as far as it applies to a GUI.
#[derive(Debug, Clone, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct Display {
    pub tui_address_mode: AddressMode,
    pub tui_as_mode: AsMode,
    pub tui_icmp_extension_mode: ExtensionMode,
    pub tui_geoip_mode: GeoIpMode,
    pub tui_max_addrs: u8,
    pub tui_privacy_max_ttl: Option<u8>,
    pub tui_custom_columns: String,
    pub tui_locale: Option<String>,
    pub geoip_mmdb_file: Option<String>,
}

impl Default for Display {
    fn default() -> Self {
        Self {
            tui_address_mode: AddressMode::Host,
            tui_as_mode: AsMode::Asn,
            tui_icmp_extension_mode: ExtensionMode::Off,
            tui_geoip_mode: GeoIpMode::Off,
            tui_max_addrs: 0,
            tui_privacy_max_ttl: None,
            tui_custom_columns: "holsravbwdt".into(),
            tui_locale: None,
            geoip_mmdb_file: None,
        }
    }
}

/// Settings which only exist in the GUI.
#[derive(Debug, Clone, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct Gui {
    pub globe: bool,
    pub animate: bool,
    pub day_night: bool,
    pub labels: bool,
}

impl Default for Gui {
    fn default() -> Self {
        Self {
            globe: true,
            animate: true,
            day_night: true,
            labels: true,
        }
    }
}

macro_rules! choice {
    ($name:ident { $($variant:ident = $text:literal),+ $(,)? }) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
        #[serde(rename_all = "kebab-case")]
        pub enum $name { $($variant),+ }

        impl $name {
            /// All values, as spelled in the config file.
            pub const NAMES: &'static [&'static str] = &[$($text),+];
        }
    };
}

choice!(AddrFamily {
    Ipv4 = "ipv4",
    Ipv6 = "ipv6",
    Ipv6ThenIpv4 = "ipv6-then-ipv4",
    Ipv4ThenIpv6 = "ipv4-then-ipv6",
    System = "system",
});
choice!(DnsMethod {
    System = "system",
    Resolv = "resolv",
    Google = "google",
    Cloudflare = "cloudflare",
});
choice!(AddressMode {
    Ip = "ip",
    Host = "host",
    Both = "both",
});
choice!(AsMode {
    Asn = "asn",
    Prefix = "prefix",
    CountryCode = "country-code",
    Registry = "registry",
    Allocated = "allocated",
    Name = "name",
});
choice!(ExtensionMode {
    Off = "off",
    Mpls = "mpls",
    Full = "full",
    All = "all",
});
choice!(GeoIpMode {
    Off = "off",
    Short = "short",
    Long = "long",
    Location = "location",
});

fn duration<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Duration, D::Error> {
    let text = String::deserialize(deserializer)?;
    parse_duration(&text).map_err(serde::de::Error::custom)
}

pub fn parse_duration(text: &str) -> anyhow::Result<Duration> {
    Ok(SpanParser::new().parse_unsigned_duration(text)?)
}

impl Settings {
    pub fn dns_config(&self) -> trippy_dns::Config {
        trippy_dns::Config::new(
            match self.dns.dns_resolve_method {
                DnsMethod::System => ResolveMethod::System,
                DnsMethod::Resolv => ResolveMethod::Resolv,
                DnsMethod::Google => ResolveMethod::Google,
                DnsMethod::Cloudflare => ResolveMethod::Cloudflare,
            },
            match self.strategy.addr_family {
                AddrFamily::Ipv4 => IpAddrFamily::Ipv4Only,
                AddrFamily::Ipv6 => IpAddrFamily::Ipv6Only,
                AddrFamily::Ipv6ThenIpv4 => IpAddrFamily::Ipv6thenIpv4,
                AddrFamily::Ipv4ThenIpv6 => IpAddrFamily::Ipv4thenIpv6,
                AddrFamily::System => IpAddrFamily::System,
            },
            self.dns.dns_timeout,
            self.dns.dns_ttl,
        )
    }

    /// Whether to look up AS information, which the system resolver does not support.
    pub fn as_info(&self) -> bool {
        self.dns.dns_lookup_as_info && self.dns.dns_resolve_method != DnsMethod::System
    }

    pub fn max_addrs(&self) -> Option<usize> {
        Some(usize::from(self.tui.tui_max_addrs)).filter(|&n| n > 0)
    }

    /// Is the hop to be masked for privacy?
    pub fn is_hidden(&self, ttl: u8) -> bool {
        self.tui.tui_privacy_max_ttl >= Some(ttl)
    }

    /// Apply the same validation as trippy.
    pub fn validate(&self) -> anyhow::Result<()> {
        let s = &self.strategy;
        let ms = Duration::from_millis;
        if s.protocol != Protocol::Udp && s.multipath_strategy != Multipath::Classic {
            bail!("The paris and dublin multipath strategies need the UDP protocol");
        }
        if s.protocol != Protocol::Icmp && self.dns.dns_resolve_all {
            bail!("Tracing all resolved addresses is only possible with ICMP");
        }
        if s.interface.is_some() && s.source_address.is_some() {
            bail!("Only one of interface and source address may be given");
        }
        if s.first_ttl == 0 || s.max_ttl == 0 || s.first_ttl > s.max_ttl || s.max_ttl == 255 {
            bail!("The first and maximum TTL must be ordered and in the range 1 to 254");
        }
        if s.max_inflight == 0 {
            bail!("The number of in-flight probes must be greater than zero");
        }
        if !(ms(10)..=ms(100)).contains(&s.read_timeout) {
            bail!("The read timeout must be between 10ms and 100ms");
        }
        if !(ms(10)..=ms(1000)).contains(&s.grace_duration) {
            bail!("The grace duration must be between 10ms and 1s");
        }
        if s.min_round_duration > s.max_round_duration {
            bail!("The minimum round duration exceeds the maximum round duration");
        }
        let min_size = if s.addr_family == AddrFamily::Ipv4 {
            28
        } else {
            48
        };
        if !(min_size..=1024).contains(&s.packet_size) {
            bail!("The packet size must be between {min_size} and 1024");
        }
        Ok(())
    }

    fn ports(&self, trace_id: u16) -> anyhow::Result<Ports> {
        let s = &self.strategy;
        let check = |src: u16| {
            if src < 1024 {
                bail!("The source port must be at least 1024");
            }
            Ok(src)
        };
        Ok(match (s.protocol, s.source_port, s.target_port) {
            (Protocol::Icmp, _, _) => Ports::None,
            (Protocol::Udp, None, None) => Ports::FixedSrc(trace_id.max(1024)),
            (Protocol::Udp, Some(src), None) => Ports::FixedSrc(check(src)?),
            (Protocol::Tcp, None, None) => Ports::FixedDest(80),
            (Protocol::Tcp, Some(src), None) => Ports::FixedSrc(src),
            (_, None, Some(dest)) => Ports::FixedDest(dest),
            (Protocol::Udp, Some(src), Some(dest))
                if s.multipath_strategy != Multipath::Classic =>
            {
                Ports::FixedBoth(check(src)?, dest)
            }
            _ => bail!(
                "Only one of source and target port may be fixed, except for UDP with the paris or dublin strategy"
            ),
        })
    }

    pub fn trace_request(&self, target: IpAddr, trace_id: u16) -> anyhow::Result<TraceRequest> {
        self.validate()?;
        let s = &self.strategy;
        let millis = |d: Duration| u64::try_from(d.as_millis()).unwrap_or(u64::MAX);
        Ok(TraceRequest {
            target,
            source: s.source_address,
            interface: s.interface.clone(),
            protocol: s.protocol,
            multipath: s.multipath_strategy,
            ports: self.ports(trace_id)?,
            trace_id,
            packet_size: s.packet_size,
            payload_pattern: s.payload_pattern,
            tos: s.tos,
            icmp_extensions: s.icmp_extensions,
            read_timeout: millis(s.read_timeout),
            first_ttl: s.first_ttl,
            max_ttl: s.max_ttl,
            grace_duration: millis(s.grace_duration),
            max_inflight: s.max_inflight,
            initial_sequence: s.initial_sequence,
            min_round_duration: millis(s.min_round_duration),
            max_round_duration: millis(s.max_round_duration),
            max_samples: s.max_samples,
            // Like trippy, flows are only tracked for the strategies which can discover them.
            max_flows: match s.multipath_strategy {
                Multipath::Classic => 1,
                _ => s.max_flows,
            },
        })
    }
}

/// The layers which make up the effective settings.
#[derive(Debug, Default)]
pub struct Layers {
    file: Table,
    gui: Table,
    cli: Table,
}

impl Layers {
    pub fn load(config_file: Option<PathBuf>, cli: Table) -> anyhow::Result<Self> {
        let read = |path: PathBuf| -> anyhow::Result<Table> {
            std::fs::read_to_string(&path)
                .map_err(anyhow::Error::from)
                .and_then(|text| Ok(text.parse::<Table>()?))
                .with_context(|| format!("failed to read {}", path.display()))
        };
        let file = config_file
            .or_else(default_config_file)
            .map_or_else(|| Ok(Table::new()), read)?;
        let gui = Some(gui_settings_file())
            .filter(|path| path.exists())
            .map_or_else(|| Ok(Table::new()), read)?;
        Ok(Self { file, gui, cli })
    }

    /// Layers which consist of the given settings only.
    #[cfg(test)]
    pub fn from_cli(cli: Table) -> Self {
        Self {
            cli,
            ..Self::default()
        }
    }

    pub fn settings(&self) -> anyhow::Result<Settings> {
        let mut merged = self.file.clone();
        merge(&mut merged, &self.gui);
        merge(&mut merged, &self.cli);
        Settings::deserialize(Value::Table(merged)).map_err(|err| anyhow!("{err}"))
    }

    /// Change a setting from the GUI, or unset it, and remember it for the next start.
    pub fn set(&mut self, section: &str, key: &str, value: Option<Value>) -> anyhow::Result<()> {
        if let Some(Value::Table(table)) = self.cli.get_mut(section) {
            table.remove(key);
        }
        insert(&mut self.gui, section, key, value);
        self.save()
    }

    /// Forget all changes made in the GUI.
    pub fn reset(&mut self) -> anyhow::Result<()> {
        self.gui.clear();
        self.save()
    }

    fn save(&self) -> anyhow::Result<()> {
        let path = gui_settings_file();
        std::fs::create_dir_all(path.parent().expect("parent"))?;
        std::fs::write(&path, toml::to_string(&self.gui)?)
            .with_context(|| format!("failed to write {}", path.display()))
    }
}

/// Set a value in a section, creating the section as needed.
///
/// An unset optional value is stored as an empty string, which `merge` treats as "remove", so that
/// a value given in `trippy.toml` can be unset as well.
pub fn insert(table: &mut Table, section: &str, key: &str, value: Option<Value>) {
    let section = table
        .entry(section)
        .or_insert_with(|| Value::Table(Table::new()));
    if let Value::Table(section) = section {
        section.insert(
            key.into(),
            value.unwrap_or_else(|| Value::String(String::new())),
        );
    }
}

fn merge(base: &mut Table, over: &Table) {
    for (key, value) in over {
        match (base.get_mut(key), value) {
            (Some(Value::Table(base)), Value::Table(over)) => merge(base, over),
            (_, Value::String(text)) if text.is_empty() => {
                base.remove(key);
            }
            (_, Value::Table(over)) => {
                let mut table = Table::new();
                merge(&mut table, over);
                base.insert(key.clone(), Value::Table(table));
            }
            _ => {
                base.insert(key.clone(), value.clone());
            }
        }
    }
}

fn gui_settings_file() -> PathBuf {
    glib::user_config_dir().join("trippy-gtk/settings.toml")
}

/// Find the config file in the same locations, and the same order, as trippy.
fn default_config_file() -> Option<PathBuf> {
    [
        PathBuf::new(),
        glib::home_dir(),
        glib::user_config_dir(),
        glib::user_config_dir().join("trippy"),
    ]
    .into_iter()
    .flat_map(|dir| [dir.join("trippy.toml"), dir.join(".trippy.toml")])
    .find(|path| path.exists())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn layers(file: &str, gui: &str, cli: &str) -> Settings {
        Layers {
            file: file.parse().unwrap(),
            gui: gui.parse().unwrap(),
            cli: cli.parse().unwrap(),
        }
        .settings()
        .unwrap()
    }

    #[test]
    fn later_layers_win() {
        let s = layers(
            "[strategy]\nprotocol='udp'\nmax-ttl=20\nmin-round-duration='500ms'\n[theme-colors]\nbg-color='black'",
            "[strategy]\nmax-ttl=30",
            "[strategy]\nprotocol='tcp'",
        );
        assert_eq!(s.strategy.protocol, Protocol::Tcp);
        assert_eq!(s.strategy.max_ttl, 30);
        assert_eq!(s.strategy.min_round_duration, Duration::from_millis(500));
        assert_eq!(s.strategy.max_inflight, 24);
    }

    #[test]
    fn empty_string_unsets() {
        let s = layers(
            "[tui]\ngeoip-mmdb-file='/x'",
            "[tui]\ngeoip-mmdb-file=''",
            "",
        );
        assert_eq!(s.tui.geoip_mmdb_file, None);
        let s = layers("", "[strategy]\ntarget-port=''", "");
        assert_eq!(s.strategy.target_port, None);
    }

    #[test]
    fn choice_names_match_the_config_file() {
        for name in AddrFamily::NAMES {
            layers("", &format!("[strategy]\naddr-family='{name}'"), "");
        }
        for name in DnsMethod::NAMES {
            layers("", &format!("[dns]\ndns-resolve-method='{name}'"), "");
        }
        for (key, names) in [
            ("tui-address-mode", AddressMode::NAMES),
            ("tui-as-mode", AsMode::NAMES),
            ("tui-icmp-extension-mode", ExtensionMode::NAMES),
            ("tui-geoip-mode", GeoIpMode::NAMES),
        ] {
            for name in names {
                layers("", &format!("[tui]\n{key}='{name}'"), "");
            }
        }
    }

    #[test]
    fn ports_follow_trippy() {
        let ports = |text: &str| layers(&format!("[strategy]\n{text}"), "", "").ports(5000);
        assert_eq!(ports("protocol='icmp'").unwrap(), Ports::None);
        assert_eq!(ports("protocol='udp'").unwrap(), Ports::FixedSrc(5000));
        assert_eq!(ports("protocol='tcp'").unwrap(), Ports::FixedDest(80));
        assert!(ports("protocol='udp'\nsource-port=80").is_err());
        assert!(ports("protocol='udp'\nsource-port=2000\ntarget-port=53").is_err());
        assert_eq!(
            ports("protocol='udp'\nsource-port=2000\ntarget-port=53\nmultipath-strategy='paris'")
                .unwrap(),
            Ports::FixedBoth(2000, 53)
        );
    }
}
