use super::{Host, Result, outputs::Projection};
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

use wadi::layout::Slot;
pub(super) type Bounds = Rectangle<i32, Physical>;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Placement {
    color: [u8; 3],
    pub popup: Option<u64>,
    pub anchor: (i32, i32),
    pub slot: Slot,
    pub origin: (i32, i32),
    pub head: OutputId,
    pub outer: Region,
    pixels: Bounds,
    pub content: Option<Region>,
}

fn geometry(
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

fn placement(
    head: OutputId,
    projection: Projection,
    slot: Slot,
    geometry: Rectangle<i32, smithay::utils::Logical>,
) -> Option<Placement> {
    let f = slot.frame(geometry.size.into())?;
    let outer = Region::new(
        (f.x + f.clip.x, f.y + f.clip.y).into(),
        (f.clip.width, f.clip.height).into(),
    );
    let outer = outer.intersection(projection.bounds())?;
    let content = outer.intersection(Region::new(
        (f.x, f.y).into(),
        (f.content_width, f.content_height).into(),
    ));
    Some(Placement {
        head,
        pixels: projection.project(outer),
        color: [0; 3],
        popup: None,
        anchor: (f.x, f.y),
        slot,
        origin: (
            f.x.saturating_sub(geometry.loc.x),
            f.y.saturating_sub(geometry.loc.y),
        ),
        outer,
        content,
    })
}

// Compare stack positions as well as rectangles so restacking also repaints
// overlapping content. Use one conservative bounding box per submission.
fn damage(old: &[Placement], new: &[Placement]) -> Option<Bounds> {
    (0..old.len().max(new.len()))
        .filter(|&i| old.get(i) != new.get(i))
        .flat_map(|i| [old.get(i), new.get(i)])
        .flatten()
        .map(|p| p.pixels)
        .reduce(|a, b| a.merge(b))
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
            .filter(|p| p.owner == place.slot.id && p.surface.alive())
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
            let Some(clip) = Region::new(
                (x, y).into(),
                (
                    rect.size.w.min(actual.size.w),
                    rect.size.h.min(actual.size.h),
                )
                    .into(),
            )
            .intersection(projection.bounds()) else {
                continue;
            };
            outputs.membership(root, Some(place.head));
            let pixels = projection.project(clip);
            if std::mem::take(&mut popup.damaged) {
                *changed = Some(pixels.merge(changed.unwrap_or(pixels)));
            }
            layers.push(Placement {
                popup: Some(popup.id),
                anchor: (x, y),
                origin: (
                    x.saturating_sub(actual.loc.x),
                    y.saturating_sub(actual.loc.y),
                ),
                outer: clip,
                pixels,
                content: Some(clip),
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
        if let Some(screen) = &mut self.screen {
            let (renderer, mut fb) = backend.bind()?;
            let mut covers = Vec::new();
            for head in &self.outputs.heads {
                if let Some(root) = screen.root(head.id) {
                    let p = head.projection;
                    let scale = f64::from(p.scale);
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
            let mut frame = renderer.render(&mut fb, size, Transform::Flipped180)?;
            frame.clear(Color32F::new(0., 0., 0., 1.), &[full])?;
            for (clip, scale, elements) in covers {
                draw_render_elements(&mut frame, scale, &elements, &[clip])?;
            }
            let _sync = frame.finish()?;
            drop(fb);
            backend.submit(Some(&[full]))?;
            self.frames.submitted(full);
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
            self.refresh_pointer();
            return Ok(());
        }
        let (layers, mut changed) = self.scene(full);
        let clean = changed.is_none();
        #[cfg(feature = "nested-fixture")]
        let clean = clean && !self.counts.boxes;
        if let Some(region) = timed!(self, damage, damage(&self.presented, &layers)) {
            changed = Some(region.merge(changed.unwrap_or(region)));
        }
        // Even a rounded or still offscreen sample must arm the parent's
        // next frame callback. A bare request_redraw would spin here.
        let changed = changed
            .and_then(|r| r.intersection(full))
            .or_else(|| self.dirty.then(|| Bounds::from_size((1, 1).into())));
        let Some(changed) = changed else {
            self.scratch = layers;
            return Ok(());
        };
        timed!(
            self,
            draw,
            self.draw(backend, &layers, full, changed, clean)
        )?;
        self.frames.submitted(changed);
        self.scratch = std::mem::replace(&mut self.presented, layers);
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
        for p in self.panels.items.iter().filter(|p| p.visible()) {
            let Some(head) = self.outputs.get(p.head) else {
                continue;
            };
            visit(p.surface.wl_surface(), &head.output);
        }
    }

    pub(super) fn scene(&mut self, full: Bounds) -> (Vec<Placement>, Option<Bounds>) {
        let now = Instant::now();
        let focus = self.keyboard.current_focus();
        let mut changed = self.frames.full.then_some(full);
        let mut layers = std::mem::take(&mut self.scratch);
        layers.clear();
        for id in &self.stack {
            let Some(view) = self.mapped.get_mut(id) else {
                continue;
            };
            let root = view.top.wl_surface();
            let Some(head) = view.head.and_then(|id| self.outputs.get(id)) else {
                self.outputs.membership(root, None);
                continue;
            };
            #[cfg(feature = "direct-input")]
            let mut target = view.slot;
            #[cfg(not(feature = "direct-input"))]
            let target = view.slot;
            #[cfg(feature = "direct-input")]
            if let Some((_, slot)) = self.fullscreen.filter(|(output, _)| *output == head.id) {
                if slot.id != *id {
                    self.outputs.membership(root, None);
                    continue;
                }
                target = Some(slot);
                view.motion = None;
            }
            let Some(mut place) = target.and_then(|mut slot| {
                if let Some(motion) = view.motion {
                    let (sample, active) = motion.sample(slot, now);
                    slot = sample;
                    if !active {
                        view.motion = None;
                    }
                    self.dirty |= active;
                    trace_frame!(self, "motion {active}");
                }
                placement(head.id, head.projection, slot, geometry(root))
            }) else {
                self.outputs.membership(root, None);
                continue;
            };
            self.outputs.membership(root, Some(head.id));
            let focused = focus.as_ref() == Some(root)
                || self
                    .popups
                    .grabbed()
                    .is_some_and(|p| p.owner == *id && p.mapped());
            place.color = self.engine.colors[usize::from(focused)];
            if std::mem::take(&mut view.damaged) {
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
            if !layers.iter().any(|l| l.popup == Some(p.id)) {
                self.outputs.membership(p.surface.wl_surface(), None);
            }
        }
        (layers, changed)
    }

    pub(super) fn paint<R>(
        &self,
        renderer: &mut R,
        fb: &mut R::Framebuffer<'_>,
        layers: &[Placement],
        full: Bounds,
        repaint: Bounds,
        transform: Transform,
    ) -> Result<smithay::backend::renderer::sync::SyncPoint>
    where
        R: Renderer + smithay::backend::renderer::ImportAll,
        R::TextureId: Clone + 'static,
        R::Error: 'static,
    {
        // Window damage is already local. KMS passes the head rectangle in
        // the shared pixel space, so clips and element origins move together.
        let local = |mut rect: Bounds| {
            rect.loc -= full.loc;
            rect
        };
        let size = transform.transform_size(full.size);
        let mut draws = Vec::with_capacity(layers.len());
        for above in [false, true] {
            for p in self
                .panels
                .items
                .iter()
                .filter(|p| p.visible() && p.above() == above)
            {
                let Some(head) = self.outputs.get(p.head) else {
                    continue;
                };
                let proj = head.projection;
                let scale = f64::from(proj.scale);
                if let Some(clip) = proj
                    .project(p.bounds)
                    .intersection(proj.pixels)
                    .and_then(|r| r.intersection(repaint))
                {
                    let elements: Vec<WaylandSurfaceRenderElement<R>> =
                        render_elements_from_surface_tree(
                            renderer,
                            p.surface.wl_surface(),
                            Point::<i32, Physical>::from(proj.origin(p.bounds.loc.into()))
                                - full.loc,
                            scale,
                            1.,
                            Kind::Unspecified,
                        );
                    draws.push((clip, None, Some((clip, scale, elements))));
                }
            }
            if above {
                break;
            }
            for place in layers {
                let Some(head) = self.outputs.get(place.head) else {
                    continue;
                };
                let proj = head.projection;
                let scale = f64::from(proj.scale);
                let Some(outer) = place.pixels.intersection(repaint) else {
                    continue;
                };
                let Some(root) = self.layer_surface(place) else {
                    continue;
                };
                let content = place
                    .content
                    .and_then(|r| proj.project(r).intersection(repaint))
                    .map(|clip| {
                        let elements: Vec<WaylandSurfaceRenderElement<R>> =
                            render_elements_from_surface_tree(
                                renderer,
                                root,
                                Point::<i32, Physical>::from(proj.origin(place.origin)) - full.loc,
                                scale,
                                1.,
                                Kind::Unspecified,
                            );
                        (clip, scale, elements)
                    });
                draws.push((outer, place.popup.is_none().then_some(place.color), content));
            }
        }
        let mut frame = renderer.render(fb, size, transform)?;
        frame.clear(Color32F::new(0.05, 0.06, 0.08, 1.), &[local(repaint)])?;
        for (outer, color, content) in draws {
            if let Some(color) = color {
                let [r, g, b] = color.map(|v| f32::from(v) / 255.);
                frame.clear(Color32F::new(r, g, b, 1.), &[local(outer)])?;
            }
            if let Some((clip, scale, elements)) = content {
                draw_render_elements(&mut frame, scale, &elements, &[local(clip)])?;
            }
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
            if place.popup.is_some() || layers[..i].iter().any(|p| p.pixels.overlaps(place.pixels))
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
            let mut local = content;
            local.loc.x = local.loc.x.checked_sub(place.origin.0)?;
            local.loc.y = local.loc.y.checked_sub(place.origin.1)?;
            let opaque = with_renderer_surface_state(self.layer_surface(place)?, |s| {
                s.opaque_regions()
                    .is_some_and(|rs| rs.iter().any(|r| r.contains_rect(local)))
            })?;
            if !opaque {
                return None;
            }
            let inner = self.outputs.get(place.head)?.projection.project(content);
            let strips = place.pixels.subtract_rect(inner);
            if strips.is_empty() {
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
        layers: &[Placement],
        full: Bounds,
        changed: Bounds,
        clean: bool,
    ) -> Result<()> {
        // EGL age is defined only after binding the resized surface.
        let repaint = if changed == full {
            full
        } else {
            drop(backend.bind()?.1);
            let age = backend.buffer_age().unwrap_or(0);
            trace_frame!(self, "age {age}");
            if clean
                && age == 1
                && let Some(borders) = self.borders(layers)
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
            changed.size.w * changed.size.h,
            repaint.size.w * repaint.size.h,
            full.size.w * full.size.h
        );
        let _sync = self.paint(
            renderer,
            &mut fb,
            layers,
            full,
            repaint,
            Transform::Flipped180,
        )?;
        drop(fb);
        trace_frame!(self, "submit");
        timed!(self, submit, backend.submit(Some(&[changed])))?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wadi::layout::{Rect, WindowId};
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
                scale: 1,
            },
            slot,
            geometry,
        )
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
        assert_eq!(big.outer, Region::new((0, 5).into(), (54, 54).into()));
        assert_eq!(
            big.content,
            Some(Region::new((0, 7).into(), (52, 50).into()))
        );
        let small = placement(slot, Rectangle::from_size((20, 10).into())).unwrap();
        assert_eq!(small.origin, (12, 27));
        assert_eq!(
            small.content,
            Some(Region::new((12, 27).into(), (20, 10).into()))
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
}
