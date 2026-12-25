//! `GeoIp` lookup, taken from `trippy-tui` so that both programs support the same databases and
//! show the same locations.

use anyhow::Context;
use itertools::Itertools;
use maxminddb::Reader;
use std::cell::RefCell;
use std::collections::HashMap;
use std::net::IpAddr;
use std::path::Path;
use std::rc::Rc;
use std::str::FromStr;

#[derive(Debug, Clone, Default)]
pub struct GeoIpCity {
    latitude: Option<f64>,
    longitude: Option<f64>,
    accuracy_radius: Option<u16>,
    city: Option<String>,
    subdivision: Option<String>,
    subdivision_code: Option<String>,
    country: Option<String>,
    country_code: Option<String>,
    continent: Option<String>,
}

impl GeoIpCity {
    pub fn short_name(&self) -> String {
        [
            self.city.as_ref(),
            self.subdivision_code.as_ref(),
            self.country_code.as_ref(),
        ]
        .into_iter()
        .flatten()
        .join(", ")
    }

    pub fn long_name(&self) -> String {
        [
            self.city.as_ref(),
            self.subdivision.as_ref(),
            self.country.as_ref(),
            self.continent.as_ref(),
        ]
        .into_iter()
        .flatten()
        .join(", ")
    }

    pub fn location(&self) -> String {
        format!(
            "{}, {} (~{}km)",
            self.latitude.unwrap_or_default(),
            self.longitude.unwrap_or_default(),
            self.accuracy_radius.unwrap_or_default(),
        )
    }

    pub const fn coordinates(&self) -> Option<(f64, f64, u16)> {
        match (self.latitude, self.longitude, self.accuracy_radius) {
            (Some(lat), Some(long), Some(radius)) => Some((lat, long, radius)),
            _ => None,
        }
    }
}

mod ipinfo {
    use serde::{Deserialize, Serialize};
    use serde_with::serde_as;

    /// The legacy `IPinfo` mmdb database format.
    ///
    /// Support both the "IP to Geolocation Extended" and "IP to Country + ASN" database formats.
    ///
    /// IP to Geolocation Extended Database:
    /// See <https://ipinfo.io/developers/ip-to-geolocation-extended/>
    ///
    /// IP to Country + ASN Database;
    /// See <https://ipinfo.io/developers/ip-to-country-asn-database/>
    #[serde_as]
    #[derive(Debug, Serialize, Deserialize)]
    pub struct IpInfoGeoIpLegacy {
        /// "42.48948"
        #[serde(default)]
        #[serde_as(as = "serde_with::NoneAsEmptyString")]
        pub latitude: Option<String>,
        /// "-83.14465"
        #[serde(default)]
        #[serde_as(as = "serde_with::NoneAsEmptyString")]
        pub longitude: Option<String>,
        /// "500"
        #[serde(default)]
        #[serde_as(as = "serde_with::NoneAsEmptyString")]
        pub radius: Option<String>,
        /// "Royal Oak"
        #[serde(default)]
        #[serde_as(as = "serde_with::NoneAsEmptyString")]
        pub city: Option<String>,
        /// "Michigan"
        #[serde(default)]
        #[serde_as(as = "serde_with::NoneAsEmptyString")]
        pub region: Option<String>,
        /// "48067"
        #[serde(default)]
        #[serde_as(as = "serde_with::NoneAsEmptyString")]
        pub postal_code: Option<String>,
        /// "US"
        #[serde(default)]
        #[serde_as(as = "serde_with::NoneAsEmptyString")]
        pub country: Option<String>,
        /// "Japan"
        #[serde(default)]
        #[serde_as(as = "serde_with::NoneAsEmptyString")]
        pub country_name: Option<String>,
        /// "Asia"
        #[serde(default)]
        #[serde_as(as = "serde_with::NoneAsEmptyString")]
        pub continent_name: Option<String>,
    }

    /// The `IPinfo` mmdb database format.
    ///
    /// Support the "Lite", "Core", "Plus" and "IP to Geolocation Database"
    /// database formats.
    ///
    /// Lite Database:
    /// See <https://ipinfo.io/developers/ipinfo-lite-database>
    ///
    /// Core Database:
    /// See <https://ipinfo.io/developers/ipinfo-core-database>
    ///
    /// Plus Database:
    /// See <https://ipinfo.io/developers/ipinfo-plus-database>
    ///
    /// IP to Geolocation Database:
    /// See <https://ipinfo.io/developers/ip-to-geolocation-database>
    #[serde_as]
    #[derive(Debug, Serialize, Deserialize)]
    pub struct IpInfoGeoIp {
        /// 42.48948
        #[serde(default)]
        pub latitude: Option<f64>,
        /// -83.14465
        #[serde(default)]
        pub longitude: Option<f64>,
        /// 500
        #[serde(default)]
        pub radius: Option<i64>,
        /// "Royal Oak"
        #[serde(default)]
        #[serde_as(as = "serde_with::NoneAsEmptyString")]
        pub city: Option<String>,
        /// "Michigan"
        #[serde(default)]
        #[serde_as(as = "serde_with::NoneAsEmptyString")]
        pub region: Option<String>,
        /// "MI"
        #[serde(default)]
        #[serde_as(as = "serde_with::NoneAsEmptyString")]
        pub region_code: Option<String>,
        /// "48067"
        #[serde(default)]
        #[serde_as(as = "serde_with::NoneAsEmptyString")]
        pub postal_code: Option<String>,
        /// "US"
        #[serde(default)]
        #[serde_as(as = "serde_with::NoneAsEmptyString")]
        pub country_code: Option<String>,
        /// "Japan"
        #[serde(default)]
        #[serde_as(as = "serde_with::NoneAsEmptyString")]
        pub country: Option<String>,
        /// "Asia"
        #[serde(default)]
        #[serde_as(as = "serde_with::NoneAsEmptyString")]
        pub continent: Option<String>,
    }

    /// The `IPinfo` database format.
    ///
    /// See <https://community.ipinfo.io/t/migrating-from-ipinfo-country-asn-legacy-to-ipinfo-lite-mmdb-version/7268>
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub(super) enum DatabaseFormat {
        /// The legacy `IPinfo` database format.
        Legacy,
        /// The current `IPinfo` database format.
        Current,
    }

    impl TryFrom<&str> for DatabaseFormat {
        type Error = ();

        fn try_from(database_type: &str) -> Result<Self, Self::Error> {
            let Some(database_type) = database_type.strip_prefix("ipinfo ") else {
                return Err(());
            };
            let database_name = database_type
                .strip_suffix("_sample.mmdb")
                .or_else(|| database_type.strip_suffix(".mmdb"))
                .unwrap_or(database_type);
            match database_name {
                "generic_country_free_country_asn" | "extended_location_v2" => Ok(Self::Legacy),
                _ => Ok(Self::Current),
            }
        }
    }
}

impl From<ipinfo::IpInfoGeoIpLegacy> for GeoIpCity {
    fn from(value: ipinfo::IpInfoGeoIpLegacy) -> Self {
        Self {
            latitude: value.latitude.and_then(|val| f64::from_str(&val).ok()),
            longitude: value.longitude.and_then(|val| f64::from_str(&val).ok()),
            accuracy_radius: value.radius.and_then(|val| u16::from_str(&val).ok()),
            city: value.city,
            subdivision: value.region,
            subdivision_code: value.postal_code,
            country: value.country_name,
            country_code: value.country,
            continent: value.continent_name,
        }
    }
}

impl From<ipinfo::IpInfoGeoIp> for GeoIpCity {
    fn from(value: ipinfo::IpInfoGeoIp) -> Self {
        Self {
            latitude: value.latitude,
            longitude: value.longitude,
            accuracy_radius: value.radius.and_then(|radius| u16::try_from(radius).ok()),
            city: value.city,
            subdivision: value.region,
            subdivision_code: value.region_code,
            country: value.country,
            country_code: value.country_code,
            continent: value.continent,
        }
    }
}

impl From<(maxminddb::geoip2::City<'_>, &str)> for GeoIpCity {
    fn from((value, locale): (maxminddb::geoip2::City<'_>, &str)) -> Self {
        let city = localized_name(&value.city.names, locale);
        let subdivision = value
            .subdivisions
            .first()
            .and_then(|c| localized_name(&c.names, locale));
        let subdivision_code = value
            .subdivisions
            .first()
            .and_then(|c| c.iso_code.as_ref().map(ToString::to_string));
        let country = localized_name(&value.country.names, locale);
        let country_code = value.country.iso_code.map(ToString::to_string);
        let continent = localized_name(&value.continent.names, locale);
        let latitude = value.location.latitude;
        let longitude = value.location.longitude;
        let accuracy_radius = value.location.accuracy_radius;
        Self {
            latitude,
            longitude,
            accuracy_radius,
            city,
            subdivision,
            subdivision_code,
            country,
            country_code,
            continent,
        }
    }
}

/// The fallback locale.
///
/// The `MaxMind` support documentation says:
///
/// > Our geolocation name data includes the names of the continent, country, city, and
/// > subdivisions of the location of the IP address. We include the country names in
/// > English, Simplified Chinese, Spanish, Brazilian Portuguese, Russian, Japanese, French,
/// > and German.
/// >
/// > Please note: Not every place name is always available in each language. We recommend checking
/// > English names as a default for cases where a localized name is not available in your preferred
/// > language.
const FALLBACK_LOCALE: &str = "en";

/// Alias for a cache of `GeoIp` data.
type Cache = RefCell<HashMap<IpAddr, Option<Rc<GeoIpCity>>>>;

/// Lookup `GeoIpCity` data form an `IpAddr`.
#[derive(Debug)]
pub struct GeoIpLookup {
    reader: Option<Reader<Vec<u8>>>,
    cache: Cache,
    locale: String,
}

impl GeoIpLookup {
    /// Create a new `GeoIpLookup` from a `MaxMind` DB file.
    pub fn from_file<P: AsRef<Path>>(path: P, locale: String) -> anyhow::Result<Self> {
        let reader =
            Reader::open_readfile(path.as_ref()).context(format!("{}", path.as_ref().display()))?;
        Ok(Self {
            reader: Some(reader),
            cache: RefCell::new(HashMap::new()),
            locale,
        })
    }

    /// Create a `GeoIpLookup` that returns `None` for all `IpAddr` lookups.
    pub fn empty() -> Self {
        Self {
            reader: None,
            cache: RefCell::new(HashMap::new()),
            locale: FALLBACK_LOCALE.to_string(),
        }
    }

    /// Is there a database to look up addresses in?
    pub const fn is_enabled(&self) -> bool {
        self.reader.is_some()
    }

    /// Lookup an `GeoIpCity` for an `IpAddr`.
    ///
    /// If an entry is found it is cached and returned, otherwise None is returned.
    pub fn lookup(&self, addr: IpAddr) -> anyhow::Result<Option<Rc<GeoIpCity>>> {
        if let Some(reader) = &self.reader {
            if let Some(geo) = self.cache.borrow().get(&addr) {
                return Ok(geo.clone());
            }
            let lookup_result = reader.lookup(addr)?;
            let city_data =
                match ipinfo::DatabaseFormat::try_from(reader.metadata().database_type.as_ref())
                    .ok()
                {
                    Some(ipinfo::DatabaseFormat::Legacy) => lookup_result
                        .decode::<ipinfo::IpInfoGeoIpLegacy>()?
                        .map(GeoIpCity::from),
                    Some(ipinfo::DatabaseFormat::Current) => lookup_result
                        .decode::<ipinfo::IpInfoGeoIp>()?
                        .map(GeoIpCity::from),
                    None => lookup_result
                        .decode::<maxminddb::geoip2::City<'_>>()?
                        .map(|city| GeoIpCity::from((city, self.locale.as_ref()))),
                };
            let cached = city_data.map(Rc::new);
            self.cache.borrow_mut().insert(addr, cached.clone());
            Ok(cached)
        } else {
            Ok(None)
        }
    }
}

fn localized_name(names: &maxminddb::geoip2::Names<'_>, locale: &str) -> Option<String> {
    lookup_locale(names, locale)
        .or_else(|| lookup_locale(names, FALLBACK_LOCALE))
        .map(ToString::to_string)
}

/// Map a Trippy locale code to the closest `maxminddb` locale field.
///
/// - `pt*` (e.g. `pt`, `pt-BR`, `pt-PT`) use `brazilian_portuguese`
/// - `zh*` (e.g. `zh`, `zh-TW`) use `simplified_chinese`
/// - Other languages that are supported map directly (`en`, `de`, `es`, `fr`, `ja`, `ru`).
fn lookup_locale<'a>(names: &maxminddb::geoip2::Names<'a>, code: &str) -> Option<&'a str> {
    if code.starts_with("pt") {
        names.brazilian_portuguese
    } else if code.starts_with("zh") {
        names.simplified_chinese
    } else {
        match code {
            "de" => names.german,
            "en" => names.english,
            "es" => names.spanish,
            "fr" => names.french,
            "ja" => names.japanese,
            "ru" => names.russian,
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lookup(file: &str, addr: &str) -> GeoIpCity {
        let path = format!(
            "{}/../../../trippy/crates/trippy-tui/tests/resources/ipinfo/{file}",
            env!("CARGO_MANIFEST_DIR")
        );
        let lookup = GeoIpLookup::from_file(path, "en".into()).unwrap();
        lookup
            .lookup(addr.parse().unwrap())
            .unwrap()
            .unwrap()
            .as_ref()
            .clone()
    }

    #[test]
    fn country_database_has_no_coordinates() {
        let geo = lookup("ip_country_asn_sample.mmdb", "1.0.0.0");
        assert_eq!(geo.long_name(), "Australia, Oceania");
        assert_eq!(geo.short_name(), "AU");
        assert_eq!(geo.coordinates(), None);
    }

    #[test]
    fn maxmind_coordinates_need_a_radius() {
        let mut geo = GeoIpCity {
            latitude: Some(1.5),
            longitude: Some(2.5),
            ..GeoIpCity::default()
        };
        assert_eq!(geo.coordinates(), None);
        geo.accuracy_radius = Some(20);
        assert_eq!(geo.coordinates(), Some((1.5, 2.5, 20)));
        assert_eq!(geo.location(), "1.5, 2.5 (~20km)");
    }
}
