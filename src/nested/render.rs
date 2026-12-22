use super::{Host, Result};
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
    utils::{Physical, Rectangle, Transform},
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
    pub outer: Bounds,
    pub content: Option<Bounds>,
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

fn placement(slot: Slot, geometry: Rectangle<i32, smithay::utils::Logical>) -> Option<Placement> {
    let f = slot.frame(geometry.size.into())?;
    let outer = Bounds::new(
        (f.x + f.clip.x, f.y + f.clip.y).into(),
        (f.clip.width, f.clip.height).into(),
    );
    let content = outer.intersection(Bounds::new(
        (f.x, f.y).into(),
        (f.content_width, f.content_height).into(),
    ));
    Some(Placement {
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
        .map(|p| p.outer)
        .reduce(|a, b| a.merge(b))
}

impl super::popup::Popups {
    fn append_layers(
        &mut self,
        output: &smithay::output::Output,
        place: Placement,
        full: Bounds,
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
                popup.configure(parent.anchor, full.size.into(), None);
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
            let Some(clip) = Bounds::new(
                (x, y).into(),
                (
                    rect.size.w.min(actual.size.w),
                    rect.size.h.min(actual.size.h),
                )
                    .into(),
            )
            .intersection(full) else {
                continue;
            };
            output.enter(root);
            if std::mem::take(&mut popup.damaged) {
                *changed = Some(clip.merge(changed.unwrap_or(clip)));
            }
            layers.push(Placement {
                popup: Some(popup.id),
                anchor: (x, y),
                origin: (
                    x.saturating_sub(actual.loc.x),
                    y.saturating_sub(actual.loc.y),
                ),
                outer: clip,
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
            let elements: Vec<WaylandSurfaceRenderElement<GlesRenderer>> = screen
                .root()
                .map(|root| {
                    render_elements_from_surface_tree(
                        renderer,
                        root,
                        (0, 0),
                        1.,
                        1.,
                        Kind::Unspecified,
                    )
                })
                .unwrap_or_default();
            let mut frame = renderer.render(&mut fb, size, Transform::Flipped180)?;
            frame.clear(Color32F::new(0., 0., 0., 1.), &[full])?;
            draw_render_elements(&mut frame, 1., &elements, &[full])?;
            let _sync = frame.finish()?;
            drop(fb);
            backend.submit(Some(&[full]))?;
            self.frames.submitted(full);
            if let Some(root) = screen.root() {
                send_frames_surface_tree(root, &self.output, start.elapsed(), None, |_, _| {
                    Some(self.output.clone())
                });
            }
            self.dirty = screen.submitted();
            #[cfg(feature = "nested-fixture")]
            {
                self.counts.submissions += 1;
            }
            self.refresh_pointer();
            return Ok(());
        }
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
            let Some(mut place) = view.slot.and_then(|mut slot| {
                if let Some(motion) = view.motion {
                    let (sample, active) = motion.sample(slot, now);
                    slot = sample;
                    if !active {
                        view.motion = None;
                    }
                    self.dirty |= active;
                }
                placement(slot, geometry(root))
            }) else {
                self.output.leave(root);
                continue;
            };
            self.output.enter(root);
            let focused = focus.as_ref() == Some(root)
                || self
                    .popups
                    .grabbed()
                    .is_some_and(|p| p.owner == *id && p.mapped());
            place.color = self.engine.colors[usize::from(focused)];
            if std::mem::take(&mut view.damaged) {
                changed = Some(place.outer.merge(changed.unwrap_or(place.outer)));
            }
            layers.push(place);
            self.popups
                .append_layers(&self.output, place, full, &mut layers, &mut changed);
        }
        for p in self.popups.items.iter().filter(|p| p.mapped()) {
            if !layers.iter().any(|l| l.popup == Some(p.id)) {
                self.output.leave(p.surface.wl_surface());
            }
        }
        if let Some(region) = damage(&self.presented, &layers) {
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
        self.draw(backend, &layers, full, changed)?;
        self.frames.submitted(changed);
        self.scratch = std::mem::replace(&mut self.presented, layers);
        #[cfg(feature = "nested-fixture")]
        {
            self.counts.submissions += 1;
        }
        let now = start.elapsed();
        for (index, place) in self.presented.iter().enumerate() {
            if place.popup.is_none()
                && let Some(view) = self.mapped.get_mut(&place.slot.id)
            {
                view.presented_index = Some(index);
            }
            let Some(root) = self.layer_surface(place) else {
                continue;
            };
            send_frames_surface_tree(root, &self.output, now, None, |_, _| {
                Some(self.output.clone())
            });
        }
        for p in self.panels.items.iter().filter(|p| p.visible()) {
            send_frames_surface_tree(p.surface.wl_surface(), &self.output, now, None, |_, _| {
                Some(self.output.clone())
            });
        }
        self.refresh_pointer();
        Ok(())
    }

    fn draw(
        &self,
        backend: &mut WinitGraphicsBackend<GlesRenderer>,
        layers: &[Placement],
        full: Bounds,
        changed: Bounds,
    ) -> Result<()> {
        let size = full.size;
        // EGL age is defined only after binding the resized surface.
        let repaint = if changed == full {
            full
        } else {
            drop(backend.bind()?.1);
            self.frames
                .repaint(full, changed, backend.buffer_age().unwrap_or(0))
        };
        let (renderer, mut fb) = backend.bind()?;
        let mut draws = Vec::with_capacity(layers.len());
        for above in [false, true] {
            for p in self
                .panels
                .items
                .iter()
                .filter(|p| p.visible() && p.above() == above)
            {
                if let Some(clip) = p.bounds.intersection(repaint) {
                    let elements: Vec<WaylandSurfaceRenderElement<GlesRenderer>> =
                        render_elements_from_surface_tree(
                            renderer,
                            p.surface.wl_surface(),
                            p.bounds.loc,
                            1.,
                            1.,
                            Kind::Unspecified,
                        );
                    draws.push((clip, None, Some((clip, elements))));
                }
            }
            if above {
                break;
            }
            for place in layers {
                let Some(outer) = place.outer.intersection(repaint) else {
                    continue;
                };
                let Some(root) = self.layer_surface(place) else {
                    continue;
                };
                let content = place
                    .content
                    .and_then(|r| r.intersection(repaint))
                    .map(|clip| {
                        let elements: Vec<WaylandSurfaceRenderElement<GlesRenderer>> =
                            render_elements_from_surface_tree(
                                renderer,
                                root,
                                place.origin,
                                1.,
                                1.,
                                Kind::Unspecified,
                            );
                        (clip, elements)
                    });
                draws.push((outer, place.popup.is_none().then_some(place.color), content));
            }
        }
        let mut frame = renderer.render(&mut fb, size, Transform::Flipped180)?;
        frame.clear(Color32F::new(0.05, 0.06, 0.08, 1.), &[repaint])?;
        for (outer, color, content) in draws {
            if let Some(color) = color {
                let [r, g, b] = color.map(|v| f32::from(v) / 255.);
                frame.clear(Color32F::new(r, g, b, 1.), &[outer])?;
            }
            if let Some((clip, elements)) = content {
                draw_render_elements(&mut frame, 1., &elements, &[clip])?;
            }
        }
        let _sync = frame.finish()?;
        drop(fb);
        backend.submit(Some(&[changed]))?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wadi::layout::{Rect, WindowId};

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
        assert_eq!(big.outer, Bounds::new((0, 5).into(), (54, 54).into()));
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
            Some(a.outer.merge(moved.outer))
        );
        assert_eq!(damage(&[a, b], &[b, a]), Some(a.outer.merge(b.outer)));
        assert_eq!(damage(&[a, b], &[a]), Some(b.outer));
        assert_eq!(
            damage(&[a], &[Placement { color: [1; 3], ..a }]),
            Some(a.outer)
        );
    }
}
