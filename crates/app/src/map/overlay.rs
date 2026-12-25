//! Pins and place names, drawn on top of the OpenGL map with crisp text.

use super::camera::Camera;
use super::scene::{MapEntry, Scene};
use gtk::prelude::*;
use gtk::subclass::prelude::*;
use gtk::{gdk, glib, graphene, gsk, pango};
use std::cell::RefCell;
use std::sync::OnceLock;

pub struct Place {
    pub name: &'static str,
    /// In radians.
    pub lon: f64,
    pub lat: f64,
    /// Smaller is more important.
    pub rank: u8,
    pub population: f64,
}

fn parse(text: &'static str) -> Vec<Place> {
    text.lines()
        .filter_map(|line| {
            let mut fields = line.split('\t');
            Some(Place {
                name: fields.next()?,
                lon: fields.next()?.parse::<f64>().ok()?.to_radians(),
                lat: fields.next()?.parse::<f64>().ok()?.to_radians(),
                rank: fields.next()?.parse().ok()?,
                population: fields.next().and_then(|p| p.parse().ok()).unwrap_or(0.0),
            })
        })
        .collect()
}

/// Cities and towns, the most important first.
pub fn places() -> &'static [Place] {
    static PLACES: OnceLock<Vec<Place>> = OnceLock::new();
    PLACES.get_or_init(|| parse(include_str!("../../assets/places.tsv")))
}

fn countries() -> &'static [Place] {
    static COUNTRIES: OnceLock<Vec<Place>> = OnceLock::new();
    COUNTRIES.get_or_init(|| parse(include_str!("../../assets/countries.tsv")))
}

type DrawFn = Box<dyn Fn(&gtk::Widget, &gtk::Snapshot)>;

#[derive(Default)]
pub struct CanvasImp {
    draw: RefCell<Option<DrawFn>>,
}

#[glib::object_subclass]
impl ObjectSubclass for CanvasImp {
    const NAME: &'static str = "TrippyMapCanvas";
    type Type = Canvas;
    type ParentType = gtk::Widget;
}

impl ObjectImpl for CanvasImp {}

impl WidgetImpl for CanvasImp {
    fn snapshot(&self, snapshot: &gtk::Snapshot) {
        if let Some(draw) = self.draw.borrow().as_ref() {
            draw(self.obj().upcast_ref(), snapshot);
        }
    }
}

glib::wrapper! {
    /// A widget which is drawn by a function using GTK's own GPU renderer.
    pub struct Canvas(ObjectSubclass<CanvasImp>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl Canvas {
    pub fn new(draw: impl Fn(&gtk::Widget, &gtk::Snapshot) + 'static) -> Self {
        let canvas: Self = glib::Object::new();
        canvas.imp().draw.replace(Some(Box::new(draw)));
        canvas
    }
}

fn rgba(r: f32, g: f32, b: f32, a: f32) -> gdk::RGBA {
    gdk::RGBA::new(r, g, b, a)
}

/// Rectangles which are taken already, to keep labels from overlapping.
struct Layout {
    taken: Vec<graphene::Rect>,
}

impl Layout {
    fn claim(&mut self, rect: graphene::Rect) -> bool {
        if self.taken.iter().any(|r| r.intersection(&rect).is_some()) {
            return false;
        }
        self.taken.push(rect);
        true
    }
}

/// Compact text for a list of hops, such as `3–5, 9`.
pub fn hop_ranges(hops: &[u8]) -> String {
    let mut hops = hops.to_vec();
    hops.sort_unstable();
    let mut ranges: Vec<(u8, u8)> = Vec::new();
    for hop in hops {
        match ranges.last_mut() {
            Some((_, end)) if hop <= end.saturating_add(1) => *end = hop,
            _ => ranges.push((hop, hop)),
        }
    }
    ranges
        .iter()
        .map(|&(start, end)| match end - start {
            0 => start.to_string(),
            1 => format!("{start}, {end}"),
            _ => format!("{start}–{end}"),
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// The position of an entry within the widget, unless it is on the far side of the globe.
pub fn entry_position(camera: &Camera, entry: &MapEntry, size: (f64, f64)) -> Option<(f64, f64)> {
    let (lon, lat) = (entry.longitude.to_radians(), entry.latitude.to_radians());
    let (x, y) = camera.project(lon, lat, 0.0)?;
    Some((x + size.0 / 2.0, y + size.1 / 2.0))
}

pub struct Options {
    pub labels: bool,
    /// The phase of the pulse around the selected location, from 0 to 1.
    pub pulse: f32,
}

pub fn draw(
    widget: &gtk::Widget,
    snapshot: &gtk::Snapshot,
    camera: &Camera,
    scene: &Scene,
    options: &Options,
) {
    let size = (f64::from(widget.width()), f64::from(widget.height()));
    let mut layout = Layout { taken: Vec::new() };
    snapshot.push_clip(&graphene::Rect::new(0.0, 0.0, size.0 as f32, size.1 as f32));

    // Reserve space for the pins first, then draw place names below them.
    let mut pins = Vec::new();
    for entry in &scene.entries {
        if let Some((x, y)) = entry_position(camera, entry, size) {
            let (x, y) = (x as f32, y as f32);
            layout
                .taken
                .push(graphene::Rect::new(x - 7.0, y - 7.0, 14.0, 14.0));
            pins.push((entry, x, y));
        }
    }
    pins.sort_by_key(|(entry, ..)| scene.is_selected(entry));
    let mut badges = Vec::new();
    for &(entry, x, y) in pins.iter().rev() {
        let text = widget.create_pango_layout(Some(&hop_ranges(&entry.hops)));
        text.set_font_description(Some(&font(widget, 0.88, pango::Weight::Bold)));
        let (w, h) = text.pixel_size();
        let (w, h) = (w as f32 + 12.0, h as f32 + 4.0);
        let spots = [
            (x + 10.0, y - h - 4.0),
            (x + 10.0, y + 4.0),
            (x - w - 10.0, y - h - 4.0),
            (x - w - 10.0, y + 4.0),
            (x - w / 2.0, y - h - 12.0),
            (x - w / 2.0, y + 12.0),
        ];
        let rect = spots
            .iter()
            .map(|&(x, y)| graphene::Rect::new(x, y, w, h))
            .find(|&rect| layout.claim(rect));
        // Without free space the badge is left out, unless it belongs to the selected hop.
        let rect = rect.or_else(|| {
            scene
                .is_selected(entry)
                .then(|| graphene::Rect::new(spots[0].0, spots[0].1, w, h))
        });
        badges.push((entry, text, rect));
    }
    if options.labels {
        draw_labels(widget, snapshot, camera, size, &mut layout);
    }
    for &(entry, x, y) in &pins {
        draw_pin(snapshot, x, y, scene.is_selected(entry), options.pulse);
    }
    for (entry, text, rect) in badges.iter().rev() {
        let Some(rect) = rect else { continue };
        let selected = scene.is_selected(entry);
        let (fill, ink) = if selected {
            (rgba(0.35, 1.0, 0.55, 1.0), rgba(0.02, 0.08, 0.04, 1.0))
        } else {
            (rgba(0.05, 0.09, 0.15, 0.86), rgba(0.93, 0.97, 1.0, 1.0))
        };
        let outline = gsk::RoundedRect::from_rect(*rect, rect.height() / 2.0);
        snapshot.push_rounded_clip(&outline);
        snapshot.append_color(&fill, rect);
        snapshot.pop();
        if !selected {
            snapshot.append_border(&outline, &[1.0; 4], &[rgba(0.6, 0.8, 0.95, 0.55); 4]);
        }
        snapshot.save();
        snapshot.translate(&graphene::Point::new(rect.x() + 6.0, rect.y() + 2.0));
        snapshot.append_layout(text, &ink);
        snapshot.restore();
    }
    snapshot.pop();
}

/// Change the size of a font, which is either in points or in pixels.
pub fn scale_font(font: &mut pango::FontDescription, scale: f64) {
    let size = f64::from(font.size()) * scale;
    if font.is_size_absolute() {
        font.set_absolute_size(size);
    } else {
        font.set_size(size as i32);
    }
}

fn font(widget: &gtk::Widget, scale: f64, weight: pango::Weight) -> pango::FontDescription {
    let mut font = widget
        .pango_context()
        .font_description()
        .unwrap_or_default();
    scale_font(&mut font, scale);
    font.set_weight(weight);
    font
}

fn circle(snapshot: &gtk::Snapshot, x: f32, y: f32, radius: f32, color: gdk::RGBA) {
    let rect = graphene::Rect::new(x - radius, y - radius, radius * 2.0, radius * 2.0);
    snapshot.push_rounded_clip(&gsk::RoundedRect::from_rect(rect, radius));
    snapshot.append_color(&color, &rect);
    snapshot.pop();
}

fn draw_pin(snapshot: &gtk::Snapshot, x: f32, y: f32, selected: bool, pulse: f32) {
    if selected {
        let color = |alpha| rgba(0.35, 1.0, 0.55, alpha);
        circle(
            snapshot,
            x,
            y,
            9.0 + 13.0 * pulse,
            color(0.35 * (1.0 - pulse)),
        );
        circle(snapshot, x, y, 9.0, color(0.35));
        circle(snapshot, x, y, 6.0, rgba(0.02, 0.05, 0.08, 1.0));
        circle(snapshot, x, y, 4.5, color(1.0));
    } else {
        circle(snapshot, x, y, 5.5, rgba(0.02, 0.05, 0.08, 1.0));
        circle(snapshot, x, y, 4.0, rgba(0.93, 0.97, 1.0, 1.0));
    }
}

fn draw_labels(
    widget: &gtk::Widget,
    snapshot: &gtk::Snapshot,
    camera: &Camera,
    size: (f64, f64),
    layout: &mut Layout,
) {
    const MAX_LABELS: usize = 60;
    // How far the map is zoomed in, in steps of doubling the size.
    let zoom = (camera.scale / 200.0).log2();
    let shadow = rgba(0.0, 0.02, 0.05, 0.85);
    let mut count = 0;
    let mut label =
        |place: &Place, text: &str, font: &pango::FontDescription, ink: gdk::RGBA, dot: bool| {
            let Some((x, y)) = camera.project(place.lon, place.lat, 0.0) else {
                return;
            };
            let at_limb = camera.morph > 0.5 && x.hypot(y) > camera.scale * 0.93;
            let (x, y) = (x + size.0 / 2.0, y + size.1 / 2.0);
            if at_limb
                || count >= MAX_LABELS
                || !(0.0..size.0).contains(&x)
                || !(0.0..size.1).contains(&y)
            {
                return;
            }
            let text = widget.create_pango_layout(Some(text));
            text.set_font_description(Some(font));
            let (w, h) = text.pixel_size();
            let (x, y, w, h) = (x as f32, y as f32, w as f32, h as f32);
            let left = if dot { x + 5.0 } else { x - w / 2.0 };
            let rect = graphene::Rect::new(left - 3.0, y - h / 2.0 - 1.0, w + 6.0, h + 2.0);
            if !layout.claim(rect) {
                return;
            }
            count += 1;
            if dot {
                circle(snapshot, x, y, 1.8, ink);
            }
            for (offset, color) in [(1.0, &shadow), (0.0, &ink)] {
                snapshot.save();
                snapshot.translate(&graphene::Point::new(left + offset, y - h / 2.0 + offset));
                snapshot.append_layout(&text, color);
                snapshot.restore();
            }
        };
    let country_font = font(widget, 0.86, pango::Weight::Semibold);
    if zoom < 5.5 {
        for country in countries() {
            if f64::from(country.rank) <= 2.3 + zoom.max(0.0) * 1.3 {
                let ink = rgba(0.72, 0.84, 0.93, 0.62);
                label(
                    country,
                    &country.name.to_uppercase(),
                    &country_font,
                    ink,
                    false,
                );
            }
        }
    }
    let city_font = font(widget, 0.86, pango::Weight::Normal);
    for place in places() {
        if f64::from(place.rank) > zoom * 1.55 - 1.2 {
            break;
        }
        label(
            place,
            place.name,
            &city_font,
            rgba(0.88, 0.93, 0.97, 0.88),
            true,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ranges() {
        assert_eq!(hop_ranges(&[4]), "4");
        assert_eq!(hop_ranges(&[5, 3, 4, 9, 9]), "3–5, 9");
        assert_eq!(hop_ranges(&[1, 2, 7]), "1, 2, 7");
    }

    #[test]
    fn names_are_parsed() {
        assert_eq!(places()[0].name, "Tokyo");
        assert!(countries().len() > 200);
    }
}
