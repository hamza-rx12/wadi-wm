//! Heads share oriented desktop coordinates. Winit draws one parent
//! framebuffer. KMS subtracts each head's pixel origin before painting.
use super::{Host, render::Bounds, wm::Input};
use smithay::{
    output::{Mode, Output, PhysicalProperties, Scale, Subpixel},
    reexports::wayland_server::{
        DisplayHandle, backend::GlobalId, protocol::wl_surface::WlSurface,
    },
    utils::{Logical, Physical, Point, Size, Transform},
};
use wadi::{
    desktop::OutputId,
    layout::Rect,
    wm::{Change, Output as Facts},
};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) struct Projection {
    pub area: Rect,
    pub pixels: Bounds,
    pub scale: i32,
}
impl Projection {
    pub fn origin(self, (x, y): (i32, i32)) -> (i32, i32) {
        (
            self.pixels.loc.x + (x - self.area.x) * self.scale,
            self.pixels.loc.y + (y - self.area.y) * self.scale,
        )
    }
    pub fn project(self, r: smithay::utils::Rectangle<i32, Logical>) -> Bounds {
        Bounds::new(
            self.origin(r.loc.into()).into(),
            r.size.to_physical(self.scale),
        )
    }
    pub fn logical(self, p: Point<f64, Logical>) -> Option<Point<f64, Logical>> {
        if !self.pixels.to_f64().to_logical(1.).contains(p) {
            return None;
        }
        Some(
            (
                f64::from(self.area.x)
                    + (p.x - f64::from(self.pixels.loc.x)) / f64::from(self.scale),
                f64::from(self.area.y)
                    + (p.y - f64::from(self.pixels.loc.y)) / f64::from(self.scale),
            )
                .into(),
        )
    }
    /// The pixel under a desktop position, which may lie on another head.
    pub fn pixel(self, at: Point<f64, Logical>) -> Point<i32, Physical> {
        let scale = f64::from(self.scale);
        (
            self.pixels.loc.x + ((at.x - f64::from(self.area.x)) * scale).floor() as i32,
            self.pixels.loc.y + ((at.y - f64::from(self.area.y)) * scale).floor() as i32,
        )
            .into()
    }
    pub fn bounds(self) -> smithay::utils::Rectangle<i32, Logical> {
        smithay::utils::Rectangle::new(
            (self.area.x, self.area.y).into(),
            (self.area.width, self.area.height).into(),
        )
    }
}

pub(super) struct Head {
    pub id: OutputId,
    pub output: Output,
    pub projection: Projection,
    global: GlobalId,
    pub port: u8,
}
pub(super) struct Outputs {
    pub heads: Vec<Head>,
    display: DisplayHandle,
    next: u64,
    pub layout: u16,
    pub kms_refresh: [Option<i32>; 2],
    pub size: Size<i32, Physical>,
}
impl Outputs {
    pub fn new(display: DisplayHandle) -> Self {
        Self {
            heads: Vec::new(),
            display,
            next: 0,
            layout: 0,
            kms_refresh: [None; 2],
            size: Default::default(),
        }
    }
    pub fn get(&self, id: OutputId) -> Option<&Head> {
        self.heads.iter().find(|h| h.id == id)
    }
    pub fn membership(&self, root: &WlSurface, id: Option<OutputId>) {
        for head in &self.heads {
            if Some(head.id) == id {
                head.output.enter(root);
            } else {
                head.output.leave(root);
            }
        }
    }
}
/// Keep a position on some head. Outside all of them, take the nearest edge
/// so motion slides along a border and cannot rest in a gap or a notch.
pub(super) fn confine(
    at: Point<f64, Logical>,
    heads: impl Iterator<Item = Projection>,
) -> Option<Point<f64, Logical>> {
    let mut best: Option<(f64, Point<f64, Logical>)> = None;
    for head in heads.filter(|h| h.area.width > 0 && h.area.height > 0) {
        let bounds = head.bounds().to_f64();
        if bounds.contains(at) {
            return Some(at);
        }
        // The far edge is exclusive. Stop on the last device pixel.
        let last = 1. / f64::from(head.scale);
        let near = Point::<f64, Logical>::from((
            at.x.clamp(bounds.loc.x, bounds.loc.x + bounds.size.w - last),
            at.y.clamp(bounds.loc.y, bounds.loc.y + bounds.size.h - last),
        ));
        let distance = (near.x - at.x).powi(2) + (near.y - at.y).powi(2);
        if best.is_none_or(|(d, _)| distance < d) {
            best = Some((distance, near));
        }
    }
    best.map(|(_, near)| near)
}

fn layout(size: Size<i32, Physical>, preset: u16) -> Vec<(u8, Projection, Transform)> {
    let (w, h) = (size.w, size.h);
    let single = Projection {
        area: Rect {
            x: 0,
            y: 0,
            width: w,
            height: h,
        },
        pixels: Bounds::from_size(size),
        scale: 1,
    };
    if preset == 0 || w < 4 || h < 2 {
        return vec![(0, single, Transform::Normal)];
    }
    let mut heads = Vec::new();
    if preset == 1 || preset == 4 {
        heads.push((
            0,
            Projection {
                area: Rect {
                    x: -w / 2,
                    width: w / 2,
                    ..single.area
                },
                pixels: Bounds::from_size((w / 2, h).into()),
                scale: 1,
            },
            Transform::Normal,
        ));
    }
    if preset != 3 {
        heads.push((
            1,
            Projection {
                area: Rect {
                    x: 0,
                    y: 0,
                    width: w / 4,
                    height: h / 2,
                },
                pixels: Bounds::new((w / 2, 0).into(), (w / 4 * 2, h / 2 * 2).into()),
                scale: 2,
            },
            if preset == 4 {
                Transform::Normal
            } else {
                Transform::_90
            },
        ));
    }
    heads
}

impl Host {
    pub fn resize(&mut self, size: Size<i32, Physical>) {
        self.topology(size, self.outputs.layout);
    }
    pub fn topology(&mut self, size: Size<i32, Physical>, preset: u16) {
        if size.is_empty() || (size == self.outputs.size && self.outputs.layout == preset) {
            return;
        }
        self.outputs.layout = preset;
        self.apply_layout(size, layout(size, preset));
    }

    pub(super) fn apply_layout(
        &mut self,
        size: Size<i32, Physical>,
        layout: Vec<(u8, Projection, Transform)>,
    ) {
        self.cancel_pointer();
        self.presented.clear();
        self.cursor.presented.clear();
        #[cfg(feature = "nested-fixture")]
        if let Some(screen) = &mut self.screen {
            screen.invalidate();
        }
        self.outputs.size = size;

        for i in (0..self.outputs.heads.len()).rev() {
            if layout
                .iter()
                .any(|(port, _, _)| *port == self.outputs.heads[i].port)
            {
                continue;
            }
            let old = self.outputs.heads.remove(i);
            for view in self.mapped.values_mut() {
                old.output.leave(view.top.wl_surface());
                if view.head == Some(old.id) {
                    view.head = None;
                    view.slot = None;
                    view.motion = None;
                }
            }
            for popup in &self.popups.items {
                old.output.leave(popup.surface.wl_surface());
            }
            self.panels.items.retain(|p| {
                if p.head != old.id {
                    return true;
                }
                old.output.leave(p.surface.wl_surface());
                p.surface.send_close();
                false
            });
            if let Some(screen) = &mut self.screen {
                screen.remove(old.id);
            }
            self.outputs.display.remove_global::<Host>(old.global);
            self.dispatch(Input::Change(Change::Disconnect(old.id)));
        }
        for (port, projection, transform) in layout {
            let head = if let Some(i) = self.outputs.heads.iter().position(|h| h.port == port) {
                &mut self.outputs.heads[i]
            } else {
                self.outputs.next += 1;
                let output = Output::new(
                    format!("nested-{port}"),
                    PhysicalProperties {
                        size: (0, 0).into(),
                        subpixel: Subpixel::Unknown,
                        make: "Wadi".into(),
                        model: if self.outputs.kms_refresh[port as usize].is_some() {
                            "virtio"
                        } else {
                            "winit"
                        }
                        .into(),
                    },
                );
                let global = output.create_global::<Host>(&self.outputs.display);
                let index = self.outputs.heads.len();
                self.outputs.heads.push(Head {
                    id: OutputId(self.outputs.next),
                    output,
                    projection,
                    global,
                    port,
                });
                &mut self.outputs.heads[index]
            };
            head.projection = projection;
            let area = projection.area;
            let mode = Mode {
                size: transform.transform_size(projection.pixels.size),
                refresh: self.outputs.kms_refresh[port as usize].unwrap_or(0),
            };
            let old = head.output.current_mode();
            head.output.change_current_state(
                Some(mode),
                Some(transform),
                Some(Scale::Integer(projection.scale)),
                Some((area.x, area.y).into()),
            );
            head.output.set_preferred(mode);
            if let Some(old) = old.filter(|m| *m != mode) {
                head.output.delete_mode(old);
            }
            if let Some(screen) = &mut self.screen {
                screen.resize(head.id, area.width, area.height);
            }
        }
        self.report_outputs();
        self.restore_pointer();
        self.sync_focus();
        self.frames.full = true;
        trace_frame!(self, "outputs");
        self.dirty = true;
    }
    pub fn report_outputs(&mut self) {
        for i in 0..self.outputs.heads.len() {
            let head = &self.outputs.heads[i];
            let id = head.id;
            let area = head.projection.area;
            let facts = Facts {
                id,
                area,
                usable: self.panels.arrange(id, area),
            };
            let change = match self.engine.live().output(id) {
                Some(old) if *old == facts => continue,
                Some(_) => Change::Output(facts),
                None => Change::Connect(facts),
            };
            self.dispatch(Input::Change(change));
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn oriented_pixel_roundtrip() {
        for width in 1277..1284 {
            for (_, p, t) in layout((width, 720).into(), 1) {
                let a = p.area;
                let point = (a.x + a.width - 1, a.y + a.height - 1);
                let (x, y) = p.origin(point);
                assert_eq!(
                    p.logical((x as f64, y as f64).into()),
                    Some((point.0 as f64, point.1 as f64).into())
                );
                assert_eq!(p.project(p.bounds()), p.pixels);
                if t == Transform::_90 {
                    assert_eq!(t.transform_size(p.pixels.size).w, 720);
                }
            }
        }
    }

    fn head(x: i32, y: i32, width: i32, height: i32, scale: i32) -> Projection {
        Projection {
            area: Rect {
                x,
                y,
                width,
                height,
            },
            pixels: Bounds::from_size((width * scale, height * scale).into()),
            scale,
        }
    }

    #[test]
    fn confined_motion_slides_and_ignores_missing_outputs() {
        let heads = [head(-800, 0, 800, 600, 1), head(0, 0, 300, 400, 2)];
        let go = |x: f64, y: f64| confine((x, y).into(), heads.iter().copied()).unwrap();
        assert_eq!(go(-0.3, 10.), (-0.3, 10.).into());
        assert_eq!(
            go(5., 500.),
            (-1., 500.).into(),
            "notch below the right head"
        );
        assert_eq!(go(900., 200.), (299.5, 200.).into());
        assert_eq!(go(-900., -50.), (-800., 0.).into());
        assert_eq!(confine((1., 1.).into(), std::iter::empty()), None);
        assert_eq!(
            confine((1., 1.).into(), [head(0, 0, 0, 5, 1)].into_iter()),
            None
        );
    }

    #[test]
    fn generated_motion_never_leaves_generated_outputs() {
        let mut seed = 0x9e37_79b9_7f4a_7c15_u64;
        let mut next = |n: i32| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % n as u64) as i32
        };
        for _ in 0..300 {
            let mut at = Point::<f64, Logical>::from((0., 0.));
            // Each round is one topology. Gaps, overlap and notches all occur.
            for _ in 0..4 {
                let heads: Vec<_> = (0..1 + next(3))
                    .map(|_| {
                        head(
                            next(4000) - 2000,
                            next(4000) - 2000,
                            1 + next(1500),
                            1 + next(1500),
                            1 + next(3),
                        )
                    })
                    .collect();
                for _ in 0..40 {
                    at.x += f64::from(next(20_001) - 10_000) / 7.;
                    at.y += f64::from(next(20_001) - 10_000) / 7.;
                    at = confine(at, heads.iter().copied()).unwrap();
                    let on = heads
                        .iter()
                        .find(|h| h.bounds().to_f64().contains(at))
                        .expect("pointer left every output");
                    let mut local = on.pixel(at);
                    local -= on.pixels.loc;
                    assert!(Bounds::from_size(on.pixels.size).contains(local));
                }
            }
        }
    }
}
