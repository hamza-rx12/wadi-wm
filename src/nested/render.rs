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
type Bounds = Rectangle<i32, Physical>;

#[derive(Clone, Copy)]
pub(super) struct Placement {
    pub slot: Slot,
    pub origin: (i32, i32),
    pub outer: Bounds,
    pub content: Option<Bounds>,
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
        slot,
        origin: (
            f.x.saturating_sub(geometry.loc.x),
            f.y.saturating_sub(geometry.loc.y),
        ),
        outer,
        content,
    })
}

impl Host {
    pub(super) fn render(
        &mut self,
        backend: &mut WinitGraphicsBackend<GlesRenderer>,
        start: Instant,
    ) -> Result<()> {
        let size = backend.window_size();
        let damage = [Rectangle::from_size(size)];
        let (renderer, mut fb) = backend.bind()?;
        let mut layers = Vec::with_capacity(self.mapped.len());
        for id in self.engine.decisions().stack() {
            let Some(view) = self.mapped.get(id) else {
                continue;
            };
            let root = view.top.wl_surface();
            let Some(place) = view.slot.and_then(|slot| {
                let bbox = bbox_from_surface_tree(root, (0, 0));
                let geometry = with_states(root, |s| {
                    s.cached_state
                        .get::<SurfaceCachedState>()
                        .current()
                        .geometry
                });
                placement(
                    slot,
                    geometry.and_then(|g| g.intersection(bbox)).unwrap_or(bbox),
                )
            }) else {
                self.output.leave(root);
                continue;
            };
            self.output.enter(root);
            let elements: Vec<WaylandSurfaceRenderElement<GlesRenderer>> =
                render_elements_from_surface_tree(
                    renderer,
                    root,
                    place.origin,
                    1.,
                    1.,
                    Kind::Unspecified,
                );
            layers.push((root, place, elements));
        }
        let mut frame = renderer.render(&mut fb, size, Transform::Flipped180)?;
        frame.clear(Color32F::new(0.05, 0.06, 0.08, 1.), &damage)?;
        let focus = self.keyboard.current_focus();
        for (root, place, elements) in &layers {
            let color = if focus.as_ref() == Some(root) {
                Color32F::new(0.3, 0.7, 1., 1.)
            } else {
                Color32F::new(0.2, 0.2, 0.2, 1.)
            };
            frame.clear(color, &[place.outer])?;
            if let Some(clip) = place.content {
                draw_render_elements(&mut frame, 1., elements, &[clip])?;
            }
        }
        let _sync = frame.finish()?;
        drop(fb);
        backend.submit(Some(&damage))?;
        // Only publish the stack and anchors once the swap has succeeded.
        self.presented.clear();
        #[cfg(feature = "nested-fixture")]
        {
            self.counts.submissions += 1;
        }
        let now = start.elapsed();
        for (root, place, _) in layers {
            self.presented.push(place);
            send_frames_surface_tree(root, &self.output, now, None, |_, _| {
                Some(self.output.clone())
            });
        }
        self.refresh_pointer();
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
}
