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
    desktop::utils::send_frames_surface_tree,
    utils::{Rectangle, Transform},
};
use std::time::Instant;

impl Host {
    pub(super) fn render(
        &self,
        backend: &mut WinitGraphicsBackend<GlesRenderer>,
        start: Instant,
    ) -> Result<()> {
        let size = backend.window_size();
        let damage = [Rectangle::from_size(size)];
        {
            let (renderer, mut fb) = backend.bind()?;
            let elements: Vec<WaylandSurfaceRenderElement<GlesRenderer>> = self
                .mapped
                .iter()
                .rev()
                .flat_map(|top| {
                    render_elements_from_surface_tree(
                        renderer,
                        top.wl_surface(),
                        (0, 0),
                        1.0,
                        1.0,
                        Kind::Unspecified,
                    )
                })
                .collect();
            let mut frame = renderer.render(&mut fb, size, Transform::Flipped180)?;
            frame.clear(Color32F::new(0.05, 0.06, 0.08, 1.), &damage)?;
            draw_render_elements(&mut frame, 1., &elements, &damage)?;
            let _sync = frame.finish()?;
        }
        backend.submit(Some(&damage))?;
        let now = start.elapsed();
        for top in &self.mapped {
            send_frames_surface_tree(top.wl_surface(), &self.output, now, None, |_, _| {
                Some(self.output.clone())
            });
        }
        Ok(())
    }
}
