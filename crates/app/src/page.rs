//! The view of a single trace.

use crate::charts::{FlowsChart, HistogramChart, HopsChart, SamplesChart};
use crate::format;
use crate::map::{Map, Scene};
use crate::session::Session;
use crate::table::HopsTable;
use crate::trace::{self, Data, Trace};
use gtk::prelude::*;
use gtk::{gio, glib};
use itertools::Itertools;
use std::cell::{Cell, RefCell};
use std::ffi::OsStr;
use std::net::IpAddr;
use std::rc::{Rc, Weak};
use std::time::Instant;
use trippy_gtk_protocol::{Event, Hop, Ports, TraceRequest};

pub struct Page {
    pub root: gtk::Box,
    /// The host name or address as given by the user.
    pub target: String,
    session: Rc<Session>,
    request: TraceRequest,
    trace: RefCell<Option<Trace>>,
    /// All data received so far.
    live: RefCell<Data>,
    /// The data on display, which differs from the live data while frozen.
    shown: RefCell<Data>,
    frozen: Cell<Option<Instant>>,
    error: RefCell<Option<String>>,
    selected_ttl: Cell<Option<u8>>,
    selected_flow: Cell<u64>,
    target_label: gtk::Label,
    status_label: gtk::Label,
    banner: gtk::Box,
    banner_label: gtk::Label,
    grant_button: gtk::Button,
    stack: gtk::Stack,
    map: Rc<Map>,
    chart: HopsChart,
    flows_box: gtk::Box,
    flows: FlowsChart,
    table: HopsTable,
    side: gtk::ScrolledWindow,
    details_title: gtk::Label,
    details: gtk::Grid,
    details_rows: RefCell<Vec<(&'static str, String)>>,
    samples: SamplesChart,
    histogram: HistogramChart,
}

fn heading(text: &str) -> gtk::Label {
    gtk::Label::builder()
        .label(text)
        .xalign(0.0)
        .css_classes(["heading"])
        .build()
}

fn scrolled(child: &impl IsA<gtk::Widget>) -> gtk::ScrolledWindow {
    gtk::ScrolledWindow::builder().child(child).build()
}

impl Page {
    pub fn new(session: &Rc<Session>, target: &str, request: TraceRequest) -> Rc<Self> {
        let page = Rc::new_cyclic(|weak: &Weak<Self>| {
            let select = {
                let weak = weak.clone();
                move |ttl| {
                    if let Some(page) = weak.upgrade() {
                        page.select(ttl);
                    }
                }
            };
            let select_flow = {
                let weak = weak.clone();
                move |flow| {
                    if let Some(page) = weak.upgrade() {
                        page.select_flow(flow);
                    }
                }
            };
            let chart = HopsChart::new({
                let select = select.clone();
                move |ttl| select(Some(ttl))
            });
            let flows = FlowsChart::new(select_flow);
            let map = Map::new(session);
            map.connect_select({
                let select = select.clone();
                move |ttl| select(Some(ttl))
            });
            Self {
                root: gtk::Box::new(gtk::Orientation::Vertical, 0),
                target: target.to_string(),
                session: session.clone(),
                request,
                trace: RefCell::default(),
                live: RefCell::default(),
                shown: RefCell::default(),
                frozen: Cell::default(),
                error: RefCell::default(),
                selected_ttl: Cell::default(),
                selected_flow: Cell::default(),
                target_label: gtk::Label::builder()
                    .xalign(0.0)
                    .hexpand(true)
                    .selectable(true)
                    .ellipsize(gtk::pango::EllipsizeMode::Middle)
                    .css_classes(["heading"])
                    .build(),
                status_label: gtk::Label::builder()
                    .xalign(0.0)
                    .ellipsize(gtk::pango::EllipsizeMode::End)
                    .build(),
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
                grant_button: gtk::Button::with_label("Grant Permission…"),
                stack: gtk::Stack::builder()
                    .transition_type(gtk::StackTransitionType::Crossfade)
                    .build(),
                map,
                chart,
                flows_box: gtk::Box::new(gtk::Orientation::Vertical, 0),
                flows,
                table: HopsTable::new(select),
                side: gtk::ScrolledWindow::builder()
                    .hscrollbar_policy(gtk::PolicyType::Never)
                    .width_request(330)
                    .build(),
                details_title: heading(""),
                details: gtk::Grid::builder()
                    .column_spacing(12)
                    .row_spacing(3)
                    .build(),
                details_rows: RefCell::default(),
                samples: SamplesChart::new(),
                histogram: HistogramChart::new(),
            }
        });
        page.build();
        page.start();
        page
    }

    fn build(self: &Rc<Self>) {
        let titles = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(2)
            .hexpand(true)
            .build();
        titles.append(&self.target_label);
        titles.append(&self.status_label);
        self.stack.add_titled(self.map.widget(), Some("map"), "Map");
        self.stack
            .add_titled(&self.chart.area, Some("chart"), "Chart");
        let header = gtk::Box::builder()
            .spacing(12)
            .margin_top(8)
            .margin_bottom(8)
            .margin_start(12)
            .margin_end(12)
            .build();
        header.append(&titles);
        header.append(
            &gtk::StackSwitcher::builder()
                .stack(&self.stack)
                .valign(gtk::Align::Center)
                .build(),
        );
        self.root.append(&header);

        self.banner.append(&self.banner_label);
        self.banner.append(&self.grant_button);
        let retry = gtk::Button::with_label("Retry");
        self.banner.append(&retry);
        self.root.append(&self.banner);
        let weak = Rc::downgrade(self);
        retry.connect_clicked(move |_| {
            if let Some(page) = weak.upgrade() {
                page.start();
            }
        });
        let weak = Rc::downgrade(self);
        self.grant_button.connect_clicked(move |_| {
            if let Some(page) = weak.upgrade() {
                page.grant_permission();
            }
        });

        let flows_title = heading("Flows, by number of rounds");
        flows_title.set_margin_start(12);
        self.flows_box.append(&flows_title);
        let flows = scrolled(&self.flows.area);
        flows.set_vscrollbar_policy(gtk::PolicyType::Never);
        self.flows_box.append(&flows);
        self.flows_box.set_visible(false);

        let side = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(8)
            .margin_top(10)
            .margin_bottom(10)
            .margin_start(12)
            .margin_end(12)
            .build();
        side.append(&self.details_title);
        side.append(&self.details);
        side.append(&heading("Samples"));
        side.append(&self.samples.area);
        side.append(&heading("Frequency by round trip time (ms)"));
        side.append(&self.histogram.area);
        self.side.set_child(Some(&side));

        let lower = gtk::Paned::builder()
            .orientation(gtk::Orientation::Horizontal)
            .start_child(&scrolled(&self.table.view))
            .end_child(&self.side)
            .resize_start_child(true)
            .resize_end_child(false)
            .shrink_start_child(true)
            .shrink_end_child(false)
            .build();
        let bottom = gtk::Box::new(gtk::Orientation::Vertical, 0);
        bottom.append(&self.flows_box);
        lower.set_vexpand(true);
        bottom.append(&lower);
        bottom.set_height_request(180);
        let paned = gtk::Paned::builder()
            .orientation(gtk::Orientation::Vertical)
            .start_child(&self.stack)
            .end_child(&bottom)
            .resize_start_child(true)
            .resize_end_child(true)
            .shrink_start_child(false)
            .shrink_end_child(false)
            .vexpand(true)
            .position(420)
            .build();
        self.root.append(&paned);
    }

    /// Start tracing, replacing a previous attempt.
    fn start(self: &Rc<Self>) {
        self.trace.replace(None);
        self.error.replace(None);
        self.grant_button.set_visible(false);
        match Trace::start(self.request.clone()) {
            Ok((trace, events)) => {
                self.trace.replace(Some(trace));
                let weak = Rc::downgrade(self);
                glib::spawn_future_local(async move {
                    while let Ok(event) = events.recv().await {
                        let Some(page) = weak.upgrade() else { return };
                        page.handle(event);
                    }
                    if let Some(page) = weak.upgrade()
                        && page.error.borrow().is_none()
                    {
                        page.fail("The tracing helper stopped unexpectedly.");
                    }
                });
            }
            Err(err) => self.fail(&format!("{err:#}")),
        }
        self.refresh();
    }

    fn handle(&self, event: Event) {
        match event {
            Event::Update(update) => {
                self.live.borrow_mut().apply(update);
                if self.frozen.get().is_none() {
                    self.shown.replace(self.live.borrow().clone());
                    self.refresh();
                }
            }
            Event::Failed(message) => self.fail(&format!("Tracing failed: {message}")),
            Event::MissingPrivileges => {
                self.grant_button.set_visible(true);
                self.fail(
                    "Tracing needs permission to use raw network sockets, which has to be granted \
                     once to the small helper program (the capability CAP_NET_RAW).",
                );
            }
        }
    }

    fn fail(&self, message: &str) {
        self.error.replace(Some(message.to_string()));
        self.refresh();
    }

    /// Ask the administrator to grant the capability to the helper, then start over.
    fn grant_permission(self: &Rc<Self>) {
        let helper = match trace::helper_path() {
            Ok(helper) => helper,
            Err(err) => return self.fail(&format!("{err:#}")),
        };
        let page = self.clone();
        self.grant_button.set_sensitive(false);
        glib::spawn_future_local(async move {
            let args = [
                OsStr::new("pkexec"),
                OsStr::new("setcap"),
                OsStr::new("cap_net_raw=p"),
                helper.as_os_str(),
            ];
            let result = match gio::Subprocess::newv(&args, gio::SubprocessFlags::NONE) {
                Ok(process) => process.wait_check_future().await,
                Err(err) => Err(err),
            };
            page.grant_button.set_sensitive(true);
            if result.is_ok() {
                page.start();
            } else {
                page.fail(&format!(
                    "The permission was not granted. It can also be granted in a terminal:\n\
                     sudo setcap cap_net_raw=p {}",
                    glib::shell_quote(&helper).to_string_lossy()
                ));
            }
        });
    }

    /// Update everything on display.
    pub fn refresh(&self) {
        let settings = self.session.settings();
        let data = self.shown.borrow();
        if data.flow(self.selected_flow.get()).is_none() {
            self.selected_flow.set(0);
        }
        let flow = self.selected_flow.get();
        let hops = data.hops(flow);
        if self
            .selected_ttl
            .get()
            .is_some_and(|ttl| !hops.iter().any(|hop| hop.ttl == ttl))
        {
            self.selected_ttl.set(None);
        }
        let target_ttl = data.target_ttl(flow);
        // Like trippy, show the target unless a hop is selected.
        let focused = self.selected_ttl.get().or(target_ttl);
        let hop = hops.iter().find(|hop| Some(hop.ttl) == focused);

        self.target_label.set_text(&format!(
            "{} → {}",
            self.source_text(&data),
            self.target_text()
        ));
        self.status_label.set_text(&self.status_text(&data, hops));
        let error = self.error.borrow();
        self.banner.set_visible(error.is_some());
        self.banner_label.set_text(error.as_deref().unwrap_or(""));

        self.table.update(hops, target_ttl, &self.session);
        self.table.select(self.selected_ttl.get());
        self.map
            .set_paused(self.frozen.get().is_some() || error.is_some());
        self.map.set_scene(Scene::new(hops, focused, &self.session));
        self.map.set_info(&self.map_info(hop));
        self.chart.set(hops, focused, self.request.max_samples);
        let samples = hop.map_or(&[][..], |hop| &hop.samples);
        self.samples.set(samples);
        self.histogram.set(samples);
        let mut flows = data.flows.clone();
        flows.sort_by_key(|flow| (std::cmp::Reverse(flow.rounds), flow.id));
        self.flows.set(flows, flow, data.round_flow);
        self.show_details(hop, &settings);
    }

    fn show_details(&self, hop: Option<&Hop>, settings: &crate::config::Settings) {
        let title = hop.map_or(String::new(), |hop| format!("Hop {}", hop.ttl));
        self.details_title.set_text(&title);
        let rows = match hop {
            None => Vec::new(),
            Some(hop) if settings.is_hidden(hop.ttl) => vec![("Host", "**Hidden**".to_string())],
            Some(hop) if hop.addrs.is_empty() => vec![("Host", "No response".to_string())],
            Some(hop) => hop
                .addrs
                .iter()
                .flat_map(|(addr, _)| format::details(hop, *addr, &self.session))
                .collect(),
        };
        // Rebuilding would discard a selection of text, so do so only as needed.
        if *self.details_rows.borrow() == rows {
            return;
        }
        while let Some(child) = self.details.first_child() {
            self.details.remove(&child);
        }
        for (index, (name, value)) in (0..).zip(&rows) {
            let name = gtk::Label::builder()
                .label(*name)
                .xalign(0.0)
                .yalign(0.0)
                .css_classes(["dim-label"])
                .build();
            let value = gtk::Label::builder()
                .label(value)
                .xalign(0.0)
                .selectable(true)
                .wrap(true)
                .wrap_mode(gtk::pango::WrapMode::WordChar)
                .hexpand(true)
                .build();
            if index > 0 && name.text() == "Address" {
                name.set_margin_top(8);
                value.set_margin_top(8);
            }
            self.details.attach(&name, 0, index, 1, 1);
            self.details.attach(&value, 1, index, 1, 1);
        }
        self.details_rows.replace(rows);
    }

    fn map_info(&self, hop: Option<&Hop>) -> String {
        if !self.session.geoip().is_enabled() {
            return self.session.geoip_error().unwrap_or_else(|| {
                "No GeoIP database is set. Choose a MaxMind GeoLite2 City or IPinfo mmdb file in \
                 Preferences → GeoIP and Map to see the route."
                    .into()
            });
        }
        let Some(hop) = hop else {
            return String::new();
        };
        if self.session.settings().is_hidden(hop.ttl) {
            return format!("Hop {}: **Hidden**", hop.ttl);
        }
        let locations: Vec<_> = hop
            .addrs
            .iter()
            .filter_map(|(addr, _)| self.session.geoip().lookup(*addr).unwrap_or_default())
            .filter(|geo| geo.coordinates().is_some())
            .map(|geo| format!("{} [{}]", geo.long_name(), geo.location()))
            .unique()
            .collect();
        let text = match locations.as_slice() {
            [] if hop.addrs.is_empty() => "No GeoIP data".to_string(),
            [] => format!(
                "No GeoIP data ({})",
                hop.addrs.iter().map(|a| a.0).join(", ")
            ),
            [location] => location.clone(),
            _ => format!("{} different locations", locations.len()),
        };
        format!("Hop {}: {text}", hop.ttl)
    }

    fn source_text(&self, data: &Data) -> String {
        if self.session.settings().tui.tui_privacy_max_ttl.is_some() {
            return "**Hidden**".into();
        }
        let Some(addr) = data.source else {
            return "…".into();
        };
        let port = match self.request.ports {
            Ports::None => String::new(),
            Ports::FixedDest(_) => ":*".into(),
            Ports::FixedSrc(port) | Ports::FixedBoth(port, _) => format!(":{port}"),
        };
        let entry = format::dns_entry(addr, &self.session);
        match entry.hostnames().next() {
            Some(name) => format!("{addr}{port} ({name})"),
            None => format!("{addr}{port}"),
        }
    }

    fn target_text(&self) -> String {
        let addr = self.request.target;
        let port = match self.request.ports {
            Ports::None => String::new(),
            Ports::FixedSrc(_) => ":*".into(),
            Ports::FixedDest(port) | Ports::FixedBoth(_, port) => format!(":{port}"),
        };
        let name = if self.target.parse::<IpAddr>().is_ok() {
            let entry = format::dns_entry(addr, &self.session);
            entry.hostnames().next().map(ToString::to_string)
        } else {
            Some(self.target.clone())
        };
        match name {
            Some(name) => format!("{addr}{port} ({name})"),
            None => format!("{addr}{port}"),
        }
    }

    fn status_text(&self, data: &Data, hops: &[Hop]) -> String {
        let mut text = if self.error.borrow().is_some() {
            "Stopped".to_string()
        } else if let Some(since) = self.frozen.get() {
            let seconds = since.elapsed().as_secs();
            format!("Frozen for {}:{:02}", seconds / 60, seconds % 60)
        } else {
            "Running".to_string()
        };
        let plural = |n: usize, word: &str| format!("{n} {word}{}", if n == 1 { "" } else { "s" });
        text += &format!(", discovered {}", plural(hops.len(), "hop"));
        if self.request.max_flows > 1 {
            text += &format!(" and {}", plural(data.flows.len(), "flow"));
        }
        if let Some(flow) = data.flow(self.selected_flow.get()) {
            text += &format!(" in {}", plural(flow.rounds, "round"));
        }
        if self.selected_flow.get() != 0 {
            text += &format!(", showing flow #{}", self.selected_flow.get());
        }
        let failed: usize = hops.iter().map(|hop| hop.failed).sum();
        if failed > 0 {
            let sent = hops.iter().map(|hop| hop.sent).sum::<usize>().max(1);
            let share = failed as f64 / sent as f64 * 100.0;
            text += &format!(", {failed} of {sent} probes failed ({share:.1}%)");
        }
        text
    }

    pub const fn request(&self) -> &TraceRequest {
        &self.request
    }

    /// Is the trace neither stopped nor failed?
    pub fn is_running(&self) -> bool {
        self.trace.borrow().is_some() && self.error.borrow().is_none()
    }

    /// The hops on display.
    pub fn hops(&self) -> Vec<Hop> {
        self.shown.borrow().hops(self.selected_flow.get()).to_vec()
    }

    pub fn max_hosts(&self) -> usize {
        self.hops()
            .iter()
            .map(|hop| hop.addrs.len())
            .max()
            .unwrap_or(1)
    }

    pub fn settings_changed(&self) {
        self.map.settings_changed();
        self.refresh();
    }

    pub fn select(&self, ttl: Option<u8>) {
        if self.selected_ttl.replace(ttl) != ttl {
            self.refresh();
        }
    }

    /// Select the next or previous hop.
    pub fn step_hop(&self, forward: bool) {
        let ttls: Vec<_> = self.hops().iter().map(|hop| hop.ttl).collect();
        let Some(last) = ttls.len().checked_sub(1) else {
            return;
        };
        let current = ttls
            .iter()
            .position(|&ttl| Some(ttl) == self.selected_ttl.get());
        let index = match (current, forward) {
            (None, true) => 0,
            (None, false) => last,
            (Some(i), true) => (i + 1).min(last),
            (Some(i), false) => i.saturating_sub(1),
        };
        self.select(Some(ttls[index]));
    }

    fn select_flow(&self, flow: u64) {
        // Clicking the selected flow again shows all flows combined.
        let flow = if self.selected_flow.get() == flow {
            0
        } else {
            flow
        };
        self.selected_flow.set(flow);
        self.refresh();
    }

    /// Show or hide the flows. Returns false if there are none for the type of trace.
    pub fn toggle_flows(&self) -> bool {
        if self.request.max_flows <= 1 {
            return false;
        }
        let show = !self.flows_box.is_visible();
        self.flows_box.set_visible(show);
        self.selected_flow.set(u64::from(show));
        self.refresh();
        true
    }

    pub fn show_view(&self, name: &str) {
        self.stack.set_visible_child_name(name);
    }

    pub fn toggle_details(&self) {
        self.side.set_visible(!self.side.is_visible());
    }

    pub fn zoom_chart(&self, zoom_in: bool) {
        if zoom_in {
            self.chart.zoom_in();
        } else {
            self.chart.zoom_out();
        }
    }

    pub fn is_frozen(&self) -> bool {
        self.frozen.get().is_some()
    }

    /// Stop updating the display. Tracing goes on in the background.
    pub fn set_frozen(&self, frozen: bool) {
        if self.is_frozen() != frozen {
            self.frozen.set(frozen.then(Instant::now));
            if !frozen {
                self.shown.replace(self.live.borrow().clone());
            }
            self.refresh();
        }
    }

    pub fn clear(&self) {
        let result = self.trace.borrow().as_ref().map(Trace::clear);
        if let Some(Err(err)) = result
            && self.error.borrow().is_none()
        {
            self.fail(&format!("{err:#}"));
        }
        self.live.replace(Data::default());
        self.shown.replace(Data::default());
        self.refresh();
    }
}
