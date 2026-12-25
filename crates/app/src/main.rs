//! A native GTK front end for trippy.

mod charts;
mod columns;
mod config;
mod export;
mod format;
mod geoip;
mod keys;
mod map;
mod page;
mod prefs;
mod session;
mod table;
mod trace;
mod window;

use clap::Parser;
use clap::builder::PossibleValuesParser;
use config::{AddrFamily, AddressMode, DnsMethod, GeoIpMode, Layers};
use gtk::prelude::*;
use gtk::{gio, glib};
use session::Session;
use std::path::PathBuf;
use std::rc::Rc;
use toml::Table;

pub const APP_ID: &str = "io.github.trippy_gtk.TrippyGtk";

/// Trace the route to hosts and show it on a world map.
///
/// The options have the same meaning as those of `trip`, and take precedence over `trippy.toml`.
#[derive(Parser, Debug)]
#[command(version)]
struct Args {
    /// Host names and IP addresses to trace
    targets: Vec<String>,

    /// Config file, instead of the default `trippy.toml`
    #[arg(short = 'c', long)]
    config_file: Option<PathBuf>,

    /// The MaxMind or IPinfo mmdb file for GeoIP lookups
    #[arg(short = 'G', long)]
    geoip_mmdb_file: Option<PathBuf>,

    /// How to show GeoIP information in the table
    #[arg(long, value_parser = PossibleValuesParser::new(GeoIpMode::NAMES))]
    tui_geoip_mode: Option<String>,

    /// Tracing protocol
    #[arg(short, long, value_parser = PossibleValuesParser::new(prefs::PROTOCOLS))]
    protocol: Option<String>,

    /// Trace using the UDP protocol
    #[arg(long, conflicts_with_all = ["protocol", "tcp"])]
    udp: bool,

    /// Trace using the TCP protocol
    #[arg(long, conflicts_with = "protocol")]
    tcp: bool,

    /// The address family
    #[arg(short = 'F', long, value_parser = PossibleValuesParser::new(AddrFamily::NAMES))]
    addr_family: Option<String>,

    /// Use IPv4 only
    #[arg(short = '4', long, conflicts_with_all = ["addr_family", "ipv6"])]
    ipv4: bool,

    /// Use IPv6 only
    #[arg(short = '6', long, conflicts_with = "addr_family")]
    ipv6: bool,

    /// The target port (TCP and UDP only)
    #[arg(short = 'P', long)]
    target_port: Option<u16>,

    /// The source port (TCP and UDP only)
    #[arg(short = 'S', long)]
    source_port: Option<u16>,

    /// The source IP address
    #[arg(short = 'A', long)]
    source_address: Option<std::net::IpAddr>,

    /// The network interface
    #[arg(short = 'I', long)]
    interface: Option<String>,

    /// The multipath strategy (UDP only)
    #[arg(short = 'R', long, value_parser = PossibleValuesParser::new(prefs::STRATEGIES))]
    multipath_strategy: Option<String>,

    /// The minimum duration of every round, such as `1s`
    #[arg(short = 'i', long)]
    min_round_duration: Option<String>,

    /// The maximum duration of every round, such as `1s`
    #[arg(short = 'T', long)]
    max_round_duration: Option<String>,

    /// The TTL to start from
    #[arg(short = 'f', long)]
    first_ttl: Option<u8>,

    /// The maximum number of hops
    #[arg(short = 't', long)]
    max_ttl: Option<u8>,

    /// Parse ICMP extensions
    #[arg(short = 'e', long)]
    icmp_extensions: bool,

    /// How to perform DNS queries
    #[arg(short = 'r', long, value_parser = PossibleValuesParser::new(DnsMethod::NAMES))]
    dns_resolve_method: Option<String>,

    /// Trace all addresses which a host name resolves to
    #[arg(short = 'y', long)]
    dns_resolve_all: bool,

    /// Look up autonomous system (AS) information
    #[arg(short = 'z', long)]
    dns_lookup_as_info: bool,

    /// How to show addresses
    #[arg(short = 'a', long, value_parser = PossibleValuesParser::new(AddressMode::NAMES))]
    tui_address_mode: Option<String>,
}

impl Args {
    /// The given options as a layer of settings.
    fn to_table(&self) -> Table {
        let mut table = Table::new();
        let mut set = |section: &str, key: &str, value: Option<toml::Value>| {
            if value.is_some() {
                config::insert(&mut table, section, key, value);
            }
        };
        let text = |value: &Option<String>| value.clone().map(Into::into);
        let number = |value: Option<u16>| value.map(|v| i64::from(v).into());
        let flag = |value: bool| value.then(|| true.into());
        set("strategy", "protocol", text(&self.protocol));
        set("strategy", "protocol", self.udp.then(|| "udp".into()));
        set("strategy", "protocol", self.tcp.then(|| "tcp".into()));
        set("strategy", "addr-family", text(&self.addr_family));
        set("strategy", "addr-family", self.ipv4.then(|| "ipv4".into()));
        set("strategy", "addr-family", self.ipv6.then(|| "ipv6".into()));
        set("strategy", "target-port", number(self.target_port));
        set("strategy", "source-port", number(self.source_port));
        let source = self.source_address.map(|addr| addr.to_string().into());
        set("strategy", "source-address", source);
        set("strategy", "interface", text(&self.interface));
        set(
            "strategy",
            "multipath-strategy",
            text(&self.multipath_strategy),
        );
        set(
            "strategy",
            "min-round-duration",
            text(&self.min_round_duration),
        );
        set(
            "strategy",
            "max-round-duration",
            text(&self.max_round_duration),
        );
        set(
            "strategy",
            "first-ttl",
            number(self.first_ttl.map(Into::into)),
        );
        set("strategy", "max-ttl", number(self.max_ttl.map(Into::into)));
        set("strategy", "icmp-extensions", flag(self.icmp_extensions));
        set("dns", "dns-resolve-method", text(&self.dns_resolve_method));
        set("dns", "dns-resolve-all", flag(self.dns_resolve_all));
        set("dns", "dns-lookup-as-info", flag(self.dns_lookup_as_info));
        set("tui", "tui-address-mode", text(&self.tui_address_mode));
        set("tui", "tui-geoip-mode", text(&self.tui_geoip_mode));
        let mmdb = self.geoip_mmdb_file.as_ref();
        let mmdb = mmdb.map(|path| path.to_string_lossy().into_owned().into());
        set("tui", "geoip-mmdb-file", mmdb);
        table
    }
}

fn main() -> anyhow::Result<glib::ExitCode> {
    let args = Args::parse();
    let session = Session::new(Layers::load(args.config_file.clone(), args.to_table())?)?;
    let targets = Rc::new(args.targets);
    let app = gtk::Application::builder()
        .application_id(APP_ID)
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.connect_startup(|_| {
        glib::set_application_name("Trippy");
        let css = gtk::CssProvider::new();
        css.load_from_string(include_str!("style.css"));
        if let Some(display) = gtk::gdk::Display::default() {
            gtk::style_context_add_provider_for_display(
                &display,
                &css,
                gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
            );
        }
    });
    app.connect_activate(move |app| {
        let window = window::Window::new(app, &session);
        window.present();
        window.start_traces(targets.to_vec());
    });
    // The arguments were parsed already.
    Ok(app.run_with_args::<&str>(&[]))
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::CommandFactory;

    #[test]
    fn arguments() {
        Args::command().debug_assert();
        let args = Args::parse_from([
            "trippy-gtk",
            "--udp",
            "-R",
            "dublin",
            "-t",
            "9",
            "a.example",
        ]);
        let table = args.to_table();
        let strategy = table["strategy"].as_table().unwrap();
        assert_eq!(strategy["protocol"].as_str(), Some("udp"));
        assert_eq!(strategy["multipath-strategy"].as_str(), Some("dublin"));
        assert_eq!(strategy["max-ttl"].as_integer(), Some(9));
        assert_eq!(strategy.len(), 3);
        assert_eq!(args.targets, ["a.example"]);
    }
}
