//! Heads share oriented desktop coordinates. Winit draws one parent
//! framebuffer. KMS subtracts each head's pixel origin before painting.
use super::{Host, cursor::Shot, render::Bounds, wm::Input};
use smithay::{
    output::{Mode, Output, PhysicalProperties, Scale as Advertised, Subpixel},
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

/// Device pixels per logical unit, in the 120ths that fractional-scale-v1 uses.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(super) struct Scale(i32);
impl From<Scale> for Advertised {
    // Clients without the fractional protocol get the next whole scale.
    fn from(scale: Scale) -> Self {
        if scale.0 % 120 == 0 {
            Self::Integer(scale.0 / 120)
        } else {
            Self::Fractional(scale.factor())
        }
    }
}
impl Scale {
    pub const ONE: Self = Self::whole(1);

    /// Settings use the protocol's unit and are validated at load.
    pub fn new(scale: u32) -> Self {
        Self(scale as i32)
    }
    pub const fn whole(scale: i32) -> Self {
        Self(scale * 120)
    }
    pub fn factor(self) -> f64 {
        f64::from(self.0) / 120.
    }
    /// A length in pixels, half away from zero. Clients size their buffers
    /// with the same rule.
    pub fn pixels(self, length: i32) -> i32 {
        let twice = i64::from(length) * i64::from(self.0) * 2;
        let rounded = (twice + 120 * twice.signum()) / 240;
        rounded.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32
    }
    /// The logical length that fills these pixels best.
    pub fn logical(self, pixels: i32) -> i32 {
        ((i64::from(pixels) * 240 + i64::from(self.0)) / (2 * i64::from(self.0))) as i32
    }
}

type Region = smithay::utils::Rectangle<i32, Logical>;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) struct Projection {
    pub area: Rect,
    pub pixels: Bounds,
    pub scale: Scale,
}
impl Projection {
    /// An output that shows these pixels, placed left or right of x = 0.
    pub fn new(pixels: Bounds, scale: Scale, left: bool) -> Self {
        let width = scale.logical(pixels.size.w).max(1);
        Self {
            area: Rect {
                x: if left { -width } else { 0 },
                y: 0,
                width,
                height: scale.logical(pixels.size.h).max(1),
            },
            pixels,
            scale,
        }
    }
    pub fn origin(self, (x, y): (i32, i32)) -> Point<i32, Physical> {
        let far = |a: i32, b: i32| self.scale.pixels(a.saturating_sub(b));
        (
            self.pixels.loc.x.saturating_add(far(x, self.area.x)),
            self.pixels.loc.y.saturating_add(far(y, self.area.y)),
        )
            .into()
    }
    /// The pixels between the rounded edges of a region. Regions that touch
    /// stay touching, and the output's far edge is its last pixel.
    pub fn project(self, r: Region) -> Bounds {
        let near = self.origin(r.loc.into());
        let mut far = self.origin((r.loc.x + r.size.w, r.loc.y + r.size.h));
        let end = self.pixels.loc + self.pixels.size;
        if r.loc.x + r.size.w == self.area.x + self.area.width {
            far.x = end.x;
        }
        if r.loc.y + r.size.h == self.area.y + self.area.height {
            far.y = end.y;
        }
        Bounds::new(near, (far.x - near.x, far.y - near.y).into())
    }
    /// Where a surface starts, and the pixels of a region inside it. The start
    /// is a whole pixel and sizes ignore the position, so a buffer made for
    /// this scale is copied without resampling.
    pub fn surface(self, origin: (i32, i32), inner: Region) -> (Point<i32, Physical>, Bounds) {
        let start = self.origin(origin);
        let near = (
            self.scale.pixels(inner.loc.x),
            self.scale.pixels(inner.loc.y),
        );
        let far = (
            self.scale.pixels(inner.loc.x.saturating_add(inner.size.w)),
            self.scale.pixels(inner.loc.y.saturating_add(inner.size.h)),
        );
        let loc = (
            start.x.saturating_add(near.0),
            start.y.saturating_add(near.1),
        );
        let size = (far.0 - near.0, far.1 - near.1);
        (start, Bounds::new(loc.into(), size.into()))
    }
    pub fn logical(self, p: Point<f64, Logical>) -> Option<Point<f64, Logical>> {
        if !self.pixels.to_f64().to_logical(1.).contains(p) {
            return None;
        }
        let scale = self.scale.factor();
        let axis = |p: f64, pixel: i32, start: i32, length: i32| {
            // A rounded area can end inside the last pixel.
            let far = f64::from(length) - 1. / 256.;
            f64::from(start) + ((p - f64::from(pixel)) / scale).min(far)
        };
        Some(
            (
                axis(p.x, self.pixels.loc.x, self.area.x, self.area.width),
                axis(p.y, self.pixels.loc.y, self.area.y, self.area.height),
            )
                .into(),
        )
    }
    /// A desktop position in pixels, which may lie on another head.
    fn precise(self, at: Point<f64, Logical>) -> (f64, f64) {
        let scale = self.scale.factor();
        (
            f64::from(self.pixels.loc.x) + (at.x - f64::from(self.area.x)) * scale,
            f64::from(self.pixels.loc.y) + (at.y - f64::from(self.area.y)) * scale,
        )
    }
    /// The pixel under a desktop position.
    pub fn pixel(self, at: Point<f64, Logical>) -> Point<i32, Physical> {
        // Dividing by 1.6 and multiplying again can fall just short.
        let (x, y) = self.precise(at);
        ((x + 1e-6).floor() as i32, (y + 1e-6).floor() as i32).into()
    }
    /// The same position inside a surface that was drawn from this pixel.
    pub fn local(
        self,
        at: Point<f64, Logical>,
        start: Point<i32, Physical>,
    ) -> Point<f64, Logical> {
        let (x, y) = self.precise(at);
        let scale = self.scale.factor();
        (
            (x - f64::from(start.x)) / scale,
            (y - f64::from(start.y)) / scale,
        )
            .into()
    }
    pub fn bounds(self) -> Region {
        Region::new(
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
    /// Counts new pictures, and those that moved the cursor. They stay still
    /// while nothing visible changes and never restart, so none repeats.
    shown: (u64, u64),
    changed: bool,
    /// Something was submitted since the last layout.
    drawn: bool,
}
impl Head {
    /// Identifies what this output shows, if it shows anything yet.
    pub fn picture(&self, cursor: bool) -> Option<(u64, u64)> {
        self.drawn
            .then_some((self.shown.0, if cursor { self.shown.1 } else { 0 }))
    }
    pub fn submitted(&mut self, cursor: bool) {
        self.shown.0 += u64::from(std::mem::take(&mut self.changed));
        self.shown.1 += u64::from(cursor);
        self.drawn = true;
    }
    /// Pixels as the display receives them, before its own rotation.
    pub fn buffer_size(&self) -> Size<i32, Physical> {
        self.output
            .current_transform()
            .transform_size(self.projection.pixels.size)
    }
}
/// How long apps have to notice that a display is gone.
const NOTICE: std::time::Duration = std::time::Duration::from_secs(10);

pub(super) struct Outputs {
    pub heads: Vec<Head>,
    /// Displays that are gone, with the time. Removing one lets a new global
    /// take its number at once. An app that reads both messages together
    /// cannot tell them apart, and one that still binds the old number would
    /// be disconnected.
    gone: Vec<(std::time::Instant, GlobalId)>,
    pub display: DisplayHandle,
    next: u64,
    pub layout: u16,
    pub kms_refresh: [Option<i32>; 2],
    /// The kernel's names, for displays that Wadi drives itself.
    pub connectors: [Option<String>; 2],
    pub size: Size<i32, Physical>,
    /// Configured scales in 120ths by output name.
    pub scales: std::collections::BTreeMap<String, u32>,
    /// The scales changed, so the layout has to be computed again.
    pub rescale: bool,
}
impl Outputs {
    pub fn new(display: DisplayHandle) -> Self {
        Self {
            heads: Vec::new(),
            gone: Vec::new(),
            display,
            next: 0,
            layout: 0,
            kms_refresh: [None; 2],
            connectors: [None, None],
            size: Default::default(),
            scales: Default::default(),
            rescale: false,
        }
    }
    /// Another display can take over a slot. It is not the same output then.
    fn same(&self, head: &Head, port: u8) -> bool {
        head.port == port && head.output.name() == self.name(port)
    }
    pub fn get(&self, id: OutputId) -> Option<&Head> {
        self.heads.iter().find(|h| h.id == id)
    }
    /// Pixels changed. They count once their output is submitted.
    pub fn touch(&mut self, rect: Bounds) {
        for head in &mut self.heads {
            head.changed |= head.projection.pixels.overlaps(rect);
        }
    }
    /// Every output was submitted together.
    pub fn submitted(&mut self, old: &[Shot], new: &[Shot]) {
        for head in &mut self.heads {
            let on = |shots: &[Shot]| shots.iter().find(|s| s.head == head.id).copied();
            head.submitted(on(old) != on(new));
        }
    }
    pub fn membership(&self, root: &WlSurface, id: Option<OutputId>) {
        for head in &self.heads {
            if Some(head.id) == id {
                head.output.enter(root);
                super::scale::announce(root, head.projection.scale);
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
        let last = |pixels: i32, length: f64| {
            (f64::from(pixels - 1) / head.scale.factor()).min(length - 1. / 256.)
        };
        let far = (
            bounds.loc.x + last(head.pixels.size.w, bounds.size.w),
            bounds.loc.y + last(head.pixels.size.h, bounds.size.h),
        );
        let near = Point::<f64, Logical>::from((
            at.x.clamp(bounds.loc.x, far.0),
            at.y.clamp(bounds.loc.y, far.1),
        ));
        let distance = (near.x - at.x).powi(2) + (near.y - at.y).powi(2);
        if best.is_none_or(|(d, _)| distance < d) {
            best = Some((distance, near));
        }
    }
    best.map(|(_, near)| near)
}

fn layout(
    size: Size<i32, Physical>,
    preset: u16,
    scale: impl Fn(u8, Scale) -> Scale,
) -> Vec<(u8, Projection, Transform)> {
    let (w, h) = (size.w, size.h);
    if preset == 0 || w < 4 || h < 2 {
        let single = Projection::new(Bounds::from_size(size), scale(0, Scale::ONE), false);
        return vec![(0, single, Transform::Normal)];
    }
    let mut heads = Vec::new();
    if preset == 1 || preset == 4 {
        let pixels = Bounds::from_size((w / 2, h).into());
        heads.push((
            0,
            Projection::new(pixels, scale(0, Scale::ONE), true),
            Transform::Normal,
        ));
    }
    if preset != 3 {
        let pixels = Bounds::new((w / 2, 0).into(), (w / 4 * 2, h / 2 * 2).into());
        heads.push((
            1,
            Projection::new(pixels, scale(1, Scale::whole(2)), false),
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
        self.relayout(size);
    }
    /// Use new scales. A direct display computes its own layout.
    pub fn rescale(&mut self) {
        if std::mem::take(&mut self.outputs.rescale) && !self.outputs.size.is_empty() {
            self.relayout(self.outputs.size);
        }
    }
    fn relayout(&mut self, size: Size<i32, Physical>) {
        let scale = |port, default| self.outputs.scale(port, default);
        let heads = layout(size, self.outputs.layout, scale);
        self.apply_layout(size, heads);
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

        // The next change is early enough to clean up after earlier ones.
        let now = std::time::Instant::now();
        let display = self.outputs.display.clone();
        self.outputs.gone.retain(|(at, global)| {
            let keep = now.duration_since(*at) < NOTICE;
            if !keep {
                display.remove_global::<Host>(global.clone());
            }
            keep
        });

        for i in (0..self.outputs.heads.len()).rev() {
            if layout
                .iter()
                .any(|(port, _, _)| self.outputs.same(&self.outputs.heads[i], *port))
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
            self.outputs
                .display
                .disable_global::<Host>(old.global.clone());
            self.outputs.gone.push((now, old.global));
            self.dispatch(Input::Change(Change::Disconnect(old.id)));
        }
        for (port, projection, transform) in layout {
            let head = if let Some(i) = self
                .outputs
                .heads
                .iter()
                .position(|h| self.outputs.same(h, port))
            {
                &mut self.outputs.heads[i]
            } else {
                self.outputs.next += 1;
                let output = Output::new(
                    self.outputs.name(port),
                    PhysicalProperties {
                        size: (0, 0).into(),
                        subpixel: Subpixel::Unknown,
                        make: "Wadi".into(),
                        model: if self.outputs.connectors[port as usize].is_some() {
                            "display"
                        } else {
                            "window"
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
                    shown: (0, 0),
                    changed: true,
                    drawn: false,
                });
                &mut self.outputs.heads[index]
            };
            head.projection = projection;
            head.changed = true;
            head.drawn = false;
            let area = projection.area;
            let mode = Mode {
                size: transform.transform_size(projection.pixels.size),
                refresh: self.outputs.kms_refresh[port as usize].unwrap_or(0),
            };
            let old = head.output.current_mode();
            head.output.change_current_state(
                Some(mode),
                Some(transform),
                Some(projection.scale.into()),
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
        self.captures.relayout(&self.outputs.heads);
        // Clients then paint once, at the new scale and size.
        self.announce_scales();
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
            for (_, p, t) in layout((width, 720).into(), 1, |_, scale| scale) {
                let a = p.area;
                let point = (a.x + a.width - 1, a.y + a.height - 1);
                let Point { x, y, .. } = p.origin(point);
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
            scale: Scale::whole(scale),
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

    fn fractional(size: (i32, i32), scale: i32) -> Projection {
        let scale = Scale(scale);
        Projection {
            area: Rect {
                x: -300,
                y: 40,
                width: scale.logical(size.0),
                height: scale.logical(size.1),
            },
            pixels: Bounds::new((700, 0).into(), size.into()),
            scale,
        }
    }

    #[test]
    fn fractional_edges_meet_and_fill_the_output() {
        // Scales 1, 1.25, 1.33, 1.5, 1.6, 1.75, 2 and 2.4 on awkward modes.
        for scale in [120, 150, 160, 180, 192, 210, 240, 288] {
            for size in [(2560, 1600), (1366, 769), (1000, 767), (801, 599)] {
                let p = fractional(size, scale);
                assert_eq!(p.project(p.bounds()), p.pixels, "{scale} {size:?}");
                let end = p.pixels.loc.x + p.pixels.size.w;
                let mut last = p.pixels.loc.x;
                for x in 0..p.area.width {
                    let at = (p.area.x + x, p.area.y).into();
                    let column = p.project(Region::new(at, (1, 1).into()));
                    assert_eq!(column.loc.x, last, "a gap or overlap at {x}");
                    last = column.loc.x + column.size.w;
                }
                assert_eq!(last, end);
            }
        }
    }

    #[test]
    fn surfaces_keep_the_size_of_their_buffer_wherever_they_are() {
        for scale in [120, 150, 180, 192, 210] {
            let p = fractional((2560, 1600), scale);
            for x in -20..400 {
                for width in [1, 2, 331, 632] {
                    let inner = Region::new((13, 7).into(), (width, 5).into());
                    let (start, content) = p.surface((x, 50), inner);
                    let expected = Scale(scale).pixels(13 + width) - Scale(scale).pixels(13);
                    assert_eq!(content.size.w, expected);
                    assert_eq!(content.loc.x - start.x, Scale(scale).pixels(13));
                }
            }
        }
        // The protocol rounds half away from zero.
        assert_eq!(Scale(180).pixels(331), 497);
        assert_eq!(Scale(180).pixels(-331), -497);
        assert_eq!(Scale(192).pixels(632), 1011);
    }

    #[test]
    fn every_pixel_has_a_position_that_leads_back_to_it() {
        for scale in [120, 150, 160, 180, 192, 210, 240] {
            // Division errors show only at some offsets.
            let places = [(0, 0), (960, 0), (-1600, 0), (2133, 700)];
            for (size, (area, start)) in [(1366, 769), (1000, 767)]
                .into_iter()
                .flat_map(|size| places.map(|place| (size, place)))
            {
                let mut p = fractional(size, scale);
                p.area.x = area;
                p.pixels.loc.x = start;
                for x in 0..size.0 {
                    let pixel = (p.pixels.loc.x + x, p.pixels.loc.y + size.1 - 1);
                    let at = p
                        .logical((f64::from(pixel.0), f64::from(pixel.1)).into())
                        .unwrap();
                    assert!(p.bounds().to_f64().contains(at), "{scale} {x} {at:?}");
                    let found = p.pixel(at);
                    // An area that ends early hides at most its last pixel.
                    assert!(
                        (0..=1).contains(&(pixel.0 - found.x))
                            && (0..=1).contains(&(pixel.1 - found.y))
                            && (x == size.0 - 1 || pixel.0 == found.x),
                        "{scale} {pixel:?} {found:?}"
                    );
                    let near = p.local(at, found);
                    assert!(near.x > -1e-6 && near.x * p.scale.factor() < 1.);
                }
                let corner = confine((1e6, 1e6).into(), [p].into_iter()).unwrap();
                assert!(p.pixels.contains(p.pixel(corner)));
            }
        }
    }
}
