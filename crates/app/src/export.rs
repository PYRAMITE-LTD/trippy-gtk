//! Saving the hops of a trace to a file.

use crate::columns;
use crate::format;
use crate::page::Page;
use crate::session::Session;
use itertools::Itertools;
use std::net::IpAddr;
use std::path::Path;
use trippy_gtk_protocol::Hop;

/// The content for a file, in the format given by its extension.
pub fn render(path: &Path, page: &Page, session: &Session) -> anyhow::Result<Vec<u8>> {
    let hops = page.hops();
    let extension = path.extension().and_then(|e| e.to_str()).unwrap_or("");
    match extension.to_ascii_lowercase().as_str() {
        "csv" => csv(&table(&hops, session)),
        "json" => json(&page.target, page.request().target, &hops, session),
        "md" => Ok(markdown(&table(&hops, session)).into_bytes()),
        _ => anyhow::bail!("The file name must end with .csv, .json or .md"),
    }
}

/// The visible columns, with a header.
fn table(hops: &[Hop], session: &Session) -> Vec<Vec<String>> {
    let settings = session.settings();
    // The status is shown as a colored dot, which has no meaning as text.
    let codes: Vec<_> = settings
        .tui
        .tui_custom_columns
        .chars()
        .filter(|&code| code != 't')
        .filter_map(columns::find)
        .collect();
    let header = codes
        .iter()
        .map(|column| column.title.to_string())
        .collect();
    std::iter::once(header)
        .chain(hops.iter().map(|hop| {
            codes
                .iter()
                .map(|column| columns::cell(column.code, hop, session).replace('\n', "; "))
                .collect()
        }))
        .collect()
}

fn csv(rows: &[Vec<String>]) -> anyhow::Result<Vec<u8>> {
    let mut writer = csv::Writer::from_writer(Vec::new());
    for row in rows {
        writer.write_record(row)?;
    }
    Ok(writer.into_inner()?)
}

fn markdown(rows: &[Vec<String>]) -> String {
    let line = |cells: &[String]| {
        format!(
            "| {} |\n",
            cells
                .iter()
                .map(|cell| cell.replace('|', "\\|"))
                .join(" | ")
        )
    };
    let separator = vec!["---".to_string(); rows[0].len()];
    line(&rows[0]) + &line(&separator) + &rows[1..].iter().map(|row| line(row)).join("")
}

fn json(name: &str, target: IpAddr, hops: &[Hop], session: &Session) -> anyhow::Result<Vec<u8>> {
    let settings = session.settings();
    let hops = hops
        .iter()
        .map(|hop| {
            let mut hop = hop.clone();
            if settings.is_hidden(hop.ttl) {
                hop.addrs.clear();
                hop.last_addr = None;
            }
            let hosts: Vec<_> = hop
                .addrs
                .iter()
                .map(|(addr, count)| {
                    let geo = session.geoip().lookup(*addr).unwrap_or_default();
                    let entry = format::dns_entry(*addr, session);
                    let position = geo.as_ref().and_then(|geo| geo.coordinates());
                    serde_json::json!({
                        "address": addr,
                        "responses": count,
                        "hostnames": entry.hostnames().collect::<Vec<_>>(),
                        "location": geo.map(|geo| geo.long_name()),
                        "latitude": position.map(|p| p.0),
                        "longitude": position.map(|p| p.1),
                    })
                })
                .collect();
            let mut value = serde_json::to_value(&hop)?;
            if let Some(object) = value.as_object_mut() {
                object.remove("addrs");
                object.insert("hosts".into(), hosts.into());
            }
            Ok(value)
        })
        .collect::<anyhow::Result<Vec<_>>>()?;
    let report = serde_json::json!({
        "target": { "name": name, "address": target },
        "hops": hops,
    });
    Ok(serde_json::to_vec_pretty(&report)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Layers;

    #[test]
    fn formats() {
        let rows = vec![
            vec!["#".to_string(), "Host".to_string()],
            vec!["1".to_string(), "a|b, c".to_string()],
        ];
        assert_eq!(csv(&rows).unwrap(), b"#,Host\n1,\"a|b, c\"\n");
        assert_eq!(
            markdown(&rows),
            "| # | Host |\n| --- | --- |\n| 1 | a\\|b, c |\n"
        );
    }

    #[test]
    fn json_masks_hidden_hops() {
        let config = "[tui]\ntui-privacy-max-ttl = 1".parse().unwrap();
        let session = Session::new(Layers::from_cli(config)).unwrap();
        let hop = |ttl, addr: IpAddr| Hop {
            ttl,
            recv: 1,
            addrs: vec![(addr, 1)],
            last_addr: Some(addr),
            ..Hop::default()
        };
        // Addresses for documentation, which have no names.
        let (a, b) = ([192, 0, 2, 1].into(), [192, 0, 2, 2].into());
        let text = json("example", b, &[hop(1, a), hop(2, b)], &session).unwrap();
        let value: serde_json::Value = serde_json::from_slice(&text).unwrap();
        assert_eq!(value["target"]["address"], "192.0.2.2");
        assert_eq!(value["hops"][0]["hosts"], serde_json::json!([]));
        assert!(value["hops"][0]["last_addr"].is_null());
        assert_eq!(value["hops"][1]["hosts"][0]["address"], "192.0.2.2");
    }
}
