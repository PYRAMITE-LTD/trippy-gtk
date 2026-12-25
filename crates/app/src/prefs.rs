//! The preferences and help windows.

use crate::columns::{self, COLUMNS};
use crate::config::{
    self, AddrFamily, AddressMode, AsMode, DnsMethod, ExtensionMode, GeoIpMode, Settings,
};
use crate::keys;
use crate::session::Session;
use gtk::prelude::*;
use gtk::{gio, glib};
use std::rc::Rc;
use toml::Value;

pub const PROTOCOLS: &[&str] = &["icmp", "udp", "tcp"];
pub const STRATEGIES: &[&str] = &["classic", "paris", "dublin"];

/// A tab of settings, with a grid of labels and controls.
struct Tab {
    grid: gtk::Grid,
    rows: i32,
    session: Rc<Session>,
    error: gtk::Label,
}

type Getter<T> = fn(&Settings) -> T;

impl Tab {
    fn new(
        notebook: &gtk::Notebook,
        title: &str,
        session: &Rc<Session>,
        error: &gtk::Label,
    ) -> Self {
        let grid = gtk::Grid::builder()
            .column_spacing(18)
            .row_spacing(8)
            .margin_top(16)
            .margin_bottom(16)
            .margin_start(18)
            .margin_end(18)
            .build();
        notebook.append_page(
            &gtk::ScrolledWindow::builder()
                .hscrollbar_policy(gtk::PolicyType::Never)
                .child(&grid)
                .build(),
            Some(&gtk::Label::new(Some(title))),
        );
        Self {
            grid,
            rows: 0,
            session: session.clone(),
            error: error.clone(),
        }
    }

    fn note(&mut self, text: &str) {
        let label = gtk::Label::builder()
            .label(text)
            .wrap(true)
            .xalign(0.0)
            .css_classes(["dim-label"])
            .build();
        self.grid.attach(&label, 0, self.rows, 2, 1);
        self.rows += 1;
    }

    fn row(&mut self, title: &str, control: &(impl IsA<gtk::Widget> + IsA<gtk::Accessible>)) {
        let label = gtk::Label::builder().label(title).xalign(0.0).build();
        control.set_hexpand(true);
        control.update_property(&[gtk::accessible::Property::Label(title)]);
        self.grid.attach(&label, 0, self.rows, 1, 1);
        self.grid.attach(control, 1, self.rows, 1, 1);
        self.rows += 1;
    }

    /// A function which stores a setting, and shows an error should that fail.
    fn setter(
        &self,
        section: &'static str,
        key: &'static str,
    ) -> impl Fn(Option<Value>) + Clone + 'static {
        let (session, error) = (self.session.clone(), self.error.clone());
        move |value| show_result(&error, session.set(section, key, value))
    }

    fn choice(
        &mut self,
        title: &str,
        (section, key): (&'static str, &'static str),
        names: &'static [&'static str],
        get: Getter<usize>,
    ) {
        let control = gtk::DropDown::from_strings(names);
        control.set_selected(get(&self.session.settings()) as u32);
        let set = self.setter(section, key);
        control.connect_selected_notify(move |control| {
            set(Some(names[control.selected() as usize].into()));
        });
        self.row(title, &control);
    }

    fn switch(
        &mut self,
        title: &str,
        (section, key): (&'static str, &'static str),
        get: Getter<bool>,
    ) {
        let control = gtk::Switch::builder()
            .halign(gtk::Align::Start)
            .active(get(&self.session.settings()))
            .build();
        let set = self.setter(section, key);
        control.connect_active_notify(move |control| set(Some(control.is_active().into())));
        self.row(title, &control);
    }

    fn number(
        &mut self,
        title: &str,
        (section, key): (&'static str, &'static str),
        (min, max): (u32, u32),
        get: Getter<usize>,
    ) {
        let control = gtk::SpinButton::with_range(min.into(), max.into(), 1.0);
        control.set_value(get(&self.session.settings()) as f64);
        control.set_halign(gtk::Align::Start);
        let set = self.setter(section, key);
        control.connect_value_changed(move |control| {
            set(Some(i64::from(control.value_as_int()).into()));
        });
        self.row(title, &control);
    }

    /// A text field, applied when done editing. Empty text unsets the value.
    fn text(
        &mut self,
        title: &str,
        (section, key): (&'static str, &'static str),
        placeholder: &str,
        get: Getter<String>,
        parse: fn(&str) -> anyhow::Result<Value>,
    ) -> gtk::Entry {
        let control = gtk::Entry::builder()
            .text(get(&self.session.settings()))
            .placeholder_text(placeholder)
            .build();
        let (set, session, error) = (
            self.setter(section, key),
            self.session.clone(),
            self.error.clone(),
        );
        let apply = move |control: &gtk::Entry| {
            let text = control.text();
            let text = text.trim();
            if text == get(&session.settings()) {
                return;
            }
            if text.is_empty() {
                set(None);
            } else {
                match parse(text) {
                    Ok(value) => set(Some(value)),
                    Err(err) => show_result(&error, Err(err)),
                }
            }
        };
        control.connect_activate(apply.clone());
        let focus = gtk::EventControllerFocus::new();
        let weak = control.downgrade();
        focus.connect_leave(move |_| {
            if let Some(control) = weak.upgrade() {
                apply(&control);
            }
        });
        control.add_controller(focus);
        self.row(title, &control);
        control
    }
}

fn show_result(error: &gtk::Label, result: anyhow::Result<()>) {
    let text = result.err().map(|err| format!("{err:#}"));
    error.set_visible(text.is_some());
    error.set_text(text.as_deref().unwrap_or(""));
}

fn duration_value(text: &str) -> anyhow::Result<Value> {
    config::parse_duration(text)?;
    Ok(text.into())
}

fn millis(duration: std::time::Duration) -> String {
    format!("{}ms", duration.as_millis())
}

fn port_value(text: &str) -> anyhow::Result<Value> {
    Ok(i64::from(text.parse::<u16>()?).into())
}

fn address_value(text: &str) -> anyhow::Result<Value> {
    Ok(text.parse::<std::net::IpAddr>()?.to_string().into())
}

fn string_value(text: &str) -> anyhow::Result<Value> {
    Ok(text.into())
}

fn optional(value: Option<impl ToString>) -> String {
    value.map(|v| v.to_string()).unwrap_or_default()
}

pub fn show_preferences(parent: &gtk::ApplicationWindow, session: &Rc<Session>) {
    let window = gtk::Window::builder()
        .title("Preferences")
        .transient_for(parent)
        .modal(true)
        .default_width(620)
        .default_height(620)
        .build();
    close_on_escape(&window);
    let content = gtk::Box::new(gtk::Orientation::Vertical, 0);
    let notebook = gtk::Notebook::builder().vexpand(true).build();
    let error = gtk::Label::builder()
        .wrap(true)
        .xalign(0.0)
        .visible(false)
        .css_classes(["banner"])
        .build();
    let tab = |title| Tab::new(&notebook, title, session, &error);
    display_tab(tab("Display"));
    geoip_tab(tab("GeoIP and Map"), &window);
    columns_tab(&tab("Columns"));
    tracing_tab(tab("Tracing"));
    dns_tab(tab("DNS"));

    let reset = gtk::Button::with_label("Reset to trippy.toml");
    reset.set_tooltip_text(Some("Forget all changes made in this program"));
    reset.connect_clicked({
        let (session, window, parent) = (session.clone(), window.clone(), parent.clone());
        move |_| match session.reset() {
            Ok(()) => {
                window.close();
                show_preferences(&parent, &session);
            }
            Err(err) => eprintln!("{err:#}"),
        }
    });
    let close = gtk::Button::with_label("Close");
    close.connect_clicked({
        let window = window.clone();
        move |_| window.close()
    });
    let buttons = gtk::Box::builder()
        .spacing(8)
        .margin_top(10)
        .margin_bottom(10)
        .margin_start(12)
        .margin_end(12)
        .build();
    reset.set_hexpand(true);
    reset.set_halign(gtk::Align::Start);
    buttons.append(&reset);
    buttons.append(&close);
    content.append(&notebook);
    content.append(&error);
    content.append(&buttons);
    window.set_child(Some(&content));
    window.present();
}

fn display_tab(mut tab: Tab) {
    tab.choice(
        "Addresses",
        ("tui", "tui-address-mode"),
        AddressMode::NAMES,
        |s| s.tui.tui_address_mode as usize,
    );
    tab.choice(
        "AS information",
        ("tui", "tui-as-mode"),
        AsMode::NAMES,
        |s| s.tui.tui_as_mode as usize,
    );
    tab.choice(
        "ICMP extensions",
        ("tui", "tui-icmp-extension-mode"),
        ExtensionMode::NAMES,
        |s| s.tui.tui_icmp_extension_mode as usize,
    );
    tab.number(
        "Addresses per hop (0: all)",
        ("tui", "tui-max-addrs"),
        (0, 255),
        |s| s.tui.tui_max_addrs.into(),
    );
    tab.text(
        "Hide hops up to TTL",
        ("tui", "tui-privacy-max-ttl"),
        "none",
        |s| optional(s.tui.tui_privacy_max_ttl),
        |text| Ok(i64::from(text.parse::<u8>()?).into()),
    );
    tab.note("Hidden hops are left out of the map, and their addresses are masked. The source address is hidden as well.");
}

fn geoip_tab(mut tab: Tab, window: &gtk::Window) {
    let entry = tab.text(
        "GeoIP database",
        ("tui", "geoip-mmdb-file"),
        "MaxMind GeoLite2 City or IPinfo mmdb file",
        |s| optional(s.tui.geoip_mmdb_file.clone()),
        string_value,
    );
    let browse = gtk::Button::builder()
        .label("Choose File…")
        .halign(gtk::Align::Start)
        .build();
    tab.row("", &browse);
    browse.connect_clicked({
        let window = window.clone();
        move |_| {
            let filter = gtk::FileFilter::new();
            filter.set_name(Some("GeoIP databases (*.mmdb)"));
            filter.add_pattern("*.mmdb");
            let filters = gio::ListStore::from_iter([filter]);
            let dialog = gtk::FileDialog::builder()
                .title("Choose a GeoIP Database")
                .filters(&filters)
                .build();
            let entry = entry.clone();
            dialog.open(Some(&window), gio::Cancellable::NONE, move |result| {
                if let Some(path) = result.ok().and_then(|file| file.path()) {
                    entry.set_text(&path.to_string_lossy());
                    entry.emit_activate();
                }
            });
        }
    });
    tab.choice(
        "Location in the table",
        ("tui", "tui-geoip-mode"),
        GeoIpMode::NAMES,
        |s| s.tui.tui_geoip_mode as usize,
    );
    tab.note("Databases without coordinates, such as IPinfo Lite, only provide names for the table. The map needs coordinates.");
    tab.switch("Animate the route", ("gui", "animate"), |s| s.gui.animate);
    tab.switch("Day and night", ("gui", "day-night"), |s| s.gui.day_night);
    tab.switch("Place names", ("gui", "labels"), |s| s.gui.labels);
}

fn tracing_tab(mut tab: Tab) {
    const S: &str = "strategy";
    tab.note("These settings apply to new traces.");
    tab.choice("Protocol", (S, "protocol"), PROTOCOLS, |s| {
        s.strategy.protocol as usize
    });
    tab.choice(
        "Multipath strategy (UDP)",
        (S, "multipath-strategy"),
        STRATEGIES,
        |s| s.strategy.multipath_strategy as usize,
    );
    tab.choice(
        "Address family",
        (S, "addr-family"),
        AddrFamily::NAMES,
        |s| s.strategy.addr_family as usize,
    );
    tab.text(
        "Target port (TCP and UDP)",
        (S, "target-port"),
        "automatic",
        |s| optional(s.strategy.target_port),
        port_value,
    );
    tab.text(
        "Source port (TCP and UDP)",
        (S, "source-port"),
        "automatic",
        |s| optional(s.strategy.source_port),
        port_value,
    );
    tab.text(
        "Source address",
        (S, "source-address"),
        "automatic",
        |s| optional(s.strategy.source_address),
        address_value,
    );
    tab.text(
        "Network interface",
        (S, "interface"),
        "automatic",
        |s| optional(s.strategy.interface.clone()),
        string_value,
    );
    tab.text(
        "Minimum round duration",
        (S, "min-round-duration"),
        "1s",
        |s| millis(s.strategy.min_round_duration),
        duration_value,
    );
    tab.text(
        "Maximum round duration",
        (S, "max-round-duration"),
        "1s",
        |s| millis(s.strategy.max_round_duration),
        duration_value,
    );
    tab.text(
        "Grace duration",
        (S, "grace-duration"),
        "100ms",
        |s| millis(s.strategy.grace_duration),
        duration_value,
    );
    tab.text(
        "Read timeout",
        (S, "read-timeout"),
        "10ms",
        |s| millis(s.strategy.read_timeout),
        duration_value,
    );
    tab.number("First TTL", (S, "first-ttl"), (1, 254), |s| {
        s.strategy.first_ttl.into()
    });
    tab.number("Maximum TTL", (S, "max-ttl"), (1, 254), |s| {
        s.strategy.max_ttl.into()
    });
    tab.number("Probes in flight", (S, "max-inflight"), (1, 255), |s| {
        s.strategy.max_inflight.into()
    });
    tab.number(
        "Initial sequence",
        (S, "initial-sequence"),
        (0, 64511),
        |s| s.strategy.initial_sequence.into(),
    );
    tab.number("Packet size", (S, "packet-size"), (28, 1024), |s| {
        s.strategy.packet_size.into()
    });
    tab.number("Payload pattern", (S, "payload-pattern"), (0, 255), |s| {
        s.strategy.payload_pattern.into()
    });
    tab.number("Type of service", (S, "tos"), (0, 255), |s| {
        s.strategy.tos.into()
    });
    tab.switch("Parse ICMP extensions", (S, "icmp-extensions"), |s| {
        s.strategy.icmp_extensions
    });
    tab.number("Samples per hop", (S, "max-samples"), (1, 10_000), |s| {
        s.strategy.max_samples
    });
    tab.number("Maximum flows", (S, "max-flows"), (1, 1000), |s| {
        s.strategy.max_flows
    });
}

fn dns_tab(mut tab: Tab) {
    tab.choice(
        "Resolver",
        ("dns", "dns-resolve-method"),
        DnsMethod::NAMES,
        |s| s.dns.dns_resolve_method as usize,
    );
    tab.switch(
        "Look up AS information",
        ("dns", "dns-lookup-as-info"),
        |s| s.dns.dns_lookup_as_info,
    );
    tab.note("AS information is not available with the system resolver.");
    tab.switch(
        "Trace all addresses of a host",
        ("dns", "dns-resolve-all"),
        |s| s.dns.dns_resolve_all,
    );
    tab.text(
        "Timeout",
        ("dns", "dns-timeout"),
        "5s",
        |s| millis(s.dns.dns_timeout),
        duration_value,
    );
    tab.text(
        "Time to keep entries",
        ("dns", "dns-ttl"),
        "300s",
        |s| millis(s.dns.dns_ttl),
        duration_value,
    );
}

/// Choose and order the columns of the table.
fn columns_tab(tab: &Tab) {
    let list = gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .hexpand(true)
        .build();
    tab.grid.attach(&list, 0, 0, 2, 1);
    let set: Rc<dyn Fn(Option<Value>)> = Rc::new(tab.setter("tui", "tui-custom-columns"));
    fill_columns(&list, &tab.session, &set);
}

/// A change of the list of visible columns.
type Edit = Box<dyn Fn(&mut Vec<char>)>;

fn fill_columns(list: &gtk::ListBox, session: &Rc<Session>, set: &Rc<dyn Fn(Option<Value>)>) {
    list.remove_all();
    let shown: Vec<char> = session
        .settings()
        .tui
        .tui_custom_columns
        .chars()
        .filter(|&code| columns::find(code).is_some())
        .collect();
    let hidden = COLUMNS
        .iter()
        .map(|c| c.code)
        .filter(|code| !shown.contains(code));
    // Apply a changed list of columns.
    let change = |edit: Edit| {
        let (list, session, set, shown) =
            (list.clone(), session.clone(), set.clone(), shown.clone());
        move || {
            let mut codes = shown.clone();
            edit(&mut codes);
            if codes.is_empty() {
                // The table needs at least one column.
                codes = shown.clone();
            }
            set(Some(codes.iter().collect::<String>().into()));
            // The list cannot be rebuilt while one of its widgets emits a signal.
            let (list, session, set) = (list.clone(), session.clone(), set.clone());
            glib::idle_add_local_once(move || fill_columns(&list, &session, &set));
        }
    };
    for code in shown.iter().copied().chain(hidden) {
        let Some(column) = columns::find(code) else {
            continue;
        };
        let position = shown.iter().position(|&c| c == code);
        let row = gtk::Box::builder().spacing(4).build();
        let check = gtk::CheckButton::builder()
            .label(format!("{} ({})", column.description, column.title))
            .active(position.is_some())
            .hexpand(true)
            .build();
        let toggle = change(Box::new(move |codes| match position {
            Some(position) => {
                codes.remove(position);
            }
            None => codes.push(code),
        }));
        check.connect_toggled(move |_| toggle());
        row.append(&check);
        if let Some(position) = position {
            for (icon, tooltip, other) in [
                ("go-up-symbolic", "Move up", position.checked_sub(1)),
                (
                    "go-down-symbolic",
                    "Move down",
                    Some(position + 1).filter(|&p| p < shown.len()),
                ),
            ] {
                let button = gtk::Button::builder()
                    .icon_name(icon)
                    .tooltip_text(tooltip)
                    .has_frame(false)
                    .sensitive(other.is_some())
                    .build();
                if let Some(other) = other {
                    let swap = change(Box::new(move |codes| codes.swap(position, other)));
                    button.connect_clicked(move |_| swap());
                }
                row.append(&button);
            }
        }
        list.append(&row);
    }
}

pub fn show_help(parent: &gtk::ApplicationWindow, session: &Session) {
    let window = gtk::Window::builder()
        .title("Keyboard Shortcuts")
        .transient_for(parent)
        .default_width(460)
        .default_height(640)
        .build();
    close_on_escape(&window);
    let grid = gtk::Grid::builder()
        .column_spacing(18)
        .row_spacing(6)
        .margin_top(16)
        .margin_bottom(16)
        .margin_start(18)
        .margin_end(18)
        .build();
    let settings = session.settings();
    for (row, command) in (0..).zip(keys::COMMANDS) {
        let key = gtk::Label::builder()
            .label(keys::binding(command, &settings.bindings))
            .halign(gtk::Align::End)
            .css_classes(["key"])
            .build();
        let description = gtk::Label::builder()
            .label(command.description)
            .xalign(0.0)
            .build();
        grid.attach(&key, 0, row, 1, 1);
        grid.attach(&description, 1, row, 1, 1);
    }
    window.set_child(Some(&gtk::ScrolledWindow::builder().child(&grid).build()));
    window.present();
}

fn close_on_escape(window: &gtk::Window) {
    let keys = gtk::EventControllerKey::new();
    let weak = window.downgrade();
    keys.connect_key_pressed(move |_, key, _, _| {
        if key == gtk::gdk::Key::Escape {
            if let Some(window) = weak.upgrade() {
                window.close();
            }
            return glib::Propagation::Stop;
        }
        glib::Propagation::Proceed
    });
    window.add_controller(keys);
}
