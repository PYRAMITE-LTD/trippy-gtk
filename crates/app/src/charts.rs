//! Charts of round trip times and flows.

use crate::map::scale_font;
use gtk::prelude::*;
use gtk::{cairo, gdk};
use itertools::Itertools;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use trippy_gtk_protocol::{FlowSummary, Hop};

type Rgb = (f64, f64, f64);

struct Palette {
    ink: Rgb,
    accent: Rgb,
    lost: Rgb,
    grid: f64,
    series: f64,
}

impl Palette {
    /// Colors which suit the theme, told from the color of its text.
    fn of(widget: &impl IsA<gtk::Widget>) -> Self {
        let ink = widget.color();
        let ink = (ink.red().into(), ink.green().into(), ink.blue().into());
        let dark = ink.0 + ink.1 + ink.2 > 1.5;
        Self {
            ink,
            accent: if dark {
                hex(0x33_8c_ed)
            } else {
                hex(0x25_7d_e0)
            },
            lost: hex(0xdc_3c_3d),
            grid: if dark { 0.13 } else { 0.11 },
            series: if dark { 0.34 } else { 0.30 },
        }
    }
}

fn hex(rgb: u32) -> Rgb {
    let channel = |shift: u32| f64::from((rgb >> shift) & 0xff) / 255.0;
    (channel(16), channel(8), channel(0))
}

fn set_color(cr: &cairo::Context, color: Rgb, alpha: f64) {
    cr.set_source_rgba(color.0, color.1, color.2, alpha);
}

#[derive(Clone, Copy, PartialEq)]
enum Align {
    Left,
    Center,
    Right,
}

struct Plot<'a> {
    area: &'a gtk::DrawingArea,
    cr: &'a cairo::Context,
    palette: Palette,
    /// The edges of the plot, within the axis labels.
    left: f64,
    right: f64,
    top: f64,
    bottom: f64,
}

impl<'a> Plot<'a> {
    fn new(area: &'a gtk::DrawingArea, cr: &'a cairo::Context, left: f64) -> Self {
        Self {
            area,
            cr,
            palette: Palette::of(area),
            left,
            right: f64::from(area.width()) - 10.0,
            top: 8.0,
            bottom: f64::from(area.height()) - 20.0,
        }
    }

    fn width(&self) -> f64 {
        (self.right - self.left).max(1.0)
    }

    fn y(&self, value: f64, max: f64) -> f64 {
        self.bottom - (self.bottom - self.top) * (value / max).min(1.0)
    }

    /// Draw text, vertically centered at the given position.
    fn text(&self, text: &str, x: f64, y: f64, align: Align, alpha: f64) {
        let layout = self.area.create_pango_layout(Some(text));
        if let Some(mut font) = self.area.pango_context().font_description() {
            scale_font(&mut font, 0.85);
            layout.set_font_description(Some(&font));
        }
        let (w, h) = layout.pixel_size();
        let x = match align {
            Align::Left => x,
            Align::Center => x - f64::from(w) / 2.0,
            Align::Right => x - f64::from(w),
        };
        set_color(self.cr, self.palette.ink, alpha);
        self.cr.move_to(x, y - f64::from(h) / 2.0);
        pangocairo_show(self.cr, &layout);
    }

    /// Draw horizontal grid lines with labels, and return the value at the top of the plot.
    fn value_axis(&self, max: f64, unit: &str) -> f64 {
        let step = nice_step(max / 3.0);
        let top = (max / step).ceil().max(1.0) * step;
        let mut value = 0.0;
        while value <= top + step / 2.0 {
            let y = self.y(value, top).round() + 0.5;
            set_color(self.cr, self.palette.ink, self.palette.grid);
            self.cr.set_line_width(1.0);
            self.cr.move_to(self.left, y);
            self.cr.line_to(self.right, y);
            let _ = self.cr.stroke();
            let digits = usize::from(step < 1.0);
            self.text(
                &format!("{value:.digits$}{unit}"),
                self.left - 6.0,
                y,
                Align::Right,
                0.7,
            );
            value += step;
        }
        top
    }

    fn empty(&self) {
        let x = f64::midpoint(self.left, self.right);
        self.text(
            "No samples yet",
            x,
            f64::midpoint(self.top, self.bottom),
            Align::Center,
            0.6,
        );
    }
}

fn pangocairo_show(cr: &cairo::Context, layout: &gtk::pango::Layout) {
    pangocairo::functions::show_layout(cr, layout);
}

/// The smallest of 1, 2 or 5 times a power of ten which is not less than the given value.
fn nice_step(value: f64) -> f64 {
    let base = 10_f64.powf(value.max(0.1).log10().floor());
    [1.0, 2.0, 5.0, 10.0]
        .map(|factor| factor * base)
        .into_iter()
        .find(|&step| step >= value * 0.999)
        .unwrap_or(base * 10.0)
}

fn drawing_area(height: i32) -> gtk::DrawingArea {
    gtk::DrawingArea::builder()
        .content_height(height)
        .hexpand(true)
        .build()
}

/// Redraw whenever the pointer moves, keeping its position in the returned cell.
fn track_pointer(area: &gtk::DrawingArea) -> Rc<Cell<Option<(f64, f64)>>> {
    let pointer = Rc::new(Cell::new(None));
    let motion = gtk::EventControllerMotion::new();
    let (cell, widget) = (pointer.clone(), area.downgrade());
    motion.connect_motion(move |_, x, y| {
        cell.set(Some((x, y)));
        if let Some(widget) = widget.upgrade() {
            widget.queue_draw();
        }
    });
    let (cell, widget) = (pointer.clone(), area.downgrade());
    motion.connect_leave(move |_| {
        cell.set(None);
        if let Some(widget) = widget.upgrade() {
            widget.queue_draw();
        }
    });
    area.add_controller(motion);
    pointer
}

/// The recent samples of a single hop, the latest on the right.
pub struct SamplesChart {
    pub area: gtk::DrawingArea,
    samples: Rc<RefCell<Vec<f32>>>,
}

impl SamplesChart {
    pub fn new() -> Self {
        const PITCH: f64 = 4.0;
        let area = drawing_area(120);
        let samples = Rc::new(RefCell::new(Vec::<f32>::new()));
        let pointer = track_pointer(&area);
        area.set_draw_func({
            let samples = samples.clone();
            move |area, cr, _, _| {
                let samples = samples.borrow();
                let plot = Plot::new(area, cr, 46.0);
                let visible = &samples[..samples.len().min((plot.width() / PITCH) as usize)];
                if visible.is_empty() {
                    plot.empty();
                    return;
                }
                let max = visible.iter().copied().fold(0.0, f32::max);
                let top = plot.value_axis(f64::from(max), "");
                let hovered = pointer
                    .get()
                    .filter(|p| (plot.left..plot.right).contains(&p.0))
                    .map(|p| ((plot.right - p.0) / PITCH) as usize)
                    .filter(|&i| i < visible.len());
                for (i, &sample) in visible.iter().enumerate() {
                    let x = plot.right - PITCH * (i as f64 + 1.0);
                    let alpha = if hovered.is_none_or(|h| h == i) {
                        1.0
                    } else {
                        0.45
                    };
                    let y = if sample > 0.0 {
                        set_color(cr, plot.palette.accent, alpha);
                        plot.y(sample.into(), top).min(plot.bottom - 1.0)
                    } else {
                        set_color(cr, plot.palette.lost, alpha * 0.75);
                        plot.top
                    };
                    cr.rectangle(x, y, PITCH - 1.0, plot.bottom - y);
                    let _ = cr.fill();
                }
                let y = plot.bottom + 11.0;
                if let Some(i) = hovered {
                    let value = match visible[i] {
                        0.0 => "lost".to_string(),
                        ms => format!("{ms:.1} ms"),
                    };
                    let age = match i {
                        0 => "latest".to_string(),
                        1 => "1 round ago".to_string(),
                        i => format!("{i} rounds ago"),
                    };
                    plot.text(&format!("{value}, {age}"), plot.right, y, Align::Right, 1.0);
                } else {
                    plot.text("ms, latest on the right", plot.left, y, Align::Left, 0.7);
                    if visible.contains(&0.0) {
                        plot.text("■ red: lost", plot.right, y, Align::Right, 0.7);
                    }
                }
            }
        });
        Self { area, samples }
    }

    pub fn set(&self, samples: &[f32]) {
        self.samples.replace(samples.to_vec());
        self.area.queue_draw();
    }
}

/// How often each round trip time occurred for a single hop.
pub struct HistogramChart {
    pub area: gtk::DrawingArea,
    samples: Rc<RefCell<Vec<f32>>>,
}

impl HistogramChart {
    pub fn new() -> Self {
        const PITCH: f64 = 30.0;
        let area = drawing_area(120);
        let samples = Rc::new(RefCell::new(Vec::<f32>::new()));
        let pointer = track_pointer(&area);
        area.set_draw_func({
            let samples = samples.clone();
            move |area, cr, _, _| {
                let samples = samples.borrow();
                let plot = Plot::new(area, cr, 46.0);
                let buckets = frequency(&samples, ((plot.width() / PITCH) as usize).max(1));
                if buckets.is_empty() {
                    plot.empty();
                    return;
                }
                let share = |count: usize| count as f64 / samples.len() as f64 * 100.0;
                let max = buckets.iter().map(|b| share(b.1)).fold(0.0, f64::max);
                let top = plot.value_axis(max, "%");
                for (i, &(ms, count)) in buckets.iter().enumerate() {
                    let x = plot.left + PITCH * i as f64 + 3.0;
                    let y = plot.y(share(count), top);
                    let hovered = pointer
                        .get()
                        .is_some_and(|p| (x - 3.0..x + PITCH - 3.0).contains(&p.0));
                    set_color(cr, plot.palette.accent, if hovered { 1.0 } else { 0.85 });
                    bar(cr, x, y, PITCH - 6.0, plot.bottom);
                    let center = x + (PITCH - 6.0) / 2.0;
                    if hovered {
                        let text = format!("{count}×");
                        plot.text(&text, center, (y - 8.0).max(8.0), Align::Center, 1.0);
                    }
                    plot.text(
                        &ms.to_string(),
                        center,
                        plot.bottom + 11.0,
                        Align::Center,
                        0.7,
                    );
                }
            }
        });
        Self { area, samples }
    }

    pub fn set(&self, samples: &[f32]) {
        self.samples.replace(samples.to_vec());
        self.area.queue_draw();
    }
}

/// Fill a bar with a rounded top.
fn bar(cr: &cairo::Context, x: f64, y: f64, width: f64, bottom: f64) {
    use std::f64::consts::{FRAC_PI_2, PI};
    let r = 4.0_f64.min(bottom - y).max(0.0);
    cr.new_path();
    cr.move_to(x, bottom);
    cr.arc(x + r, y + r, r, PI, PI + FRAC_PI_2);
    cr.arc(x + width - r, y + r, r, PI + FRAC_PI_2, 2.0 * PI);
    cr.line_to(x + width, bottom);
    cr.close_path();
    let _ = cr.fill();
}

/// Group samples by millisecond, and return a window centered on the most frequent one.
fn frequency(samples: &[f32], max_buckets: usize) -> Vec<(u32, usize)> {
    let buckets: Vec<_> = samples
        .iter()
        .filter(|&&ms| ms > 0.0)
        .map(|&ms| ms as u32)
        .counts()
        .into_iter()
        .sorted_unstable()
        .collect();
    if buckets.len() <= max_buckets {
        return buckets;
    }
    let peak = buckets.iter().position_max_by_key(|b| b.1).unwrap_or(0);
    let start = peak
        .saturating_sub(max_buckets / 2)
        .min(buckets.len() - max_buckets);
    buckets[start..start + max_buckets].to_vec()
}

struct Series {
    ttl: u8,
    samples: Vec<f32>,
}

/// The recent samples of all hops, with the selected one standing out.
pub struct HopsChart {
    pub area: gtk::DrawingArea,
    data: Rc<RefCell<(Vec<Series>, Option<u8>)>>,
    zoom: Rc<Cell<usize>>,
    max_samples: Rc<Cell<usize>>,
}

impl HopsChart {
    pub fn new(on_select: impl Fn(u8) + 'static) -> Self {
        let area = drawing_area(200);
        area.set_vexpand(true);
        let data = Rc::new(RefCell::new((Vec::<Series>::new(), None)));
        let zoom = Rc::new(Cell::new(1));
        let max_samples = Rc::new(Cell::new(256));
        let pointer = track_pointer(&area);
        let nearest = Rc::new(Cell::new(None::<u8>));
        area.set_draw_func({
            let (data, zoom, max_samples) = (data.clone(), zoom.clone(), max_samples.clone());
            let nearest = nearest.clone();
            move |area, cr, _, _| {
                let (series, selected) = &*data.borrow();
                let count = (max_samples.get() / zoom.get()).max(2);
                draw_hops(area, cr, series, *selected, count, pointer.get(), &nearest);
            }
        });
        let click = gtk::GestureClick::new();
        click.connect_released(move |_, _, _, _| {
            if let Some(ttl) = nearest.get() {
                on_select(ttl);
            }
        });
        area.add_controller(click);
        Self {
            area,
            data,
            zoom,
            max_samples,
        }
    }

    pub fn set(&self, hops: &[Hop], selected: Option<u8>, max_samples: usize) {
        let series = hops
            .iter()
            .map(|hop| Series {
                ttl: hop.ttl,
                samples: hop.samples.clone(),
            })
            .collect();
        self.data.replace((series, selected));
        self.max_samples.set(max_samples);
        self.area.queue_draw();
    }

    pub fn zoom_in(&self) {
        self.zoom.set((self.zoom.get() + 1).min(16));
        self.area.queue_draw();
    }

    pub fn zoom_out(&self) {
        self.zoom.set((self.zoom.get() - 1).max(1));
        self.area.queue_draw();
    }
}

fn draw_hops(
    area: &gtk::DrawingArea,
    cr: &cairo::Context,
    series: &[Series],
    selected: Option<u8>,
    count: usize,
    pointer: Option<(f64, f64)>,
    nearest: &Cell<Option<u8>>,
) {
    let mut plot = Plot::new(area, cr, 52.0);
    plot.right -= 36.0;
    nearest.set(None);
    let max = series
        .iter()
        .flat_map(|s| s.samples.iter().take(count))
        .copied()
        .fold(0.0, f32::max);
    if max <= 0.0 {
        plot.empty();
        return;
    }
    let top = plot.value_axis(max.into(), "");
    let step = plot.width() / (count - 1) as f64;
    let x = |i: usize| plot.right - step * i as f64;
    let y = |ms: f32| plot.y(ms.into(), top);

    // The sample closest to the pointer.
    let hovered = pointer.and_then(|(px, py)| {
        let i = ((plot.right - px) / step).round().max(0.0) as usize;
        series
            .iter()
            .filter_map(|s| Some((s.ttl, i, *s.samples.get(i).filter(|&&ms| ms > 0.0)?)))
            .min_by(|a, b| (y(a.2) - py).abs().total_cmp(&(y(b.2) - py).abs()))
            .filter(|&(_, i, ms)| i < count && (y(ms) - py).abs() < 40.0)
    });

    let draw = |s: &Series, color: Rgb, alpha: f64, width: f64| {
        set_color(cr, color, alpha);
        cr.set_line_width(width);
        cr.set_line_join(cairo::LineJoin::Round);
        // Lost samples leave a gap in the line.
        let mut drawing = false;
        for (i, &ms) in s.samples.iter().take(count).enumerate() {
            if ms <= 0.0 {
                drawing = false;
            } else if drawing {
                cr.line_to(x(i), y(ms));
            } else {
                cr.move_to(x(i), y(ms));
                cr.line_to(x(i) - 0.01, y(ms));
                drawing = true;
            }
        }
        let _ = cr.stroke();
    };
    let is_selected = |s: &&Series| Some(s.ttl) == selected;
    for s in series.iter().filter(|s| !is_selected(s)) {
        draw(s, plot.palette.ink, plot.palette.series, 1.5);
    }
    if let Some(s) = series.iter().find(is_selected) {
        draw(s, plot.palette.accent, 1.0, 2.0);
        if let Some(&ms) = s.samples.iter().find(|&&ms| ms > 0.0) {
            plot.text(
                &format!("#{}", s.ttl),
                plot.right + 6.0,
                y(ms),
                Align::Left,
                1.0,
            );
        }
    }
    let axis = plot.bottom + 11.0;
    plot.text(
        &format!("{count} rounds ago"),
        plot.left,
        axis,
        Align::Left,
        0.7,
    );
    plot.text("latest", plot.right, axis, Align::Right, 0.7);
    let center = f64::midpoint(plot.left, plot.right);
    if let Some((ttl, i, ms)) = hovered {
        nearest.set(Some(ttl));
        let color = if Some(ttl) == selected {
            plot.palette.accent
        } else {
            plot.palette.ink
        };
        set_color(cr, color, 1.0);
        cr.arc(x(i), y(ms), 4.0, 0.0, std::f64::consts::TAU);
        let _ = cr.fill();
        plot.text(
            &format!("Hop {ttl}: {ms:.1} ms, round −{i}"),
            center,
            axis,
            Align::Center,
            1.0,
        );
    } else {
        plot.text("Round trip time (ms)", center, axis, Align::Center, 0.7);
    }
}

type Flows = (Vec<FlowSummary>, u64, u64);

/// The number of rounds seen for each flow. Clicking a bar selects the flow.
pub struct FlowsChart {
    pub area: gtk::DrawingArea,
    /// The flows by number of rounds, the selected flow, and the flow of the latest round.
    data: Rc<RefCell<Flows>>,
}

const FLOW_PITCH: f64 = 40.0;

impl FlowsChart {
    pub fn new(on_select: impl Fn(u64) + 'static) -> Self {
        let area = drawing_area(96);
        area.set_cursor(gdk::Cursor::from_name("pointer", None).as_ref());
        let data = Rc::new(RefCell::new(Flows::default()));
        area.set_draw_func({
            let data = data.clone();
            move |area, cr, _, _| {
                let (flows, selected, current) = &*data.borrow();
                let mut plot = Plot::new(area, cr, 10.0);
                plot.top = 18.0;
                let max = flows.iter().map(|f| f.rounds).max().unwrap_or(1).max(1) as f64;
                for (i, flow) in flows.iter().enumerate() {
                    let x = plot.left + FLOW_PITCH * i as f64;
                    let y = plot.y(flow.rounds as f64, max).min(plot.bottom - 2.0);
                    if flow.id == *selected {
                        set_color(cr, plot.palette.accent, 1.0);
                    } else {
                        set_color(cr, plot.palette.ink, plot.palette.series);
                    }
                    bar(cr, x, y, FLOW_PITCH - 6.0, plot.bottom);
                    let center = x + (FLOW_PITCH - 6.0) / 2.0;
                    let rounds = flow.rounds.to_string();
                    plot.text(&rounds, center, y - 9.0, Align::Center, 0.8);
                    let marker = if flow.id == *current { "▸" } else { "" };
                    let label = format!("{marker}#{}", flow.id);
                    plot.text(&label, center, plot.bottom + 11.0, Align::Center, 0.8);
                }
            }
        });
        let click = gtk::GestureClick::new();
        let flows = data.clone();
        click.connect_released(move |_, _, x, _| {
            let index = ((x - 10.0) / FLOW_PITCH).max(0.0) as usize;
            let flow = flows.borrow().0.get(index).map(|flow| flow.id);
            if let Some(flow) = flow {
                on_select(flow);
            }
        });
        area.add_controller(click);
        Self { area, data }
    }

    pub fn set(&self, flows: Vec<FlowSummary>, selected: u64, current: u64) {
        self.area
            .set_content_width((20.0 + FLOW_PITCH * flows.len() as f64) as i32);
        self.data.replace((flows, selected, current));
        self.area.queue_draw();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frequency_window() {
        let rtts = |samples: &[f32], max| -> Vec<u32> {
            frequency(samples, max).into_iter().map(|b| b.0).collect()
        };
        assert!(rtts(&[0.0, 0.0], 9).is_empty());
        assert_eq!(rtts(&[1.0, 2.0, 3.9], 9), [1, 2, 3]);
        assert_eq!(rtts(&[1.0, 2.0, 3.0, 3.0, 4.0, 5.0], 3), [2, 3, 4]);
        assert_eq!(rtts(&[1.0, 1.0, 2.0, 3.0, 4.0], 3), [1, 2, 3]);
        assert_eq!(rtts(&[1.0, 2.0, 3.0, 4.0, 5.0, 5.0], 3), [3, 4, 5]);
    }

    #[test]
    fn steps() {
        assert_eq!(nice_step(1.0), 1.0);
        assert_eq!(nice_step(1.1), 2.0);
        assert_eq!(nice_step(33.0), 50.0);
        assert_eq!(nice_step(70.0), 100.0);
    }
}
