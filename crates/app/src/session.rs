//! State shared by all windows and traces: settings, the DNS resolver and the `GeoIp` database.

use crate::config::{Layers, Settings};
use crate::geoip::GeoIpLookup;
use std::cell::RefCell;
use std::rc::Rc;
use toml::Value;
use trippy_dns::DnsResolver;

pub struct Session {
    layers: RefCell<Layers>,
    settings: RefCell<Rc<Settings>>,
    resolver: RefCell<Rc<DnsResolver>>,
    geoip: RefCell<Rc<GeoIpLookup>>,
    geoip_error: RefCell<Option<String>>,
    listeners: RefCell<Vec<Rc<dyn Fn()>>>,
}

impl Session {
    pub fn new(layers: Layers) -> anyhow::Result<Rc<Self>> {
        let settings = layers.settings()?;
        let (geoip, geoip_error) = open_geoip(&settings);
        Ok(Rc::new(Self {
            resolver: RefCell::new(Rc::new(DnsResolver::start(settings.dns_config())?)),
            layers: RefCell::new(layers),
            settings: RefCell::new(Rc::new(settings)),
            geoip: RefCell::new(Rc::new(geoip)),
            geoip_error: RefCell::new(geoip_error),
            listeners: RefCell::default(),
        }))
    }

    pub fn settings(&self) -> Rc<Settings> {
        self.settings.borrow().clone()
    }

    pub fn resolver(&self) -> Rc<DnsResolver> {
        self.resolver.borrow().clone()
    }

    pub fn geoip(&self) -> Rc<GeoIpLookup> {
        self.geoip.borrow().clone()
    }

    /// The reason why the configured `GeoIp` database could not be opened, if so.
    pub fn geoip_error(&self) -> Option<String> {
        self.geoip_error.borrow().clone()
    }

    /// Call a function whenever the settings change.
    pub fn connect_changed(&self, listener: impl Fn() + 'static) {
        self.listeners.borrow_mut().push(Rc::new(listener));
    }

    /// Change a setting and remember it.
    pub fn set(&self, section: &str, key: &str, value: Option<Value>) -> anyhow::Result<()> {
        self.layers.borrow_mut().set(section, key, value)?;
        self.reload()
    }

    /// Forget all settings made in the GUI.
    pub fn reset(&self) -> anyhow::Result<()> {
        self.layers.borrow_mut().reset()?;
        self.reload()
    }

    fn reload(&self) -> anyhow::Result<()> {
        let new = self.layers.borrow().settings()?;
        let old = self.settings();
        if new.tui.geoip_mmdb_file != old.tui.geoip_mmdb_file
            || new.tui.tui_locale != old.tui.tui_locale
        {
            let (geoip, error) = open_geoip(&new);
            self.geoip.replace(Rc::new(geoip));
            self.geoip_error.replace(error);
        }
        let dns_key = |s: &Settings| {
            let dns = &s.dns;
            let family = s.strategy.addr_family;
            (dns.dns_resolve_method, family, dns.dns_timeout, dns.dns_ttl)
        };
        if dns_key(&new) != dns_key(&old) {
            self.resolver
                .replace(Rc::new(DnsResolver::start(new.dns_config())?));
        } else if new.as_info() != old.as_info() {
            // Cached entries were resolved without AS information, or have it needlessly.
            self.resolver().flush();
        }
        self.settings.replace(Rc::new(new));
        let listeners = self.listeners.borrow().clone();
        for listener in listeners {
            listener();
        }
        Ok(())
    }
}

fn open_geoip(settings: &Settings) -> (GeoIpLookup, Option<String>) {
    let locale = settings
        .tui
        .tui_locale
        .clone()
        .or_else(sys_locale::get_locale)
        .map_or_else(|| "en".to_string(), |locale| language(&locale));
    match &settings.tui.geoip_mmdb_file {
        None => (GeoIpLookup::empty(), None),
        Some(path) => match GeoIpLookup::from_file(path, locale) {
            Ok(lookup) => (lookup, None),
            Err(err) => (
                GeoIpLookup::empty(),
                Some(format!("Cannot open the GeoIP database: {err:#}")),
            ),
        },
    }
}

/// The language part of a locale such as `de-DE` or `de_DE.UTF-8`.
fn language(locale: &str) -> String {
    locale
        .split(['-', '_', '.'])
        .next()
        .unwrap_or("en")
        .to_string()
}
