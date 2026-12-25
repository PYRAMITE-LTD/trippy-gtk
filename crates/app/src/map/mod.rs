//! The interactive world map.

mod camera;
mod gl;
mod overlay;
mod scene;

pub use overlay::scale_font;
pub use scene::Scene;

use crate::session::Session;
use camera::Camera;
use gl::{Frame, Renderer};
use gtk::prelude::*;
use gtk::{gdk, glib};
use overlay::Canvas;
use scene::Latency;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

type SelectFn = Box<dyn Fn(u8)>;

pub struct Map {
    root: gtk::Overlay,
    area: gtk::GLArea,
    canvas: Canvas,
    info: gtk::Label,
    projection: gtk::ToggleButton,
    session: Rc<Session>,
    renderer: RefCell<Option<Renderer>>,
    camera: Cell<Camera>,
    /// Where the camera is moving to.
    target: Cell<Option<Camera>>,
    scene: RefCell<Scene>,
    scene_changed: Cell<bool>,
    /// Keep the whole route in view until the user moves the map.
    auto_fit: Cell<bool>,
    paused: Cell<bool>,
    /// Set while the map is moving.
    tick: RefCell<Option<gtk::TickCallbackId>>,
    last_tick: Cell<i64>,
    last_draw: Cell<i64>,
    pointer: Cell<(f64, f64)>,
    on_select: RefCell<Option<SelectFn>>,
}

impl Map {
    pub fn new(session: &Rc<Session>) -> Rc<Self> {
        let globe = session.settings().gui.globe;
        let area = gtk::GLArea::builder().hexpand(true).vexpand(true).build();
        let projection = gtk::ToggleButton::builder()
            .icon_name("globe-symbolic")
            .label("Globe")
            .active(globe)
            .tooltip_text("Switch between globe and flat map")
            .build();
        let info = gtk::Label::builder()
            .wrap(true)
            .justify(gtk::Justification::Center)
            .css_classes(["map-panel"])
            .halign(gtk::Align::Center)
            .valign(gtk::Align::End)
            .margin_bottom(12)
            .margin_start(150)
            .margin_end(12)
            .visible(false)
            .build();
        let map = Rc::new_cyclic(|weak: &std::rc::Weak<Self>| {
            let weak = weak.clone();
            Self {
                root: gtk::Overlay::builder()
                    .child(&area)
                    .width_request(320)
                    .height_request(200)
                    .css_classes(["map"])
                    .build(),
                area,
                canvas: Canvas::new(move |widget, snapshot| {
                    if let Some(map) = weak.upgrade() {
                        map.draw_overlay(widget, snapshot);
                    }
                }),
                info,
                projection,
                session: session.clone(),
                renderer: RefCell::default(),
                camera: Cell::new(Camera::fit(&[], globe, 800.0, 500.0)),
                target: Cell::default(),
                scene: RefCell::default(),
                scene_changed: Cell::new(true),
                auto_fit: Cell::new(true),
                paused: Cell::default(),
                tick: RefCell::default(),
                last_tick: Cell::default(),
                last_draw: Cell::default(),
                pointer: Cell::default(),
                on_select: RefCell::default(),
            }
        });
        map.root.add_overlay(&map.canvas);
        map.root.add_overlay(&map.info);
        map.root.add_overlay(&legend());
        map.root.add_overlay(&map.controls());
        map.connect_area();
        map.connect_input();
        map
    }

    pub fn widget(&self) -> &gtk::Widget {
        self.root.upcast_ref()
    }

    /// Call a function with the ttl of a hop when its location is clicked.
    pub fn connect_select(&self, function: impl Fn(u8) + 'static) {
        self.on_select.replace(Some(Box::new(function)));
    }

    /// Stop the animation of the route.
    pub fn set_paused(self: &Rc<Self>, paused: bool) {
        self.paused.set(paused);
        self.redraw();
    }

    pub fn set_info(&self, text: &str) {
        self.info.set_text(text);
        self.info.set_visible(!text.is_empty());
    }

    pub fn set_scene(self: &Rc<Self>, scene: Scene) {
        if *self.scene.borrow() == scene {
            return;
        }
        let moved = self.scene.borrow().points() != scene.points();
        let selected = self.scene.borrow().selected != scene.selected;
        self.scene.replace(scene);
        self.scene_changed.set(true);
        if moved && self.auto_fit.get() {
            self.fit();
        } else if selected {
            self.reveal_selected();
        }
        self.redraw();
    }

    /// Move the selected location into view if it is outside, or on the far side of the globe.
    fn reveal_selected(self: &Rc<Self>) {
        let mut camera = self.destination();
        let (width, height) = self.size();
        let location = {
            let scene = self.scene.borrow();
            let entry = scene.entries.iter().find(|entry| scene.is_selected(entry));
            entry.map(|e| (e.longitude.to_radians(), e.latitude.to_radians()))
        };
        let Some((lon, lat)) = location else { return };
        let visible = camera.project(lon, lat, 0.0).is_some_and(|(x, y)| {
            x.abs() < width * 0.46
                && y.abs() < height * 0.44
                && (camera.morph < 0.5 || x.hypot(y) < camera.scale * 0.95)
        });
        if !visible {
            camera.lon = lon;
            camera.lat = if camera.morph > 0.5 { lat * 0.7 } else { lat };
            camera.clamp(width, height);
            self.move_to(camera);
        }
    }

    /// Apply changed settings.
    pub fn settings_changed(self: &Rc<Self>) {
        self.projection
            .set_active(self.session.settings().gui.globe);
        self.redraw();
    }

    /// Show the whole route.
    pub fn fit(self: &Rc<Self>) {
        self.auto_fit.set(true);
        let (width, height) = self.size();
        let points = self.scene.borrow().points();
        self.move_to(Camera::fit(&points, self.is_globe(), width, height));
    }

    fn zoom(self: &Rc<Self>, factor: f64) {
        self.auto_fit.set(false);
        let (width, height) = self.size();
        let mut camera = self.destination();
        camera.scale *= factor;
        camera.clamp(width, height);
        self.move_to(camera);
    }

    fn is_globe(&self) -> bool {
        self.projection.is_active()
    }

    fn size(&self) -> (f64, f64) {
        (f64::from(self.area.width()), f64::from(self.area.height()))
    }

    /// Where the camera is, or will be once it stops moving.
    fn destination(&self) -> Camera {
        self.target.get().unwrap_or(self.camera.get())
    }

    fn move_to(self: &Rc<Self>, camera: Camera) {
        if animations_enabled() && self.area.is_mapped() {
            self.target.set(Some(camera));
        } else {
            self.target.set(None);
            self.camera.set(camera);
        }
        self.redraw();
    }

    fn redraw(self: &Rc<Self>) {
        self.area.queue_render();
        self.canvas.queue_draw();
        self.start_ticking();
    }

    /// Does the route need to be redrawn continuously?
    fn is_animated(&self) -> bool {
        self.session.settings().gui.animate
            && animations_enabled()
            && !self.paused.get()
            && !self.scene.borrow().entries.is_empty()
    }

    /// Run a callback for each frame for as long as something moves.
    fn start_ticking(self: &Rc<Self>) {
        if self.tick.borrow().is_some()
            || !self.area.is_mapped()
            || !(self.target.get().is_some() || self.is_animated())
        {
            return;
        }
        self.last_tick.set(0);
        let weak = Rc::downgrade(self);
        let tick = self.area.add_tick_callback(move |area, clock| {
            let Some(map) = weak.upgrade() else {
                return glib::ControlFlow::Break;
            };
            let animated = map.is_animated();
            if map.target.get().is_none() && !animated {
                map.tick.replace(None);
                return glib::ControlFlow::Break;
            }
            let now = clock.frame_time();
            let elapsed = match map.last_tick.replace(now) {
                0 => 0.016,
                last => ((now - last) as f64 / 1e6).min(0.1),
            };
            let mut moving = false;
            if let Some(target) = map.target.get() {
                let mut camera = map.camera.get();
                moving = true;
                if !camera.approach(&target, 1.0 - (-elapsed * 6.5).exp()) {
                    map.target.set(None);
                }
                map.camera.set(camera);
            }
            // Thirty frames per second are plenty for the pulses.
            if moving || now - map.last_draw.get() >= 30_000 {
                map.last_draw.set(now);
                area.queue_render();
                map.canvas.queue_draw();
            }
            glib::ControlFlow::Continue
        });
        self.tick.replace(Some(tick));
    }

    fn connect_area(self: &Rc<Self>) {
        let weak = Rc::downgrade(self);
        self.area.connect_realize(move |area| {
            let Some(map) = weak.upgrade() else { return };
            area.make_current();
            let result = match area.error() {
                Some(err) => Err(err.into()),
                None => Renderer::new(),
            };
            match result {
                Ok(renderer) => {
                    map.renderer.replace(Some(renderer));
                    map.scene_changed.set(true);
                }
                Err(err) => {
                    eprintln!("The map needs OpenGL 3.3 or OpenGL ES 3.0: {err:#}");
                    map.set_info("The map cannot be shown as OpenGL is not available.");
                }
            }
        });
        let weak = Rc::downgrade(self);
        self.area.connect_unrealize(move |_| {
            // The objects are freed along with the context.
            if let Some(map) = weak.upgrade() {
                map.renderer.replace(None);
            }
        });
        let weak = Rc::downgrade(self);
        self.area.connect_map(move |_| {
            if let Some(map) = weak.upgrade() {
                map.redraw();
            }
        });
        let weak = Rc::downgrade(self);
        self.area.connect_unmap(move |_| {
            if let Some(map) = weak.upgrade()
                && let Some(tick) = map.tick.take()
            {
                tick.remove();
            }
        });
        let weak = Rc::downgrade(self);
        self.area.connect_resize(move |_, _, _| {
            let Some(map) = weak.upgrade() else { return };
            let (width, height) = map.size();
            if map.auto_fit.get() {
                let points = map.scene.borrow().points();
                map.target.set(None);
                map.camera
                    .set(Camera::fit(&points, map.is_globe(), width, height));
            } else {
                let mut camera = map.camera.get();
                camera.clamp(width, height);
                map.camera.set(camera);
            }
        });
        let weak = Rc::downgrade(self);
        self.area.connect_render(move |area, _| {
            if let Some(map) = weak.upgrade()
                && let Some(renderer) = map.renderer.borrow_mut().as_mut()
            {
                if map.scene_changed.replace(false) {
                    renderer.set_scene(&map.scene.borrow());
                }
                let settings = map.session.settings();
                renderer.render(
                    &map.camera.get(),
                    &Frame {
                        pixel_ratio: f64::from(area.scale_factor()),
                        time: glib::monotonic_time() as f64 / 1e6,
                        animate: map.is_animated(),
                        day_night: settings.gui.day_night,
                        sun: sun_position(glib::real_time() / 1_000_000),
                    },
                );
            }
            glib::Propagation::Stop
        });
    }

    fn draw_overlay(&self, widget: &gtk::Widget, snapshot: &gtk::Snapshot) {
        if self.renderer.borrow().is_none() {
            return;
        }
        let pulse = if self.is_animated() {
            (glib::monotonic_time() as f64 / 1.6e6).fract() as f32
        } else {
            1.0
        };
        overlay::draw(
            widget,
            snapshot,
            &self.camera.get(),
            &self.scene.borrow(),
            &overlay::Options {
                labels: self.session.settings().gui.labels,
                pulse,
            },
        );
    }

    fn connect_input(self: &Rc<Self>) {
        let drag = gtk::GestureDrag::new();
        let last = Rc::new(Cell::new((0.0, 0.0)));
        drag.connect_drag_begin({
            let last = last.clone();
            move |_, _, _| last.set((0.0, 0.0))
        });
        let weak = Rc::downgrade(self);
        drag.connect_drag_update(move |gesture, x, y| {
            let Some(map) = weak.upgrade() else { return };
            // Leave small movements to the click gesture.
            if last.get() == (0.0, 0.0) && x.hypot(y) < 5.0 {
                return;
            }
            gesture.set_state(gtk::EventSequenceState::Claimed);
            let (dx, dy) = (x - last.get().0, y - last.get().1);
            last.set((x, y));
            let (width, height) = map.size();
            let mut camera = map.camera.get();
            camera.pan(dx, dy);
            camera.clamp(width, height);
            map.auto_fit.set(false);
            map.target.set(None);
            map.camera.set(camera);
            map.redraw();
        });
        self.canvas.add_controller(drag);

        let scroll = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::VERTICAL);
        let weak = Rc::downgrade(self);
        scroll.connect_scroll(move |_, _, dy| {
            let Some(map) = weak.upgrade() else {
                return glib::Propagation::Proceed;
            };
            let (width, height) = map.size();
            let (x, y) = map.pointer.get();
            let mut camera = map.destination();
            let factor = (-dy * 0.22).exp();
            camera.zoom_at(factor, x - width / 2.0, y - height / 2.0, width, height);
            map.auto_fit.set(false);
            map.move_to(camera);
            glib::Propagation::Stop
        });
        self.canvas.add_controller(scroll);

        let motion = gtk::EventControllerMotion::new();
        let weak = Rc::downgrade(self);
        motion.connect_motion(move |_, x, y| {
            if let Some(map) = weak.upgrade() {
                map.pointer.set((x, y));
                let name = if map.entry_at(x, y).is_some() {
                    "pointer"
                } else {
                    "grab"
                };
                map.canvas.set_cursor_from_name(Some(name));
            }
        });
        self.canvas.add_controller(motion);

        let click = gtk::GestureClick::new();
        let weak = Rc::downgrade(self);
        click.connect_released(move |_, presses, x, y| {
            let Some(map) = weak.upgrade() else { return };
            if let Some(index) = map.entry_at(x, y) {
                map.select_entry(index);
            } else if presses == 2 {
                map.fit();
            }
        });
        self.canvas.add_controller(click);

        self.canvas.set_has_tooltip(true);
        let weak = Rc::downgrade(self);
        self.canvas
            .connect_query_tooltip(move |_, x, y, _, tooltip| {
                let Some(map) = weak.upgrade() else {
                    return false;
                };
                let Some(index) = map.entry_at(f64::from(x), f64::from(y)) else {
                    return false;
                };
                let scene = map.scene.borrow();
                let entry = &scene.entries[index];
                tooltip.set_text(Some(&format!(
                    "Hop {}\n{}\n{}",
                    overlay::hop_ranges(&entry.hops),
                    entry.name,
                    entry.location
                )));
                true
            });
    }

    /// The index of the location at a position.
    fn entry_at(&self, x: f64, y: f64) -> Option<usize> {
        let (camera, size) = (self.camera.get(), self.size());
        self.scene
            .borrow()
            .entries
            .iter()
            .enumerate()
            .filter_map(|(index, entry)| {
                let (px, py) = overlay::entry_position(&camera, entry, size)?;
                Some((index, (px - x).hypot(py - y)))
            })
            .filter(|&(_, distance)| distance < 16.0)
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(index, _)| index)
    }

    /// Select the first hop of a location, or the next one on repeated clicks.
    fn select_entry(&self, index: usize) {
        let ttl = {
            let scene = self.scene.borrow();
            let hops = &scene.entries[index].hops;
            let current = hops.iter().position(|&ttl| Some(ttl) == scene.selected);
            hops[current.map_or(0, |i| (i + 1) % hops.len())]
        };
        if let Some(function) = self.on_select.borrow().as_ref() {
            function(ttl);
        }
    }

    fn controls(self: &Rc<Self>) -> gtk::Box {
        let controls = gtk::Box::builder()
            .spacing(6)
            .halign(gtk::Align::End)
            .valign(gtk::Align::Start)
            .margin_top(10)
            .margin_end(10)
            .css_classes(["map-controls"])
            .build();
        controls.append(&self.projection);
        let weak = Rc::downgrade(self);
        self.projection.connect_toggled(move |button| {
            let Some(map) = weak.upgrade() else { return };
            let globe = button.is_active();
            if map.session.settings().gui.globe != globe
                && let Err(err) = map.session.set("gui", "globe", Some(globe.into()))
            {
                eprintln!("{err:#}");
            }
            if map.auto_fit.get() {
                map.fit();
            } else {
                let (width, height) = map.size();
                let mut camera = map.destination();
                camera.morph = f64::from(u8::from(globe));
                camera.clamp(width, height);
                map.move_to(camera);
            }
        });
        type Action = fn(&Rc<Map>);
        let buttons: [(&str, &str, Action); 3] = [
            ("zoom-in-symbolic", "Zoom in", |map| map.zoom(1.6)),
            ("zoom-out-symbolic", "Zoom out", |map| map.zoom(1.0 / 1.6)),
            ("zoom-fit-best-symbolic", "Show the whole route", Self::fit),
        ];
        for (icon, tooltip, action) in buttons {
            let button = gtk::Button::builder()
                .icon_name(icon)
                .tooltip_text(tooltip)
                .build();
            let weak = Rc::downgrade(self);
            button.connect_clicked(move |_| {
                if let Some(map) = weak.upgrade() {
                    action(&map);
                }
            });
            controls.append(&button);
        }
        controls
    }
}

fn legend() -> gtk::Box {
    let legend = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(2)
        .halign(gtk::Align::Start)
        .valign(gtk::Align::End)
        .margin_start(12)
        .margin_bottom(12)
        .css_classes(["map-panel"])
        .can_target(false)
        .build();
    legend.append(
        &gtk::Label::builder()
            .label("Added latency")
            .xalign(0.0)
            .css_classes(["map-legend-title"])
            .build(),
    );
    for (latency, text) in Latency::ALL {
        let [r, g, b] = latency.color();
        let line = gtk::DrawingArea::builder()
            .content_width(18)
            .content_height(3)
            .valign(gtk::Align::Center)
            .build();
        line.set_draw_func(move |_, cr, width, height| {
            cr.set_source_rgb(r.into(), g.into(), b.into());
            cr.rectangle(0.0, 0.0, width.into(), height.into());
            let _ = cr.fill();
        });
        let row = gtk::Box::builder().spacing(8).build();
        row.append(&line);
        row.append(&gtk::Label::new(Some(text)));
        legend.append(&row);
    }
    legend
}

/// Whether the desktop allows for animations.
fn animations_enabled() -> bool {
    gdk::Display::default()
        .map(|display| gtk::Settings::for_display(&display))
        .is_some_and(|settings| settings.is_gtk_enable_animations())
}

/// Longitude and latitude in radians at which the sun is in the zenith, accurate to about a degree.
fn sun_position(unix_time: i64) -> (f64, f64) {
    // Days since noon of the first of January 2000.
    let days = (unix_time as f64 - 946_728_000.0) / 86_400.0;
    let anomaly = (357.529 + 0.985_600_28 * days).to_radians();
    let ecliptic =
        (280.459 + 0.985_647_36 * days + 1.915 * anomaly.sin() + 0.020 * (2.0 * anomaly).sin())
            .to_radians();
    let tilt = 23.439_f64.to_radians();
    let declination = (tilt.sin() * ecliptic.sin()).asin();
    let ascension = (tilt.cos() * ecliptic.sin()).atan2(ecliptic.cos());
    let sidereal = (280.460_618 + 360.985_647_366 * days).to_radians();
    (camera::wrap(ascension - sidereal), declination)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sun() {
        // The June solstice of 2024, 20:51 UTC, and noon UTC at the March equinox of 2024.
        let (lon, lat) = sun_position(1_718_916_660);
        assert!((lat.to_degrees() - 23.44).abs() < 0.1, "{lat}");
        assert!(
            (lon.to_degrees() + 132.3).abs() < 1.5,
            "{}",
            lon.to_degrees()
        );
        let (lon, lat) = sun_position(1_710_936_000);
        assert!(lat.to_degrees().abs() < 0.5);
        assert!(
            (lon.to_degrees() - 1.85).abs() < 1.0,
            "{}",
            lon.to_degrees()
        );
    }
}
