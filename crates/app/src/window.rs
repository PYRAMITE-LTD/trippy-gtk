//! The main window.

use crate::export;
use crate::keys;
use crate::map::Map;
use crate::page::Page;
use crate::prefs;
use crate::session::Session;
use crate::trace;
use gtk::prelude::*;
use gtk::{gio, glib};
use std::cell::{Cell, RefCell};
use std::net::IpAddr;
use std::rc::Rc;
use std::time::Duration;
use trippy_dns::{DnsResolver, Resolver};
use trippy_gtk_protocol::Protocol;

pub struct Window {
    window: gtk::ApplicationWindow,
    session: Rc<Session>,
    entry: gtk::Entry,
    protocol: gtk::DropDown,
    start: gtk::Button,
    freeze: gtk::ToggleButton,
    /// Buttons which act on the current trace.
    trace_buttons: Vec<gtk::Button>,
    banner: gtk::Box,
    banner_label: gtk::Label,
    stack: gtk::Stack,
    notebook: gtk::Notebook,
    pages: RefCell<Vec<Rc<Page>>>,
    welcome_map: Rc<Map>,
    /// Targets which are being resolved.
    resolving: Cell<usize>,
}

fn icon_button(icon: &str, tooltip: &str) -> gtk::Button {
    gtk::Button::builder()
        .icon_name(icon)
        .tooltip_text(tooltip)
        .build()
}

impl Window {
    pub fn new(app: &gtk::Application, session: &Rc<Session>) -> Rc<Self> {
        let clear = icon_button("edit-clear-all-symbolic", "Clear trace data");
        let save = icon_button("document-save-symbolic", "Save the hops to a file");
        let window = Rc::new(Self {
            window: gtk::ApplicationWindow::builder()
                .application(app)
                .title("Trippy")
                .default_width(1240)
                .default_height(900)
                .icon_name(crate::APP_ID)
                .build(),
            session: session.clone(),
            entry: gtk::Entry::builder()
                .placeholder_text("Host name or IP address to trace")
                .hexpand(true)
                .max_width_chars(48)
                .build(),
            protocol: gtk::DropDown::from_strings(&["ICMP", "UDP", "TCP"]),
            start: gtk::Button::builder()
                .label("Trace")
                .css_classes(["suggested-action"])
                .build(),
            freeze: gtk::ToggleButton::builder()
                .icon_name("media-playback-pause-symbolic")
                .tooltip_text("Freeze the display")
                .build(),
            trace_buttons: vec![clear, save],
            banner: gtk::Box::builder()
                .spacing(12)
                .css_classes(["banner"])
                .visible(false)
                .build(),
            banner_label: gtk::Label::builder()
                .xalign(0.0)
                .hexpand(true)
                .wrap(true)
                .selectable(true)
                .build(),
            stack: gtk::Stack::builder().vexpand(true).build(),
            notebook: gtk::Notebook::builder()
                .scrollable(true)
                .show_border(false)
                .build(),
            pages: RefCell::default(),
            welcome_map: Map::new(session),
            resolving: Cell::default(),
        });
        window.build();
        window.connect();
        window.settings_changed();
        window.pages_changed();
        window
    }

    fn build(self: &Rc<Self>) {
        let toolbar = gtk::Box::builder()
            .spacing(6)
            .css_classes(["toolbar"])
            .build();
        toolbar.append(&self.entry);
        toolbar.append(&self.protocol);
        toolbar.append(&self.start);
        toolbar.append(&gtk::Separator::new(gtk::Orientation::Vertical));
        toolbar.append(&self.freeze);
        for button in &self.trace_buttons {
            toolbar.append(button);
        }
        toolbar.append(&gtk::Separator::new(gtk::Orientation::Vertical));
        let preferences = icon_button("preferences-system-symbolic", "Preferences");
        let help = icon_button("help-about-symbolic", "Keyboard shortcuts");
        toolbar.append(&preferences);
        toolbar.append(&help);
        for (button, command) in [(preferences, "toggle-settings"), (help, "toggle-help")] {
            let weak = Rc::downgrade(self);
            button.connect_clicked(move |_| {
                if let Some(window) = weak.upgrade() {
                    window.run_command(command);
                }
            });
        }

        self.banner.append(&self.banner_label);
        let dismiss = icon_button("window-close-symbolic", "Dismiss");
        dismiss.set_has_frame(false);
        dismiss.set_valign(gtk::Align::Center);
        let banner = self.banner.clone();
        dismiss.connect_clicked(move |_| banner.set_visible(false));
        self.banner.append(&dismiss);

        self.welcome_map
            .set_info("Enter a host name or IP address above to trace the route to it.");
        self.stack
            .add_named(self.welcome_map.widget(), Some("welcome"));
        self.stack.add_named(&self.notebook, Some("traces"));
        let content = gtk::Box::new(gtk::Orientation::Vertical, 0);
        content.append(&toolbar);
        content.append(&self.banner);
        content.append(&self.stack);
        self.window.set_child(Some(&content));
    }

    fn connect(self: &Rc<Self>) {
        let weak = Rc::downgrade(self);
        let start = move || {
            if let Some(window) = weak.upgrade() {
                let targets = window.entry.text();
                let targets: Vec<_> = targets.split_whitespace().map(String::from).collect();
                window.start_traces(targets);
            }
        };
        self.entry.connect_activate({
            let start = start.clone();
            move |_| start()
        });
        self.start.connect_clicked(move |_| start());

        let weak = Rc::downgrade(self);
        self.protocol.connect_selected_notify(move |control| {
            let Some(window) = weak.upgrade() else { return };
            let selected = control.selected() as usize;
            if window.session.settings().strategy.protocol as usize != selected {
                let name = prefs::PROTOCOLS[selected];
                window.report(
                    window
                        .session
                        .set("strategy", "protocol", Some(name.into())),
                );
            }
        });
        let weak = Rc::downgrade(self);
        self.freeze.connect_toggled(move |button| {
            if let Some(page) = weak.upgrade().and_then(|window| window.page()) {
                page.set_frozen(button.is_active());
            }
        });
        let weak = Rc::downgrade(self);
        self.trace_buttons[0].connect_clicked(move |_| {
            if let Some(window) = weak.upgrade() {
                window.run_command("clear-trace-data");
            }
        });
        let weak = Rc::downgrade(self);
        self.trace_buttons[1].connect_clicked(move |_| {
            if let Some(window) = weak.upgrade() {
                window.save();
            }
        });
        let weak = Rc::downgrade(self);
        self.notebook.connect_switch_page(move |_, _, index| {
            let Some(window) = weak.upgrade() else { return };
            let page = window.pages.borrow().get(index as usize).cloned();
            if let Some(page) = page {
                window.freeze.set_active(page.is_frozen());
                page.refresh();
            }
        });
        // Keep the order of pages in line with the tabs.
        self.notebook.connect_page_reordered({
            let weak = Rc::downgrade(self);
            move |_, child, index| {
                let Some(window) = weak.upgrade() else { return };
                let mut pages = window.pages.borrow_mut();
                if let Some(old) = pages
                    .iter()
                    .position(|p| p.root.upcast_ref::<gtk::Widget>() == child)
                {
                    let page = pages.remove(old);
                    pages.insert(index as usize, page);
                }
            }
        });

        let keys = gtk::EventControllerKey::new();
        let weak = Rc::downgrade(self);
        // Widgets get to see a key first, so that shortcuts do not get in the way of typing.
        keys.connect_key_pressed(move |_, key, _, modifiers| {
            if let Some(window) = weak.upgrade()
                && let Some(command) =
                    keys::find(key, modifiers, &window.session.settings().bindings)
            {
                window.run_command(command);
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        self.window.add_controller(keys);

        let weak = Rc::downgrade(self);
        self.session.connect_changed(move || {
            if let Some(window) = weak.upgrade() {
                window.settings_changed();
            }
        });
        // Host names are resolved in the background, so look for them regularly.
        let weak = Rc::downgrade(self);
        glib::timeout_add_local(Duration::from_millis(500), move || {
            let Some(window) = weak.upgrade() else {
                return glib::ControlFlow::Break;
            };
            if let Some(page) = window.page() {
                page.refresh();
            }
            glib::ControlFlow::Continue
        });
        // This is the only strong reference, which keeps everything alive until closed.
        let this = RefCell::new(Some(self.clone()));
        self.window.connect_destroy(move |_| {
            if let Some(window) = this.take() {
                window.pages.borrow_mut().clear();
            }
        });
    }

    pub fn present(&self) {
        self.window.present();
        if self.pages.borrow().is_empty() {
            self.entry.grab_focus();
        }
    }

    fn page(&self) -> Option<Rc<Page>> {
        let index = self.notebook.current_page()?;
        self.pages.borrow().get(index as usize).cloned()
    }

    fn show_error(&self, message: &str) {
        self.banner_label.set_text(message);
        self.banner.set_visible(true);
    }

    fn report(&self, result: anyhow::Result<()>) {
        if let Err(err) = result {
            self.show_error(&format!("{err:#}"));
        }
    }

    fn settings_changed(&self) {
        self.protocol
            .set_selected(self.session.settings().strategy.protocol as u32);
        self.welcome_map.settings_changed();
        let pages = self.pages.borrow().clone();
        for page in pages {
            page.settings_changed();
        }
        if let Some(error) = self.session.geoip_error() {
            self.show_error(&error);
        }
    }

    fn pages_changed(&self) {
        let empty = self.pages.borrow().is_empty();
        self.stack
            .set_visible_child_name(if empty { "welcome" } else { "traces" });
        self.freeze.set_sensitive(!empty);
        for button in &self.trace_buttons {
            button.set_sensitive(!empty);
        }
    }

    /// Resolve the targets in the background, then start a trace for each.
    pub fn start_traces(self: &Rc<Self>, targets: Vec<String>) {
        if targets.is_empty() {
            return;
        }
        self.banner.set_visible(false);
        let settings = self.session.settings();
        if let Err(err) = settings.validate() {
            return self.show_error(&format!("{err:#}"));
        }
        let (dns, all) = (settings.dns_config(), settings.dns.dns_resolve_all);
        self.set_resolving(1);
        let window = self.clone();
        glib::spawn_future_local(async move {
            let result = gio::spawn_blocking(move || resolve(&targets, dns, all)).await;
            window.set_resolving(-1);
            match result {
                Ok(results) => {
                    for result in results {
                        match result {
                            Ok((name, addr)) => window.add_trace(&name, addr),
                            Err(message) => window.show_error(&message),
                        }
                    }
                }
                Err(_) => window.show_error("Failed to resolve the target"),
            }
        });
    }

    fn set_resolving(&self, change: isize) {
        self.resolving
            .set(self.resolving.get().saturating_add_signed(change));
        let resolving = self.resolving.get() > 0;
        self.start.set_sensitive(!resolving);
        self.start
            .set_label(if resolving { "Resolving…" } else { "Trace" });
    }

    fn add_trace(self: &Rc<Self>, name: &str, addr: IpAddr) {
        let request = match self
            .session
            .settings()
            .trace_request(addr, trace::next_trace_id())
        {
            Ok(request) => request,
            Err(err) => return self.show_error(&format!("{err:#}")),
        };
        // Like in trippy, responses can only be told apart for concurrent ICMP traces.
        let conflict = request.protocol != Protocol::Icmp
            && self
                .pages
                .borrow()
                .iter()
                .any(|p| p.is_running() && p.request().protocol != Protocol::Icmp);
        if conflict {
            return self.show_error(
                "Only a single UDP or TCP trace can run at a time. Close the other one first.",
            );
        }
        let protocol = prefs::PROTOCOLS[request.protocol as usize].to_uppercase();
        let page = Page::new(&self.session, name, request);
        let label = gtk::Box::builder().spacing(6).build();
        let title = gtk::Label::new(Some(name));
        title.set_tooltip_text(Some(&format!("{protocol} trace to {name} ({addr})")));
        label.append(&title);
        let close = icon_button("window-close-symbolic", "Stop and close this trace");
        close.set_has_frame(false);
        close.add_css_class("tab-close");
        label.append(&close);
        let (weak, weak_page) = (Rc::downgrade(self), Rc::downgrade(&page));
        close.connect_clicked(move |_| {
            if let (Some(window), Some(page)) = (weak.upgrade(), weak_page.upgrade()) {
                window.close_page(&page);
            }
        });
        self.pages.borrow_mut().push(page.clone());
        let index = self.notebook.append_page(&page.root, Some(&label));
        self.notebook.set_tab_reorderable(&page.root, true);
        self.pages_changed();
        self.notebook.set_current_page(Some(index));
        // Have single key shortcuts work right away.
        self.notebook.grab_focus();
        self.entry.set_text("");
    }

    fn close_page(&self, page: &Rc<Page>) {
        let index = self.pages.borrow().iter().position(|p| Rc::ptr_eq(p, page));
        if let Some(index) = index {
            self.pages.borrow_mut().remove(index);
            self.notebook.remove_page(Some(index as u32));
            self.pages_changed();
        }
    }

    fn save(self: &Rc<Self>) {
        let Some(page) = self.page() else { return };
        let name = page.target.replace(['/', ' '], "_");
        let dialog = gtk::FileDialog::builder()
            .title("Save Hops as CSV, JSON or Markdown")
            .initial_name(format!("{name}.csv"))
            .build();
        let window = self.clone();
        dialog.save(Some(&self.window), gio::Cancellable::NONE, move |result| {
            let Some(path) = result.ok().and_then(|file| file.path()) else {
                return;
            };
            window.report(
                export::render(&path, &page, &window.session)
                    .and_then(|content| Ok(std::fs::write(&path, content)?)),
            );
        });
    }

    fn set(&self, key: &str, value: impl Into<toml::Value>) {
        self.report(self.session.set("tui", key, Some(value.into())));
    }

    fn run_command(self: &Rc<Self>, command: &str) {
        let settings = self.session.settings();
        match command {
            "toggle-help" | "toggle-help-alt" => {
                return prefs::show_help(&self.window, &self.session);
            }
            "toggle-settings" => return prefs::show_preferences(&self.window, &self.session),
            "next-trace" => return self.notebook.next_page(),
            "previous-trace" => return self.notebook.prev_page(),
            "clear-dns-cache" => return self.session.resolver().flush(),
            "address-mode-ip" => return self.set("tui-address-mode", "ip"),
            "address-mode-host" => return self.set("tui-address-mode", "host"),
            "address-mode-both" => return self.set("tui-address-mode", "both"),
            "toggle-as-info" => {
                let value = !settings.dns.dns_lookup_as_info;
                return self.report(self.session.set(
                    "dns",
                    "dns-lookup-as-info",
                    Some(value.into()),
                ));
            }
            "quit" => return self.window.close(),
            _ => {}
        }
        let Some(page) = self.page() else { return };
        let max_addrs = usize::from(settings.tui.tui_max_addrs);
        let set_max_addrs = |value: usize| {
            self.set("tui-max-addrs", i64::try_from(value.min(255)).unwrap_or(0));
        };
        match command {
            "next-hop" => page.step_hop(true),
            "previous-hop" => page.step_hop(false),
            "clear-selection" => page.select(None),
            "toggle-map" => page.show_view("map"),
            "toggle-chart" => page.show_view("chart"),
            "toggle-hop-details" => page.toggle_details(),
            "toggle-flows" => {
                if !page.toggle_flows() {
                    self.show_error(
                        "Flows can only be told apart by UDP traces with the paris or dublin multipath strategy.",
                    );
                }
            }
            "chart-zoom-in" => page.zoom_chart(true),
            "chart-zoom-out" => page.zoom_chart(false),
            "toggle-freeze" => self.freeze.set_active(!self.freeze.is_active()),
            "clear-trace-data" => page.clear(),
            "expand-hosts" => set_max_addrs((max_addrs + 1).min(page.max_hosts())),
            "contract-hosts" => set_max_addrs(max_addrs.saturating_sub(1)),
            "expand-hosts-max" => set_max_addrs(page.max_hosts()),
            "contract-hosts-min" => set_max_addrs(1),
            "expand-privacy" => {
                let ttl = settings
                    .tui
                    .tui_privacy_max_ttl
                    .map_or(0, |ttl| ttl.saturating_add(1));
                if usize::from(ttl) <= page.hops().len() {
                    self.set("tui-privacy-max-ttl", i64::from(ttl));
                }
            }
            "contract-privacy" => {
                let ttl = settings
                    .tui
                    .tui_privacy_max_ttl
                    .and_then(|ttl| ttl.checked_sub(1));
                let value = ttl.map(|ttl| i64::from(ttl).into());
                self.report(self.session.set("tui", "tui-privacy-max-ttl", value));
            }
            _ => {}
        }
    }
}

type Resolved = Result<(String, IpAddr), String>;

fn resolve(targets: &[String], config: trippy_dns::Config, all: bool) -> Vec<Resolved> {
    let resolver = match DnsResolver::start(config) {
        Ok(resolver) => resolver,
        Err(err) => return vec![Err(format!("Failed to start the resolver: {err}"))],
    };
    targets
        .iter()
        .flat_map(|target| match resolver.lookup(target) {
            Ok(addrs) => {
                let mut found: Vec<Resolved> = addrs
                    .into_iter()
                    .take(if all { usize::MAX } else { 1 })
                    .map(|addr| Ok((target.clone(), addr)))
                    .collect();
                if found.is_empty() {
                    found.push(Err(format!("No address found for {target}")));
                }
                found
            }
            Err(err) => vec![Err(format!("Failed to resolve {target}: {err}"))],
        })
        .collect()
}
