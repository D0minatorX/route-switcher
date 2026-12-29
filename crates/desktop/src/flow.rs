use crate::geometry::{Path, Point, Rect, paths};
use crate::ui::{label, row_for, text, toggle_class};
use gtk::{
    Orientation::{Horizontal, Vertical},
    cairo,
    prelude::*,
};
use serde_json::Value;
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

struct Pill {
    body: gtk::Box,
    title: gtk::Label,
    detail: gtk::Label,
}
impl Pill {
    fn new(icon: &str, name: &str) -> Self {
        let body = gtk::Box::new(Horizontal, 10);
        body.set_valign(gtk::Align::Center);
        body.add_css_class("flow-node");
        let glyph = gtk::Image::from_icon_name(icon);
        glyph.set_pixel_size(21);
        body.append(&glyph);
        let lines = gtk::Box::new(Vertical, 2);
        let title = label(name, "flow-title");
        let detail = label("Checking…", "flow-subtitle");
        lines.append(&title);
        lines.append(&detail);
        body.append(&lines);
        Self {
            body,
            title,
            detail,
        }
    }
}
pub struct Flow {
    pub widget: gtk::Overlay,
    pub layout: gtk::Box,
    sources: gtk::Box,
    pills: [Pill; 4],
    canvas: gtk::DrawingArea,
    active: Cell<[bool; 2]>,
    via: Cell<bool>,
    online: Cell<bool>,
    tick: RefCell<Option<gtk::TickCallbackId>>,
    pub phase: Cell<f64>,
}
impl Flow {
    pub fn new() -> Rc<Self> {
        let widget = gtk::Overlay::new();
        let canvas = gtk::DrawingArea::new();
        canvas.set_content_height(180);
        canvas.set_can_target(false);
        widget.set_child(Some(&canvas));
        let layout = gtk::Box::new(Horizontal, 0);
        layout.set_margin_bottom(22);
        layout.set_margin_end(24);
        layout.set_valign(gtk::Align::Center);
        let sources = gtk::Box::new(Vertical, 10);
        sources.set_hexpand(true);
        let pills = [
            Pill::new("network-wireless-symbolic", "Wi-Fi"),
            Pill::new("network-wired-symbolic", "Ethernet"),
            Pill::new("network-vpn-symbolic", "VPN"),
            Pill::new("network-workgroup-symbolic", "Internet"),
        ];
        sources.append(&pills[0].body);
        sources.append(&pills[1].body);
        layout.append(&sources);
        for pill in &pills[2..] {
            let gap = gtk::Box::new(Horizontal, 0);
            gap.set_size_request(58, 38);
            layout.append(&gap);
            layout.append(&pill.body);
        }
        pills[2].body.set_hexpand(true);
        widget.add_overlay(&layout);
        widget.set_measure_overlay(&layout, true);
        widget.set_tooltip_text(Some("Verified internet route. Moving dots show direction."));
        let flow = Rc::new(Self {
            widget,
            layout,
            canvas,
            sources,
            pills,
            active: Cell::default(),
            via: Cell::new(false),
            online: Cell::new(false),
            phase: Cell::new(0.),
            tick: RefCell::default(),
        });
        let weak = Rc::downgrade(&flow);
        flow.canvas.set_draw_func(move |_, cr, _, _| {
            if let Some(f) = weak.upgrade() {
                f.draw(cr)
            }
        });
        let weak = Rc::downgrade(&flow);
        flow.layout.connect_orientation_notify(move |layout| {
            if let Some(f) = weak.upgrade() {
                let narrow = layout.orientation() == Vertical;
                f.sources
                    .set_orientation(if narrow { Horizontal } else { Vertical });
                f.sources.set_homogeneous(narrow);
                for p in &f.pills[2..] {
                    p.body.set_halign(if narrow {
                        gtk::Align::Center
                    } else {
                        gtk::Align::Fill
                    });
                }
                f.canvas.set_content_height(if narrow { 326 } else { 180 });
                f.canvas.queue_draw();
            }
        });
        let weak = Rc::downgrade(&flow);
        flow.widget.connect_map(move |_| {
            if let Some(f) = weak.upgrade() {
                f.sync_clock()
            }
        });
        let weak = Rc::downgrade(&flow);
        flow.widget.connect_unmap(move |_| {
            if let Some(f) = weak.upgrade() {
                f.stop()
            }
        });
        let weak = Rc::downgrade(&flow);
        let settings = flow.widget.settings();
        let handler = settings.connect_gtk_enable_animations_notify(move |_| {
            if let Some(f) = weak.upgrade() {
                f.sync_clock()
            }
        });
        let handler = RefCell::new(Some(handler));
        flow.widget.connect_destroy(move |_| {
            if let Some(id) = handler.take() {
                settings.disconnect(id)
            }
        });
        flow
    }
    pub fn update(self: &Rc<Self>, data: &Value) {
        let e = &data["effective"];
        let via = e["vpn"] == true && e["device"].is_string();
        let source = (if via {
            &e["physical_device"]
        } else {
            &e["device"]
        })
        .as_str();
        let online = data["internet"] == "full";
        let mut active = [false; 2];
        for (i, key) in ["wifi", "ethernet"].iter().enumerate() {
            let r = row_for(data, key);
            let p = &self.pills[i];
            let combined = data["mode"] == "balance" && r["state"] == "connected";
            active[i] = combined
                || (source.is_some()
                    && data["devices"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .any(|r| r["type"] == *key && r["device"].as_str() == source));
            let detail = if data.is_null() {
                "Status unknown".into()
            } else if combined {
                "Internet source · combined".into()
            } else if active[i] {
                format!("Internet source · {}", source.unwrap_or_default())
            } else if r["state"] == "connected" {
                "Connected · local access".into()
            } else if r["carrier"] == true {
                "Cable connected".into()
            } else {
                "Not connected".into()
            };
            p.detail.set_text(&detail);
            toggle_class(&p.body, "active", active[i]);
        }
        let known = e["device"].is_string();
        let vpn = &self.pills[2];
        vpn.title.set_text(if via {
            "VPN"
        } else if known {
            "VPN not in use"
        } else {
            "Route unverified"
        });
        vpn.detail.set_text(if via {
            text(e, "device")
        } else if known {
            "Direct connection"
        } else {
            "Source unknown"
        });
        toggle_class(&vpn.body, "active", via);
        vpn.body.set_opacity(if via { 1. } else { 0.65 });
        self.pills[3].detail.set_text(match text(data, "internet") {
            "full" => "Available",
            "none" => "Unavailable",
            "portal" => "Sign-in required",
            "limited" => "Limited access",
            _ => "Unverified",
        });
        toggle_class(&self.pills[3].body, "active", online);
        self.active.set(active);
        self.via.set(via);
        self.online.set(online);
        self.sync_clock();
        self.canvas.queue_draw();
    }
    pub fn animating(&self) -> bool {
        self.tick.borrow().is_some()
    }
    fn stop(&self) {
        if let Some(id) = self.tick.borrow_mut().take() {
            id.remove();
        }
        self.canvas.queue_draw();
    }
    fn sync_clock(self: &Rc<Self>) {
        if !(self.online.get()
            && self.active.get().contains(&true)
            && self.widget.is_mapped()
            && self.widget.settings().is_gtk_enable_animations())
        {
            self.stop();
            return;
        }
        if self.animating() {
            return;
        }
        let weak = Rc::downgrade(self);
        let last = Cell::new(0);
        let id = self.widget.add_tick_callback(move |_, clock| {
            let Some(f) = weak.upgrade() else {
                return gtk::glib::ControlFlow::Break;
            };
            let now = clock.frame_time();
            if now - last.get() >= 33333 {
                f.phase.set((now as f64 * 0.000048) % 10000.);
                last.set(now);
                f.canvas.queue_draw();
            }
            gtk::glib::ControlFlow::Continue
        });
        *self.tick.borrow_mut() = Some(id);
    }
    pub fn paths(&self) -> Vec<Path> {
        let bounds = |i: usize| -> Option<Rect> {
            let r = self.pills[i].body.compute_bounds(&self.canvas)?;
            (r.width() > 0. && r.height() > 0.).then_some((
                r.x() as f64,
                r.y() as f64,
                r.width() as f64,
                r.height() as f64,
            ))
        };
        let (Some(a), Some(b), Some(v), Some(d)) = (bounds(0), bounds(1), bounds(2), bounds(3))
        else {
            return vec![];
        };
        let vertical = self.layout.orientation() == Vertical;
        let starts = [a, b].map(|(x, y, w, h)| {
            if vertical {
                (x + w / 2., y + h)
            } else {
                (x + w, y + h / 2.)
            }
        });
        let end = if vertical {
            (d.0 + d.2 / 2., d.1)
        } else {
            (d.0, d.1 + d.3 / 2.)
        };
        paths(starts, v, end, self.active.get(), self.via.get(), vertical)
    }
    fn draw(&self, cr: &cairo::Context) {
        let fg = self.canvas.color();
        let accent = adw::StyleManager::default().accent_color_rgba();
        for p in self.paths() {
            let c = if p.active { accent } else { fg };
            let color = |c: gtk::gdk::RGBA, a| {
                cr.set_source_rgba(c.red().into(), c.green().into(), c.blue().into(), a)
            };
            color(c, if p.active { 0.65 } else { 0.21 });
            cr.set_line_width(1.2);
            trace(cr, &p.points);
            let _ = cr.stroke();
            let &(x, y) = p.points.last().unwrap();
            if p.arrow
                && let Some(&(px, py)) = p.points.iter().rev().find(|pt| **pt != (x, y))
            {
                let angle = (y - py).atan2(x - px);
                cr.move_to(x, y);
                for a in [angle - 0.52, angle + 0.52] {
                    cr.line_to(x - 5. * a.cos(), y - 5. * a.sin());
                }
                cr.close_path();
                let _ = cr.fill();
            }
            if p.active && self.animating() {
                color(accent, 0.98);
                cr.set_line_width(2.2);
                cr.set_dash(&[3., 43.], -self.phase.get());
                trace(cr, &p.points);
                let _ = cr.stroke();
                cr.set_dash(&[], 0.);
            }
        }
    }
}
fn trace(cr: &cairo::Context, points: &[Point]) {
    cr.move_to(points[0].0, points[0].1);
    for three in points.windows(3) {
        let [(ax, ay), (x, y), (bx, by)] = [three[0], three[1], three[2]];
        let before = (ax - x).hypot(ay - y);
        let after = (bx - x).hypot(by - y);
        let r = 10f64.min(before / 2.).min(after / 2.);
        if r == 0. {
            cr.line_to(x, y);
        } else {
            cr.line_to(x + (ax - x) * r / before, y + (ay - y) * r / before);
            cr.curve_to(
                x,
                y,
                x,
                y,
                x + (bx - x) * r / after,
                y + (by - y) * r / after,
            );
        }
    }
    let (x, y) = points[points.len() - 1];
    cr.line_to(x, y);
}
