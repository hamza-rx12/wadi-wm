use super::{
    Host, Result,
    blur::{self, Backdrop},
    cursor::Shot,
    effects::{Brush, Effects, Shape, View, faded},
    layer::{Sheet, altered},
    outputs::Projection,
    popup::Owner,
};
use wadi::desktop::OutputId;
type Region = Rectangle<i32, smithay::utils::Logical>;
use smithay::{
    backend::{
        renderer::{
            Color32F, Frame, Renderer,
            element::{
                Kind,
                surface::{WaylandSurfaceRenderElement, render_elements_from_surface_tree},
            },
            gles::GlesRenderer,
            utils::draw_render_elements,
        },
        winit::WinitGraphicsBackend,
    },
    desktop::utils::{bbox_from_surface_tree, send_frames_surface_tree},
    utils::{Physical, Point, Rectangle, Transform},
    wayland::{compositor::with_states, shell::xdg::SurfaceCachedState},
};
use std::time::Instant;

use wadi::layout::{Slot, WindowId};
pub(super) type Bounds = Rectangle<i32, Physical>;

/// A few disjoint rectangles. A cursor far from other damage must not
/// repaint everything between them, and blending twice would be visible.
#[derive(Clone, Default, PartialEq, Debug)]
pub(super) struct Regions(Vec<Bounds>);

impl Regions {
    const LIMIT: usize = 6;

    pub fn add(&mut self, mut rect: Bounds) {
        if rect.is_empty() {
            return;
        }
        while let Some(i) = self.0.iter().position(|r| r.overlaps(rect)) {
            rect = rect.merge(self.0.swap_remove(i));
        }
        self.0.push(rect);
        if self.0.len() > Self::LIMIT {
            let all = self.0.iter().copied().reduce(|a, b| a.merge(b));
            self.0.clear();
            self.0.extend(all);
        }
    }

    pub fn rects(&self) -> &[Bounds] {
        &self.0
    }

    pub fn clip(&self, by: Bounds) -> Vec<Bounds> {
        self.0.iter().filter_map(|r| r.intersection(by)).collect()
    }

    /// Parts of a rectangle to draw on one head, relative to that head. The
    /// others can add damage outside it. GLES moves such a rectangle inside
    /// its target instead of dropping it, so never pass one on.
    fn within(&self, rect: Bounds, head: Bounds) -> Vec<Bounds> {
        let mut rects = rect
            .intersection(head)
            .map(|rect| self.clip(rect))
            .unwrap_or_default();
        for rect in &mut rects {
            rect.loc -= head.loc;
        }
        rects
    }

    #[cfg(feature = "nested-fixture")]
    pub fn area(&self) -> i32 {
        self.0.iter().map(|r| r.size.w * r.size.h).sum()
    }
}

impl From<Bounds> for Regions {
    fn from(rect: Bounds) -> Self {
        let mut regions = Self::default();
        regions.add(rect);
        regions
    }
}

const OPAQUE: u16 = 1000;

/// What to draw. Panels above the windows can be left out.
#[derive(Clone, Copy)]
pub(super) struct Picture<'a> {
    pub layers: &'a [Placement],
    pub shadows: &'a [Shadow],
    pub shots: &'a [Shot],
    pub above: bool,
}

/// What one frame shows: windows, their shadows and the cursors.
pub(super) type Scene<'a> = (&'a [Placement], &'a [Shadow], &'a [Shot]);

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Placement {
    color: [u8; 3],
    pub popup: Option<u64>,
    pub anchor: (i32, i32),
    pub slot: Slot,
    pub origin: (i32, i32),
    pub head: OutputId,
    /// Everything drawn, borders included.
    pub pixels: Bounds,
    /// The pixel where the surface tree starts.
    pub start: Point<i32, Physical>,
    /// The visible part of the client's own image.
    pub content: Option<Bounds>,
    /// Round corners of the frame and of the image inside its border, also
    /// where a side is off screen.
    round: Option<(Shape, Shape)>,
    /// In thousandths.
    opacity: u16,
    /// How far the blur behind it reaches, in pixels.
    pub blur: i32,
}

pub(super) fn geometry(
    root: &smithay::reexports::wayland_server::protocol::wl_surface::WlSurface,
) -> Rectangle<i32, smithay::utils::Logical> {
    let bbox = bbox_from_surface_tree(root, (0, 0));
    with_states(root, |s| {
        s.cached_state
            .get::<SurfaceCachedState>()
            .current()
            .geometry
    })
    .and_then(|g| g.intersection(bbox))
    .unwrap_or(bbox)
}

enum Draw<'a, T> {
    Backdrop(&'a Backdrop, Shape, Vec<Bounds>),
    Shadow(&'a Shadow, Vec<Bounds>),
    Image(T),
}

/// The soft dark shape around a window's frame. It is kept apart from the
/// windows, since it can outlast one that left the screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Shadow {
    pub head: OutputId,
    window: WindowId,
    /// A floating window casts it on those below. Tiles lie side by side, so
    /// theirs stay under all windows and never darken a neighbor.
    floating: bool,
    frame: Shape,
    /// How far it reaches, in pixels.
    soft: i32,
    /// Of the shadow and of the window's edge, in thousandths.
    opacity: [u16; 2],
    pixels: Bounds,
}

impl Shadow {
    fn new(
        head: OutputId,
        projection: Projection,
        slot: Slot,
        geometry: Region,
        radius: i32,
        (size, opacity): (u8, u16),
    ) -> Option<Self> {
        let soft = projection.scale.pixels(size.into());
        let at = slot.content(geometry.size.into())?;
        let frame = Shape::new(
            outline(projection, slot, geometry, (at.x, at.y)).1,
            projection.scale.pixels(radius),
        );
        let mut shadow = Self {
            head,
            window: slot.id,
            floating: slot.floating,
            frame,
            soft,
            opacity: [opacity, OPAQUE],
            pixels: Bounds::default(),
        };
        let mut reach = shadow.shape().rect;
        reach.loc -= (soft, soft).into();
        reach.size += (2 * soft, 2 * soft).into();
        shadow.pixels = reach
            .intersection(work_area(projection, slot))?
            .intersection(projection.pixels)
            .filter(|r| !r.is_empty())?;
        Some(shadow)
    }

    /// Whether it is drawn below or with one of these windows.
    pub fn under(&self, layers: &[Placement]) -> bool {
        !self.floating || layers.iter().any(|l| l.slot.id == self.window)
    }

    /// Lower than the window, as if light came from above. Its corners are
    /// rounder the softer it is.
    fn shape(&self) -> Shape {
        let mut rect = self.frame.rect;
        // Unlike a plain addition, this cannot overflow far off the screen.
        rect.loc += (0, self.soft / 4).into();
        Shape::new(rect, self.frame.radius + self.soft)
    }

    /// Those of tiled windows lie under all windows, so their order says
    /// nothing and a new focus must not look like a change.
    pub fn sort(shadows: &mut [Self]) {
        shadows.sort_by_key(|s| (s.head.0, s.floating, (!s.floating).then_some(s.window)));
    }

    fn draw<R>(
        &self,
        frame: &mut R::Frame<'_, '_>,
        brush: &Brush,
        full: Bounds,
        areas: Vec<Bounds>,
    ) -> std::result::Result<(), R::Error>
    where
        R: Renderer + Effects,
    {
        let local = |mut shape: Shape| {
            shape.rect.loc -= full.loc;
            shape
        };
        let window = local(self.frame);
        // Under the window only the corner squares can show it.
        let (corners, _) = window.split(&areas);
        let mut areas = Bounds::subtract_rects_many(areas, [window.rect]);
        areas.extend(corners);
        let [opacity, edge] = self.opacity.map(|v| f32::from(v) / f32::from(OPAQUE));
        let hole = Some((window, edge));
        let color = Color32F::new(0., 0., 0., opacity);
        let shape = local(self.shape());
        R::fill(frame, brush, shape, self.soft, hole, color, &areas)
    }
}

fn work_area(projection: Projection, slot: Slot) -> Bounds {
    let area = slot.area();
    projection.project(Region::new(
        (area.x, area.y).into(),
        (area.width, area.height).into(),
    ))
}

/// Where the surface tree starts, the frame with its border and the content,
/// all without a clip.
fn outline(
    projection: Projection,
    slot: Slot,
    geometry: Region,
    at: (i32, i32),
) -> (Point<i32, Physical>, Bounds, Bounds) {
    let origin = (
        at.0.saturating_sub(geometry.loc.x),
        at.1.saturating_sub(geometry.loc.y),
    );
    let size = (
        slot.width.min(geometry.size.w),
        slot.height.min(geometry.size.h),
    );
    let (start, content) = projection.surface(origin, Region::new(geometry.loc, size.into()));
    // Every side gets the same whole number of pixels, whatever the position.
    let border = projection.scale.pixels(slot.border);
    let outer = Bounds::new(
        content.loc - Point::from((border, border)),
        content.size + smithay::utils::Size::from((2 * border, 2 * border)),
    );
    (start, outer, content)
}

fn placement(
    head: OutputId,
    projection: Projection,
    slot: Slot,
    geometry: Rectangle<i32, smithay::utils::Logical>,
    radius: i32,
) -> Option<Placement> {
    let f = slot.frame(geometry.size.into())?;
    let origin = (
        f.x.saturating_sub(geometry.loc.x),
        f.y.saturating_sub(geometry.loc.y),
    );
    let (start, outer, content) = outline(projection, slot, geometry, (f.x, f.y));
    let round = (radius > 0).then(|| {
        let frame = Shape::new(outer, projection.scale.pixels(radius));
        (frame, frame.inset(projection.scale.pixels(slot.border)))
    });
    let pixels = outer
        .intersection(work_area(projection, slot))?
        .intersection(projection.pixels)
        .filter(|r| !r.is_empty())?;
    Some(Placement {
        head,
        pixels,
        color: [0; 3],
        popup: None,
        anchor: (f.x, f.y),
        slot,
        origin,
        start,
        content: content.intersection(pixels).filter(|r| !r.is_empty()),
        round,
        opacity: OPAQUE,
        blur: 0,
    })
}

/// Draw client images. A size or scale the renderer cannot represent leaves
/// that image out. It must never end the session of every other client.
pub(super) fn draw_client<R>(
    frame: &mut R::Frame<'_, '_>,
    scale: f64,
    elements: &[WaylandSurfaceRenderElement<R>],
    clips: &[Bounds],
) where
    R: Renderer + smithay::backend::renderer::ImportAll,
    R::TextureId: Clone + 'static,
    R::Error: 'static,
{
    skipped(draw_render_elements(frame, scale, elements, clips));
}

fn skipped<T>(drawn: std::result::Result<T, impl std::fmt::Display>) {
    static REPORTED: std::sync::Once = std::sync::Once::new();
    if let Err(error) = drawn {
        REPORTED.call_once(|| {
            diagnostic!("wadi-nested: skipped a client image that cannot be drawn: {error}");
        });
    }
}

// Compare stack positions as well as rectangles so restacking also repaints
// overlapping content. Use one conservative bounding box for each kind.
pub(super) fn damage<T: Painted>(old: &[T], new: &[T]) -> Option<Bounds> {
    (0..old.len().max(new.len()))
        .filter(|&i| old.get(i) != new.get(i))
        .flat_map(|i| [old.get(i), new.get(i)])
        .flatten()
        .map(|p| p.pixels())
        .reduce(|a, b| a.merge(b))
}

pub(super) trait Painted: PartialEq {
    fn pixels(&self) -> Bounds;
}

impl Painted for Placement {
    fn pixels(&self) -> Bounds {
        self.pixels
    }
}

impl Painted for Shadow {
    fn pixels(&self) -> Bounds {
        self.pixels
    }
}

impl super::popup::Popups {
    fn append_layers(
        &mut self,
        outputs: &super::outputs::Outputs,
        place: Placement,
        projection: Projection,
        layers: &mut Vec<Placement>,
        changed: &mut Option<Bounds>,
    ) {
        for popup in self
            .items
            .iter_mut()
            .filter(|p| p.owner == Owner::Window(place.slot.id) && p.surface.alive())
        {
            let Some(parent) = layers
                .iter()
                .rev()
                .find(|l| l.slot.id == place.slot.id && l.popup == popup.parent)
            else {
                continue;
            };
            if popup.needs_configure() {
                popup.configure(parent.anchor, projection.bounds(), None);
            }
            if !popup.mapped() {
                continue;
            }
            let Some(rect) = popup.geometry() else {
                continue;
            };
            let root = popup.surface.wl_surface();
            let actual = geometry(root);
            let x = parent.anchor.0.saturating_add(rect.loc.x);
            let y = parent.anchor.1.saturating_add(rect.loc.y);
            let origin = (
                x.saturating_sub(actual.loc.x),
                y.saturating_sub(actual.loc.y),
            );
            let size = (
                rect.size.w.min(actual.size.w),
                rect.size.h.min(actual.size.h),
            );
            let (start, content) = projection.surface(origin, Region::new(actual.loc, size.into()));
            let Some(pixels) = content
                .intersection(projection.pixels)
                .filter(|r| !r.is_empty())
            else {
                continue;
            };
            outputs.membership(root, Some(place.head));
            if std::mem::take(&mut popup.damaged) {
                *changed = Some(pixels.merge(changed.unwrap_or(pixels)));
            }
            layers.push(Placement {
                popup: Some(popup.id),
                anchor: (x, y),
                origin,
                start,
                pixels,
                content: Some(pixels),
                round: None,
                opacity: OPAQUE,
                blur: 0,
                ..place
            });
        }
    }
}

impl Host {
    pub(super) fn render(
        &mut self,
        backend: &mut WinitGraphicsBackend<GlesRenderer>,
        start: Instant,
    ) -> Result<()> {
        let size = backend.window_size();
        let full = Bounds::from_size(size);
        let shots = self.cursor_shots();
        if let Some(screen) = &mut self.screen {
            let (renderer, mut fb) = backend.bind()?;
            let mut covers = Vec::new();
            for head in &self.outputs.heads {
                if let Some(root) = screen.root(head.id) {
                    let p = head.projection;
                    let scale = p.scale.factor();
                    let elements: Vec<WaylandSurfaceRenderElement<GlesRenderer>> =
                        render_elements_from_surface_tree(
                            renderer,
                            root,
                            p.pixels.loc,
                            scale,
                            1.,
                            Kind::Unspecified,
                        );
                    covers.push((p.pixels, scale, elements));
                }
            }
            let mut cursors = Vec::with_capacity(shots.len());
            for shot in &shots {
                let elements = self.cursor.elements(renderer, shot, Default::default())?;
                cursors.push((shot.rect, elements));
            }
            let mut frame = renderer.render(&mut fb, size, Transform::Flipped180)?;
            frame.clear(Color32F::new(0., 0., 0., 1.), &[full])?;
            for (clip, scale, elements) in covers {
                draw_client(&mut frame, scale, &elements, &[clip]);
            }
            for (clip, elements) in cursors {
                elements.draw(&mut frame, &[clip])?;
            }
            let _sync = frame.finish()?;
            drop(fb);
            backend.submit(Some(&[full]))?;
            self.frames.submitted(full.into());
            self.outputs.touch(full);
            self.outputs.submitted(&self.cursor.presented, &shots);
            self.cursor.presented = shots;
            for head in &self.outputs.heads {
                if let Some(root) = screen.root(head.id) {
                    send_frames_surface_tree(root, &head.output, start.elapsed(), None, |_, _| {
                        Some(head.output.clone())
                    });
                }
            }
            #[cfg(feature = "nested-fixture")]
            {
                self.counts.submissions += 1;
                if !self.outputs.heads.is_empty() {
                    screen.submitted(self.counts.submissions);
                }
                trace_frame!(self, "swap");
            }
            self.cursor_root(|root, output| {
                send_frames_surface_tree(root, output, start.elapsed(), None, |_, _| {
                    Some(output.clone())
                })
            });
            self.refresh_pointer();
            return Ok(());
        }
        let (layers, shadows, changed) = self.scene(full);
        let sheets = self.sheets();
        let clean = changed.is_none()
            && self.cursor.presented == shots
            && self.shadows == shadows
            && self.panels.presented == sheets;
        #[cfg(feature = "nested-fixture")]
        let clean = clean && !self.counts.boxes;
        let scene = (&layers[..], &shadows[..], &sheets[..]);
        let mut regions = timed!(self, damage, self.changes(scene, changed));
        for rect in regions.rects() {
            self.outputs.touch(*rect);
        }
        self.cursor.damage(&shots, &mut regions);
        // Even a rounded or still offscreen sample must arm the parent's
        // next frame callback. A bare request_redraw would spin here. A panel
        // beyond the edge also needs a frame to answer its own callback.
        if regions.rects().is_empty() && (self.dirty || self.panels.presented != sheets) {
            regions.add(Bounds::from_size((1, 1).into()));
        }
        if regions.rects().is_empty() {
            self.scratch = layers;
            return Ok(());
        }
        timed!(
            self,
            draw,
            self.draw(backend, (&layers, &shadows, &shots), full, &regions, clean)
        )?;
        self.frames.submitted(regions);
        self.outputs.submitted(&self.cursor.presented, &shots);
        self.cursor.presented = shots;
        self.scratch = std::mem::replace(&mut self.presented, layers);
        self.shadows = shadows;
        self.panels.presented = sheets;
        #[cfg(feature = "nested-fixture")]
        {
            self.counts.submissions += 1;
            trace_frame!(self, "swap");
        }
        let now = start.elapsed();
        self.presented_roots(|root, output| {
            send_frames_surface_tree(root, output, now, None, |_, _| Some(output.clone()))
        });
        self.refresh_pointer();
        Ok(())
    }

    pub(super) fn presented_roots(
        &mut self,
        mut visit: impl FnMut(
            &smithay::reexports::wayland_server::protocol::wl_surface::WlSurface,
            &smithay::output::Output,
        ),
    ) {
        if let Some(screen) = &self.screen {
            for head in &self.outputs.heads {
                if let Some(root) = screen.root(head.id) {
                    visit(root, &head.output);
                }
            }
            return self.cursor_root(visit);
        }
        for (index, place) in self.presented.iter().enumerate() {
            if place.popup.is_none()
                && let Some(view) = self.mapped.get_mut(&place.slot.id)
            {
                view.presented_index = Some(index);
            }
            let Some(root) = self.layer_surface(place) else {
                continue;
            };
            let Some(head) = self.outputs.get(place.head) else {
                continue;
            };
            visit(root, &head.output);
        }
        for p in self.panels.items.iter().filter(|p| self.panel_shown(p)) {
            let Some(head) = self.outputs.get(p.head) else {
                continue;
            };
            visit(p.surface.wl_surface(), &head.output);
        }
        for shown in self.panel_popups() {
            visit(shown.popup.surface.wl_surface(), &shown.head.output);
        }
        self.cursor_root(visit);
    }

    // A cursor is paced by the first head that shows it.
    fn cursor_root(
        &self,
        mut visit: impl FnMut(
            &smithay::reexports::wayland_server::protocol::wl_surface::WlSurface,
            &smithay::output::Output,
        ),
    ) {
        for icon in [true, false] {
            let mut shots = self.cursor.presented.iter();
            if let Some(shot) = shots.find(|s| s.icon == icon)
                && let Some(surface) = self.cursor.surface_of(shot)
                && let Some(head) = self.outputs.get(shot.head)
            {
                visit(surface, &head.output);
            }
        }
    }

    pub(super) fn scene(&mut self, full: Bounds) -> (Vec<Placement>, Vec<Shadow>, Option<Bounds>) {
        let now = Instant::now();
        let focus = self.keyboard.current_focus();
        let mut changed = self.frames.full.then_some(full);
        let mut layers = std::mem::take(&mut self.scratch);
        layers.clear();
        // This never allocates without a shadow.
        let mut shadows = Vec::new();
        for id in &self.stack {
            let head = self.mapped.get(id).and_then(|v| v.head);
            let cover = head.and_then(|head| self.cover(head));
            // Only the fullscreen window and its dialogs are drawn there.
            let hidden = cover.is_some_and(|cover| !self.belongs(*id, cover));
            let Some(view) = self.mapped.get_mut(id) else {
                continue;
            };
            let root = view.top.wl_surface();
            let Some(head) = head.filter(|_| !hidden).and_then(|id| self.outputs.get(id)) else {
                self.outputs.membership(root, None);
                continue;
            };
            let covering = cover == Some(*id);
            let target = if covering {
                view.motion = None;
                let size = geometry(root).size;
                super::fullscreen::covering(*id, head.projection.area, (size.w, size.h))
            } else {
                view.slot
            };
            let actual = geometry(root);
            // Corners would leave gaps at the edges of the screen, and a shadow
            // would fall on the bars.
            let flat = covering || target.is_some_and(|slot| slot.maximized);
            let radius = if flat {
                0
            } else {
                self.engine.corner_radius.into()
            };
            let mut shadow = None;
            let place = target.and_then(|mut slot| {
                if let Some(motion) = view.motion {
                    let (sample, active) = motion.sample(slot, now);
                    slot = sample;
                    if !active {
                        view.motion = None;
                    }
                    self.dirty |= active;
                    trace_frame!(self, "motion {active}");
                }
                if self.engine.shadow.0 > 0 && !flat {
                    let look = self.engine.shadow;
                    shadow = Shadow::new(head.id, head.projection, slot, actual, radius, look);
                }
                placement(head.id, head.projection, slot, actual, radius)
            });
            let Some(mut place) = place else {
                shadows.extend(shadow);
                self.outputs.membership(root, None);
                continue;
            };
            self.outputs.membership(root, Some(head.id));
            let focused = focus.as_ref() == Some(root)
                || self
                    .popups
                    .grabbed()
                    .is_some_and(|p| p.owner == Owner::Window(*id) && p.mapped());
            place.color = if covering {
                // Whatever the window leaves open is black.
                place.pixels = head.projection.pixels;
                place.round = None;
                [0; 3]
            } else {
                place.opacity = self.engine.opacity[usize::from(focused)];
                if place.opacity < OPAQUE && !self.blur.failed.get() {
                    place.blur = head.projection.scale.pixels(self.engine.blur.into());
                }
                self.engine.colors[usize::from(focused)]
            };
            if let Some(mut shadow) = shadow {
                if place.slot.border == 0 {
                    shadow.opacity[1] = place.opacity;
                }
                shadows.push(shadow);
            }
            if std::mem::take(&mut view.damaged) {
                view.revision += 1;
                changed = Some(place.pixels.merge(changed.unwrap_or(place.pixels)));
            }
            layers.push(place);
            self.popups.append_layers(
                &self.outputs,
                place,
                head.projection,
                &mut layers,
                &mut changed,
            );
        }
        for p in self.popups.items.iter().filter(|p| p.mapped()) {
            let window = matches!(p.owner, Owner::Window(_));
            if window && !layers.iter().any(|l| l.popup == Some(p.id)) {
                self.outputs.membership(p.surface.wl_surface(), None);
            }
        }
        Shadow::sort(&mut shadows);
        (layers, shadows, changed)
    }

    /// What differs from the last frame, besides the cursor. The parts stay
    /// apart, since a bar at the top and a window at the bottom would share a
    /// box as large as the screen.
    pub(super) fn changes(
        &self,
        (layers, shadows, sheets): (&[Placement], &[Shadow], &[Sheet]),
        changed: Option<Bounds>,
    ) -> Regions {
        let mut regions = Regions::default();
        let moved = damage(&self.presented, layers);
        let shaded = damage(&self.shadows, shadows);
        for rect in [changed, moved, shaded].into_iter().flatten() {
            regions.add(rect);
        }
        let panels = || altered(&self.panels.presented, sheets);
        let mut desktops = Vec::new();
        for sheet in panels().filter(|s| !s.above() && !s.pixels.is_empty()) {
            regions.add(sheet.pixels);
            desktops.push(sheet.head);
        }
        blur::spread(layers, &desktops, &mut regions);
        // No blur shows these.
        for sheet in panels().filter(|s| s.above()) {
            regions.add(sheet.pixels);
        }
        regions
    }

    pub(super) fn paint<R>(
        &self,
        renderer: &mut R,
        fb: &mut R::Framebuffer<'_>,
        (layers, shadows, shots): Scene<'_>,
        full: Bounds,
        repaint: &Regions,
        transform: Transform,
    ) -> Result<smithay::backend::renderer::sync::SyncPoint>
    where
        R: Renderer
            + Effects
            + smithay::backend::renderer::ImportAll
            + smithay::backend::renderer::ImportMem,
        R::TextureId: Send + Clone + 'static,
        R::Error: 'static,
    {
        let clipped = |rect: Bounds| {
            let rects = repaint.within(rect, full);
            (!rects.is_empty()).then_some(rects)
        };
        let size = transform.transform_size(full.size);
        // An output transform says how the display turns the picture. Painting
        // has to turn it the other way first.
        let transform = transform.invert();
        // Every direct frame passes here, so none can show a window while
        // the screen is locked.
        if let Some(screen) = &self.screen {
            let mut draws = Vec::new();
            for head in &self.outputs.heads {
                let proj = head.projection;
                if let Some(root) = screen.root(head.id)
                    && let Some(clip) = clipped(proj.pixels)
                {
                    let scale = proj.scale.factor();
                    let elements: Vec<WaylandSurfaceRenderElement<R>> =
                        render_elements_from_surface_tree(
                            renderer,
                            root,
                            proj.pixels.loc - full.loc,
                            scale,
                            1.,
                            Kind::Unspecified,
                        );
                    draws.push((clip, scale, elements));
                }
            }
            let mut cursors = Vec::new();
            for shot in shots {
                if let Some(clip) = clipped(shot.rect) {
                    cursors.push((clip, self.cursor.elements(renderer, shot, full.loc)?));
                }
            }
            let mut frame = renderer.render(fb, size, transform)?;
            frame.clear(Color32F::new(0., 0., 0., 1.), &repaint.within(full, full))?;
            for (clip, scale, elements) in draws {
                draw_client(&mut frame, scale, &elements, &clip);
            }
            for (clip, elements) in cursors {
                elements.draw(&mut frame, &clip)?;
            }
            return Ok(frame.finish()?);
        }
        self.prepare_blur(renderer, layers, shadows, full);
        let picture = Picture {
            layers,
            shadows,
            shots,
            above: true,
        };
        self.compose(renderer, fb, picture, full, repaint, transform)
    }

    /// Draw into a target with the given transform of the renderer.
    pub(super) fn compose<R>(
        &self,
        renderer: &mut R,
        fb: &mut R::Framebuffer<'_>,
        picture: Picture<'_>,
        full: Bounds,
        repaint: &Regions,
        transform: Transform,
    ) -> Result<smithay::backend::renderer::sync::SyncPoint>
    where
        R: Renderer
            + Effects
            + smithay::backend::renderer::ImportAll
            + smithay::backend::renderer::ImportMem,
        R::TextureId: Send + Clone + 'static,
        R::Error: 'static,
    {
        let Picture {
            layers,
            shadows,
            shots,
            above: panels_above,
        } = picture;
        let clipped = |rect: Bounds| {
            let rects = repaint.within(rect, full);
            (!rects.is_empty()).then_some(rects)
        };
        let local = |mut shape: Shape| {
            shape.rect.loc -= full.loc;
            shape
        };
        let size = transform.invert().transform_size(full.size);
        let kept = self.blur.kept.borrow();
        let fades = layers.iter().any(|p| p.opacity < OPAQUE) && renderer.fades();
        let shaded = !shadows.is_empty() || layers.iter().any(|p| p.round.is_some() || p.blur > 0);
        let brush = shaded
            .then(|| renderer.shaders())
            .flatten()
            .map(|shaders| Brush {
                shaders,
                view: View {
                    size: full.size,
                    transform,
                },
            });
        let mut draws = Vec::with_capacity(layers.len());
        for above in [false, true] {
            if above && !panels_above {
                break;
            }
            for p in self
                .panels
                .items
                .iter()
                .filter(|p| self.panel_shown(p) && p.above() == above)
            {
                let Some(head) = self.outputs.get(p.head) else {
                    continue;
                };
                let proj = head.projection;
                let scale = proj.scale.factor();
                let (start, shown) = p.place(proj);
                if let Some(clip) = shown.and_then(clipped) {
                    let elements: Vec<WaylandSurfaceRenderElement<R>> =
                        render_elements_from_surface_tree(
                            renderer,
                            p.surface.wl_surface(),
                            start - full.loc,
                            scale,
                            1.,
                            Kind::Unspecified,
                        );
                    let content = Some((clip, scale, elements));
                    draws.push(Draw::Image((Vec::new(), None, content, None, 1.)));
                }
            }
            if above {
                break;
            }
            // None is for all tiles.
            let shade = |floating: Option<WindowId>| {
                let of = move |s: &&Shadow| s.floating.then_some(s.window) == floating;
                let shadows = brush.iter().flat_map(|_| shadows).filter(of);
                shadows.filter_map(|s| Some(Draw::Shadow(s, clipped(s.pixels)?)))
            };
            draws.extend(shade(None));
            for place in layers {
                if place.popup.is_none() {
                    draws.extend(shade(Some(place.slot.id)));
                }
                let Some(head) = self.outputs.get(place.head) else {
                    continue;
                };
                let proj = head.projection;
                let scale = proj.scale.factor();
                let Some(mut outer) = clipped(place.pixels) else {
                    continue;
                };
                let Some(root) = self.layer_surface(place) else {
                    continue;
                };
                let content = place.content.and_then(clipped).map(|clip| {
                    let elements: Vec<WaylandSurfaceRenderElement<R>> =
                        render_elements_from_surface_tree(
                            renderer,
                            root,
                            place.start - full.loc,
                            scale,
                            1.,
                            Kind::Unspecified,
                        );
                    (clip, scale, elements)
                });
                let round = brush
                    .as_ref()
                    .zip(place.round)
                    .map(|(brush, round)| (brush, local(round.0), local(round.1)));
                let color = place.popup.is_none().then_some(place.color);
                let alpha = if fades {
                    f32::from(place.opacity) / f32::from(OPAQUE)
                } else {
                    1.
                };
                if alpha < 1.
                    && let Some(mut content) = place.content
                {
                    // Show what is behind the window, not its border color.
                    content.loc -= full.loc;
                    let corner = round.map_or(Vec::new(), |(_, shape, _)| shape.split(&outer).0);
                    outer = Bounds::subtract_rects_many(outer, [content]);
                    // Corner squares hold both the border and the image.
                    outer = Bounds::subtract_rects_many(outer, corner.iter().copied());
                    if brush.is_some()
                        && place.blur > 0
                        && let Some(backdrop) = blur::find(&kept, place)
                    {
                        let shape = match round {
                            // Its edge disappears under the border.
                            Some((_, frame, image)) if frame != image => frame.inset(1),
                            Some((_, _, image)) => image,
                            None => Shape::new(content, 0),
                        };
                        let clip = place.content.and_then(clipped).unwrap_or_default();
                        let mut areas = Bounds::subtract_rects_many(clip, corner.iter().copied());
                        areas.extend(&corner);
                        draws.push(Draw::Backdrop(backdrop, shape, areas));
                    }
                    outer.extend(corner);
                }
                draws.push(Draw::Image((outer, color, content, round, alpha)));
            }
        }
        let popups = if panels_above {
            self.panel_popups()
        } else {
            Vec::new()
        };
        for shown in popups {
            if let Some(clip) = shown.pixels.and_then(clipped) {
                let scale = shown.head.projection.scale.factor();
                let elements: Vec<WaylandSurfaceRenderElement<R>> =
                    render_elements_from_surface_tree(
                        renderer,
                        shown.popup.surface.wl_surface(),
                        shown.start - full.loc,
                        scale,
                        1.,
                        Kind::Unspecified,
                    );
                let content = Some((clip, scale, elements));
                draws.push(Draw::Image((Vec::new(), None, content, None, 1.)));
            }
        }
        let mut cursors = Vec::new();
        for shot in shots {
            if let Some(clip) = clipped(shot.rect) {
                cursors.push((clip, self.cursor.elements(renderer, shot, full.loc)?));
            }
        }
        let mut frame = renderer.render(fb, size, transform)?;
        frame.clear(
            Color32F::new(0.05, 0.06, 0.08, 1.),
            &repaint.within(full, full),
        )?;
        for draw in draws {
            let (outer, color, content, round, alpha) = match draw {
                Draw::Image(image) => image,
                Draw::Backdrop(backdrop, shape, areas) => {
                    if let Some(brush) = &brush {
                        let mut place = backdrop.area();
                        place.loc -= full.loc;
                        R::backdrop(&mut frame, brush, shape, &backdrop.image, place, &areas)?;
                    }
                    continue;
                }
                Draw::Shadow(shadow, areas) => {
                    if let Some(brush) = &brush {
                        shadow.draw::<R>(&mut frame, brush, full, areas)?;
                    }
                    continue;
                }
            };
            if let Some(color) = color {
                let [r, g, b] = color.map(|v| f32::from(v) / 255.);
                let color = Color32F::new(r, g, b, 1.);
                if let Some((brush, shape, image)) = round {
                    let (corners, rest) = shape.split(&outer);
                    frame.clear(color, &rest)?;
                    // Without a border, keep its color from showing around the
                    // image.
                    let fill = if image == shape {
                        shape.inset(1)
                    } else {
                        shape
                    };
                    let hole = (alpha < 1.).then_some((image, alpha));
                    R::fill(&mut frame, brush, fill, 0, hole, color, &corners)?;
                } else {
                    frame.clear(color, &outer)?;
                }
            }
            if let Some((clip, scale, elements)) = content {
                let client = |frame: &mut _, areas: &[Bounds]| {
                    if alpha < 1. {
                        skipped(faded::<R>(frame, scale, &elements, areas, alpha));
                    } else {
                        draw_client::<R>(frame, scale, &elements, areas);
                    }
                };
                if let Some((brush, _, shape)) = round {
                    let (corners, rest) = shape.split(&clip);
                    client(&mut frame, &rest);
                    skipped(R::image(
                        &mut frame, brush, shape, scale, &elements, &corners, alpha,
                    ));
                } else {
                    client(&mut frame, &clip);
                }
            }
        }
        for (clip, elements) in cursors {
            elements.draw(&mut frame, &clip)?;
        }
        Ok(frame.finish()?)
    }

    // Only unchanged, disjoint tiles on the most recent buffer qualify.
    // Translucent content blends against the border color beneath it.
    fn borders(&self, layers: &[Placement]) -> Option<Vec<(Color32F, Vec<Bounds>)>> {
        use smithay::backend::renderer::utils::with_renderer_surface_state;
        if !self.panels.items.is_empty() || self.presented.len() != layers.len() {
            return None;
        }
        // Bound the pairwise overlap check and submit at most two sets
        // of four strips. Focus can reorder otherwise unchanged tiles.
        if layers.len() > 8 {
            return None;
        }
        let mut borders = Vec::new();
        for (i, place) in layers.iter().enumerate() {
            if place.popup.is_some()
                || place.round.is_some()
                || (place.blur > 0 && place.slot.floating)
                || layers[..i].iter().any(|p| p.pixels.overlaps(place.pixels))
            {
                return None;
            }
            let old = self
                .presented
                .get(self.mapped.get(&place.slot.id)?.presented_index?)?;
            if old == place {
                continue;
            }
            let recolored = Placement {
                color: place.color,
                ..*old
            };
            if borders.len() == 2 || recolored != *place {
                return None;
            }
            let content = place.content?;
            // Cover partly visible units too.
            let scale = self.outputs.get(place.head)?.projection.scale.factor();
            let mut local = content.to_f64();
            local.loc -= place.start.to_f64();
            let local = local.to_logical(scale).to_i32_up::<i32>();
            let opaque = with_renderer_surface_state(self.layer_surface(place)?, |s| {
                s.opaque_regions()
                    .is_some_and(|rs| rs.iter().any(|r| r.contains_rect(local)))
            })?;
            if !opaque {
                return None;
            }
            let strips = place.pixels.subtract_rect(content);
            // Painting a border here would erase the cursor above it.
            if strips.is_empty()
                || strips
                    .iter()
                    .any(|s| self.cursor.presented.iter().any(|c| c.rect.overlaps(*s)))
            {
                return None;
            }
            let [r, g, b] = place.color.map(|v| f32::from(v) / 255.);
            borders.push((Color32F::new(r, g, b, 1.), strips));
        }
        (!borders.is_empty()).then_some(borders)
    }

    fn draw(
        &mut self,
        backend: &mut WinitGraphicsBackend<GlesRenderer>,
        scene: Scene<'_>,
        full: Bounds,
        changed: &Regions,
        clean: bool,
    ) -> Result<()> {
        // EGL age is defined only after binding the resized surface.
        let repaint = if changed.rects() == [full] {
            changed.clone()
        } else {
            drop(backend.bind()?.1);
            let age = backend.buffer_age().unwrap_or(0);
            trace_frame!(self, "age {age}");
            if clean
                && age == 1
                && let Some(borders) = self.borders(scene.0)
            {
                let (renderer, mut fb) = backend.bind()?;
                let mut frame = renderer.render(&mut fb, full.size, Transform::Flipped180)?;
                let mut rects = Vec::with_capacity(8);
                for (color, strips) in borders {
                    frame.clear(color, &strips)?;
                    rects.extend(strips);
                }
                let _sync = frame.finish()?;
                drop(fb);
                trace_frame!(
                    self,
                    "borders {}",
                    rects.iter().map(|r| r.size.w * r.size.h).sum::<i32>()
                );
                trace_frame!(self, "submit");
                timed!(self, submit, backend.submit(Some(&rects)))?;
                return Ok(());
            }
            self.frames.repaint(full, changed, age)
        };
        let (renderer, mut fb) = backend.bind()?;
        trace_frame!(
            self,
            "area {} {} {}",
            changed.area(),
            repaint.area(),
            full.size.w * full.size.h
        );
        let _sync = self.paint(
            renderer,
            &mut fb,
            scene,
            full,
            &repaint,
            Transform::Flipped180,
        )?;
        drop(fb);
        trace_frame!(self, "submit");
        timed!(self, submit, backend.submit(Some(changed.rects())))?;
        Ok(())
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use wadi::layout::{Rect, WindowId};

    /// A window of 40 by 40 pixels on a screen of 500.
    pub fn window(id: u64, x: i32, floating: bool) -> Placement {
        let rect = |x, y, side| Rect {
            x,
            y,
            width: side,
            height: side,
        };
        let area = rect(0, 0, 500);
        let slot = Slot::new(WindowId(id), area, rect(x, 100, 40), 0, floating).unwrap();
        let projection = Projection {
            area,
            pixels: Bounds::from_size((500, 500).into()),
            scale: crate::outputs::Scale::ONE,
        };
        let geometry = Region::from_size((40, 40).into());
        super::placement(OutputId(1), projection, slot, geometry, 0).unwrap()
    }

    fn placement(slot: Slot, geometry: Region) -> Option<Placement> {
        super::placement(
            OutputId(1),
            Projection {
                area: Rect {
                    x: 0,
                    y: 0,
                    width: 100,
                    height: 80,
                },
                pixels: Bounds::from_size((100, 80).into()),
                scale: crate::outputs::Scale::ONE,
            },
            slot,
            geometry,
            0,
        )
    }

    #[test]
    fn a_shadow_outlasts_its_window_and_ignores_the_order_of_tiles() {
        let area = Rect {
            x: 0,
            y: 0,
            width: 1000,
            height: 800,
        };
        let projection = Projection {
            area,
            pixels: Bounds::from_size((1000, 800).into()),
            scale: crate::outputs::Scale::ONE,
        };
        let geometry = Region::from_size((200, 100).into());
        let place = |id, x, y| {
            let rect = Rect {
                x,
                y,
                width: 204,
                height: 104,
            };
            Slot::new(WindowId(id), area, rect, 2, false).unwrap()
        };
        let at = |id, x| place(id, x, 300);
        let shadow = |slot| Shadow::new(OutputId(1), projection, slot, geometry, 12, (24, 500));
        let window = |slot| super::placement(OutputId(1), projection, slot, geometry, 12);
        // It reaches 24 pixels to every side of a frame that is 6 lower.
        let all = Bounds::new((276, 282).into(), (252, 152).into());
        assert_eq!(shadow(at(1, 300)).unwrap().pixels, all);
        // The window left the screen, but not all of its shadow.
        assert!(window(at(1, -210)).is_none());
        assert_eq!(shadow(at(1, -210)).unwrap().pixels.size.w, 18);
        assert_eq!(shadow(at(1, -400)), None);
        assert_eq!(shadow(place(1, 0, i32::MAX - 104)), None);
        // A new focus raises a tile, which leaves the picture as it is.
        let [a, b] = [300, 510].map(|x| shadow(at(x as u64, x)).unwrap());
        let mut raised = [b, a];
        Shadow::sort(&mut raised);
        assert_eq!(raised, [a, b]);
        // Floating windows keep their order, above the tiles.
        let [c, d] = [a, b].map(|s| Shadow {
            floating: true,
            ..s
        });
        let mut mixed = [d, b, c, a];
        Shadow::sort(&mut mixed);
        assert_eq!(mixed, [a, b, d, c]);
    }

    #[test]
    fn damage_on_another_head_never_reaches_this_one() {
        let rect = |x, y, w, h| Bounds::new((x, y).into(), (w, h).into());
        let (left, right) = (rect(0, 0, 800, 600), rect(800, 0, 600, 800));
        let mut damage = Regions::default();
        damage.add(rect(435, 179, 324, 242));
        assert!(damage.within(rect(435, 179, 324, 242), right).is_empty());
        assert!(damage.within(right, right).is_empty());
        // Damage across the boundary keeps only the near part, made local.
        damage.add(rect(700, 500, 200, 200));
        assert_eq!(damage.within(right, right), [rect(0, 500, 100, 200)]);
        assert_eq!(
            damage.within(rect(700, 500, 200, 200), left),
            [rect(700, 500, 100, 100)]
        );
    }

    #[test]
    fn clips_large_buffers_and_centers_small_window_geometry() {
        let area = Rect {
            x: 0,
            y: 0,
            width: 100,
            height: 80,
        };
        let slot = Slot::new(
            WindowId(1),
            area,
            Rect {
                x: -10,
                y: 5,
                width: 64,
                height: 54,
            },
            2,
            false,
        )
        .unwrap();
        let big = placement(slot, Rectangle::new((3, 4).into(), (200, 150).into())).unwrap();
        assert_eq!(big.origin, (-11, 3));
        assert_eq!(big.pixels, Bounds::new((0, 5).into(), (54, 54).into()));
        assert_eq!(
            big.content,
            Some(Bounds::new((0, 7).into(), (52, 50).into()))
        );
        let small = placement(slot, Rectangle::from_size((20, 10).into())).unwrap();
        assert_eq!(small.origin, (12, 27));
        assert_eq!(
            small.content,
            Some(Bounds::new((12, 27).into(), (20, 10).into()))
        );
    }

    #[test]
    fn move_restack_recolor_and_retirement_repaint_exposed_content() {
        let area = Rect {
            x: 0,
            y: 0,
            width: 100,
            height: 80,
        };
        let place = |id, x| {
            let slot = Slot::new(
                WindowId(id),
                area,
                Rect {
                    x,
                    y: 5,
                    width: 20,
                    height: 20,
                },
                2,
                false,
            )
            .unwrap();
            placement(slot, Rectangle::from_size((16, 16).into())).unwrap()
        };
        let a = place(1, 5);
        let b = place(2, 15);
        let moved = place(1, 60);
        assert_eq!(damage(&[a, b], &[a, b]), None);
        assert_eq!(
            damage(&[a, b], &[moved, b]),
            Some(a.pixels.merge(moved.pixels))
        );
        assert_eq!(damage(&[a, b], &[b, a]), Some(a.pixels.merge(b.pixels)));
        assert_eq!(damage(&[a, b], &[a]), Some(b.pixels));
        assert_eq!(
            damage(&[a], &[Placement { color: [1; 3], ..a }]),
            Some(a.pixels)
        );
    }

    #[test]
    fn round_corners_stay_with_a_window_that_leaves_the_screen() {
        let area = Rect {
            x: 0,
            y: 0,
            width: 100,
            height: 100,
        };
        let outer = Rect {
            x: -30,
            y: 10,
            width: 60,
            height: 50,
        };
        let slot = Slot::new(wadi::layout::WindowId(1), area, outer, 2, true).unwrap();
        let place = super::placement(
            OutputId(1),
            Projection {
                area,
                pixels: Bounds::from_size((100, 100).into()),
                scale: crate::outputs::Scale::ONE,
            },
            slot,
            Rectangle::from_size((56, 46).into()),
            12,
        )
        .unwrap();
        let (frame, image) = place.round.unwrap();
        let whole = Bounds::new((-30, 10).into(), (60, 50).into());
        assert_eq!(place.pixels, Bounds::new((0, 10).into(), (30, 50).into()));
        assert_eq!((frame, image), (Shape::new(whole, 12), frame.inset(2)));
    }

    #[test]
    fn regions_stay_disjoint_bounded_and_complete() {
        let mut seed = 0x2545_f491_4f6c_dd1d_u64;
        let mut next = |n: u64| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % n) as i32
        };
        for _ in 0..500 {
            let mut regions = Regions::default();
            let mut added = Vec::new();
            for _ in 0..12 {
                let rect = Bounds::new((next(500), next(500)).into(), (next(60), next(60)).into());
                regions.add(rect);
                if !rect.is_empty() {
                    added.push(rect);
                }
                let rects = regions.rects();
                assert!(rects.len() <= Regions::LIMIT);
                for (i, a) in rects.iter().enumerate() {
                    assert!(rects[..i].iter().all(|b| !a.overlaps(*b)));
                }
                assert!(
                    added
                        .iter()
                        .all(|r| rects.iter().any(|a| a.contains_rect(*r)))
                );
            }
        }
    }
}
