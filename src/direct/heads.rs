//! Virtual-1 and Virtual-2 have fixed, distinct CRTCs. Never reuse a
//! controller while a completion belonging to its previous owner is due.
use super::Probe;
use crate::{
    Host, Result,
    kms::{Card, Route, Scanout},
    outputs::Projection,
    render::Bounds,
};
use smithay::{
    reexports::{
        calloop::{Interest, LoopHandle, Mode, PostAction, RegistrationToken, generic::Generic},
        wayland_server::{
            Resource,
            protocol::{wl_callback::WlCallback, wl_surface::WlSurface},
        },
    },
    utils::{Physical, Size, Transform},
    wayland::compositor::{
        SurfaceAttributes, TraversalAction, with_states, with_surface_tree_downward,
    },
};
use std::{
    os::fd::AsFd,
    time::{Duration, Instant},
};
use wadi::layout::Rect;

type Callbacks = Vec<(WlSurface, Vec<WlCallback>)>;

struct Head {
    route: Route,
    scanout: Scanout,
    pending: Option<(Instant, Callbacks)>,
    dirty: bool,
    retired: bool,
}
pub(super) struct Heads {
    ports: [Option<Head>; 2],
    card: Card,
    flips: RegistrationToken,
}

fn projection(port: usize, left: bool) -> (Projection, Transform) {
    let (x, width, height, scale, transform) = if port == 0 {
        (-800, 800, 600, 1, Transform::Normal)
    } else {
        (0, 300, 400, 2, Transform::_90)
    };
    let offset = if port == 1 && left { 800 } else { 0 };
    (
        Projection {
            area: Rect {
                x,
                y: 0,
                width,
                height,
            },
            pixels: Bounds::new((offset, 0).into(), (width * scale, height * scale).into()),
            scale,
        },
        transform,
    )
}

impl Heads {
    pub fn new(sources: &LoopHandle<'_, Host>) -> Result<Self> {
        let card = Card::acquire()?;
        let monitor = udev::MonitorBuilder::new_kernel()?
            .match_subsystem("drm")?
            .listen()?;
        sources.insert_source(
            Generic::new(monitor, Interest::READ, Mode::Level),
            |_, monitor, host| {
                for event in monitor.iter() {
                    if event.sysname() == "card0" {
                        host.rescan = true;
                    }
                }
                Ok(PostAction::Continue)
            },
        )?;
        let flips = sources.insert_source(
            Generic::new(
                card.as_fd().try_clone_to_owned()?,
                Interest::READ,
                Mode::Level,
            ),
            |_, _, host| {
                host.flip_ready = true;
                Ok(PostAction::Continue)
            },
        )?;
        Ok(Self {
            ports: [None, None],
            card,
            flips,
        })
    }

    fn scan(&mut self, host: &mut Host) -> Result<()> {
        let routes = self.card.routes(2)?;
        let mut changed = false;
        for (slot, route) in self.ports.iter_mut().zip(routes) {
            if let Some(head) = slot {
                if !head.retired && Some(head.route) == route {
                    continue;
                }
                if !head.retired {
                    changed = true;
                    head.retired = true;
                    println!(
                        "retire {} pending={}",
                        head.route.port,
                        head.pending.is_some()
                    );
                    if let Some((_, callbacks)) = &mut head.pending {
                        // Preserve frame requests for migration without signaling
                        // presentation of a now disconnected output.
                        for (surface, mut saved) in callbacks.drain(..) {
                            if surface.is_alive() {
                                with_states(&surface, |s| {
                                    let mut attrs = s.cached_state.get::<SurfaceAttributes>();
                                    let current = &mut attrs.current().frame_callbacks;
                                    saved.append(current);
                                    *current = saved;
                                });
                            }
                        }
                    }
                }
                if head.pending.is_some() {
                    continue;
                }
                *slot = None;
            }
            if let Some(route) = route {
                *slot = Some(Head {
                    route,
                    scanout: self.card.start(route)?,
                    pending: None,
                    dirty: true,
                    retired: false,
                });
                changed = true;
            }
        }
        if !changed {
            return Ok(());
        }
        let mut size = Size::<i32, Physical>::default();
        let mut layout = Vec::new();
        host.outputs.kms_refresh = [None; 2];
        for head in self.ports.iter().flatten().filter(|h| !h.retired) {
            let port = head.route.port;
            let (proj, transform) = projection(port, size.w != 0);
            host.outputs.kms_refresh[port] = Some(head.scanout.mode.refresh);
            size.w += proj.pixels.size.w;
            size.h = size.h.max(proj.pixels.size.h);
            layout.push((port as u8, proj, transform));
        }
        host.apply_layout(size, layout);
        println!("outputs {}x{}", size.w, size.h);
        Ok(())
    }

    pub fn update(
        &mut self,
        host: &mut Host,
        sources: &LoopHandle<'_, Host>,
        start: Instant,
    ) -> Result<()> {
        if std::mem::take(&mut host.rescan) {
            self.scan(host)?;
        }
        let mut retired = false;
        if std::mem::take(&mut host.flip_ready) {
            for crtc in self.card.flips()? {
                let head = self
                    .ports
                    .iter_mut()
                    .flatten()
                    .find(|h| h.route.crtc == crtc)
                    .ok_or("unexpected controller")?;
                let (_, callbacks) = head.pending.take().ok_or("unsolicited page flip")?;
                if head.retired {
                    println!("drained {}", head.route.port);
                    retired = true;
                    continue;
                }
                for (_, list) in callbacks {
                    for callback in list {
                        if callback.is_alive() {
                            callback.done(start.elapsed().as_millis() as u32);
                        }
                    }
                }
            }
        }
        if retired {
            self.scan(host)?;
        }
        match host.display_probe.take() {
            Some(Probe::Hold) => {
                sources.disable(&self.flips)?;
                host.dirty = true;
                println!("flip dispatch held");
            }
            Some(Probe::Release) => {
                sources.enable(&self.flips)?;
                println!("flip dispatch resumed");
            }
            Some(Probe::Inspect) => self.inspect(host)?,
            None => {}
        }
        Ok(())
    }

    // Invoked only by the private serial harness. Compare identities across
    // inventory, policy and presentation, including parked clients.
    fn inspect(&self, host: &Host) -> Result<()> {
        let busy = host.engine.busy();
        let focus = host.keyboard.current_focus().and_then(|s| host.id(&s));
        let live = host.engine.live();
        let ids: Vec<_> = host.mapped.keys().copied().collect();
        let targets = host.engine.decisions().targets();
        if !busy
            && (live.windows().iter().map(|w| w.id).ne(ids.iter().copied())
                || targets.iter().map(|t| t.id()).ne(ids.iter().copied()))
        {
            return Err("missing or duplicate client".into());
        }
        // Even before a replacement decision arrives, input must never refer
        // to a removed head. A busy worker can still own obsolete targets.
        if host
            .mapped
            .values()
            .any(|v| v.head.is_some_and(|id| host.outputs.get(id).is_none()))
            || host
                .presented
                .iter()
                .any(|p| host.outputs.get(p.head).is_none())
            || focus.is_some_and(|id| host.mapped.get(&id).is_none_or(|v| v.head.is_none()))
            || (host.outputs.heads.is_empty() && host.mapped.values().any(|v| v.slot.is_some()))
        {
            return Err("stale output assignment".into());
        }
        let mask = host
            .outputs
            .heads
            .iter()
            .fold(0u8, |mask, h| mask | 1 << h.port);
        let placed = host.mapped.values().filter(|v| v.slot.is_some()).count();
        let drag = ids.iter().any(|id| host.pointer.dragging(*id));
        println!(
            "state {mask} {} {placed} {} {busy} {drag} {}",
            ids.len(),
            focus.map_or(0, |id| id.0),
            self.draining()
        );
        Ok(())
    }

    pub fn draining(&self) -> bool {
        self.ports.iter().flatten().any(|h| h.pending.is_some())
    }

    pub fn timeout(&self, dirty: bool) -> Result<Option<Duration>> {
        let mut wait = None;
        for head in self.ports.iter().flatten() {
            if let Some((sent, _)) = &head.pending {
                let left = Duration::from_secs(3)
                    .checked_sub(sent.elapsed())
                    .ok_or("page flip timeout")?;
                wait = Some(wait.map_or(left, |prior: Duration| prior.min(left)));
            } else if dirty || head.dirty {
                wait = Some(Duration::ZERO);
            }
        }
        Ok(wait)
    }

    pub fn draw(&mut self, host: &mut Host) -> Result<()> {
        let dirty = std::mem::take(&mut host.dirty);
        let mut ready = [false; 2];
        for head in self.ports.iter_mut().flatten().filter(|h| !h.retired) {
            head.dirty |= dirty;
            ready[head.route.port] = head.dirty && head.pending.is_none();
        }
        if !ready.contains(&true) {
            return Ok(());
        }
        let (mut layers, _) = host.scene(Bounds::from_size(host.outputs.size));
        let mut submitted = [None, None];
        for output in &host.outputs.heads {
            let port = usize::from(output.port);
            if !ready[port] {
                continue;
            }
            let head = self.ports[port].as_mut().ok_or("missing scanout")?;
            let full = output.projection.pixels;
            head.scanout.submit_with(|renderer, fb| {
                host.paint(
                    renderer,
                    fb,
                    &layers,
                    full,
                    full,
                    output.output.current_transform(),
                )?
                .wait()?;
                Ok(())
            })?;
            head.pending = Some((Instant::now(), Vec::new()));
            head.dirty = false;
            submitted[port] = Some((output.id, output.output.clone()));
        }
        // Hit tests on busy heads must keep using the last submitted scene.
        let updated = |id| submitted.iter().flatten().any(|(head, _)| *head == id);
        layers.retain(|p| updated(p.head));
        layers.extend(host.presented.iter().filter(|p| !updated(p.head)).copied());
        host.scratch = std::mem::replace(&mut host.presented, layers);
        host.presented_roots(|root, output| {
            let Some(port) = submitted
                .iter()
                .position(|s| s.as_ref().is_some_and(|(_, o)| o == output))
            else {
                return;
            };
            let Some((_, callbacks)) = self.ports[port].as_mut().and_then(|h| h.pending.as_mut())
            else {
                return;
            };
            with_surface_tree_downward(
                root,
                (),
                |_, _, _| TraversalAction::DoChildren(()),
                |surface, states, _| {
                    let mut attrs = states.cached_state.get::<SurfaceAttributes>();
                    let list = &mut attrs.current().frame_callbacks;
                    if !list.is_empty() {
                        callbacks.push((surface.clone(), std::mem::take(list)));
                    }
                },
                |_, _, _| true,
            );
        });
        host.refresh_pointer();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn oriented_projections_keep_physical_modes_and_round_trip_clicks() {
        for (port, left) in [(0, false), (1, true), (1, false)] {
            let (p, transform) = projection(port, left);
            assert_eq!(transform.transform_size(p.pixels.size), (800, 600).into());
            assert_eq!(p.project(p.bounds()), p.pixels);
            for x in [p.area.x, p.area.x + p.area.width - 1] {
                for y in [0, p.area.height - 1] {
                    let (px, py) = p.origin((x, y));
                    assert_eq!(
                        p.logical((px as f64, py as f64).into()),
                        Some((x as f64, y as f64).into())
                    );
                }
            }
        }
        let (primary, _) = projection(0, false);
        let (secondary, _) = projection(1, true);
        assert_eq!(primary.logical((800., 100.).into()), None);
        assert_eq!(
            secondary.logical((800., 100.).into()),
            Some((0., 50.).into())
        );
        assert_eq!(primary.logical((500., 700.).into()), None);
        assert_eq!(secondary.logical((500., 700.).into()), None);
    }
}
