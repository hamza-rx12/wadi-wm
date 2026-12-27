//! Virtual-1 and Virtual-2 have fixed, distinct CRTCs. Never reuse a
//! controller while a completion belonging to its previous owner is due.
use crate::{
    Host, Result,
    cursor::on_head,
    kms::{self, Card, Choice, Paint, Route, Scanout},
    outputs::{Projection, Scale},
    render::{Bounds, Regions, Scene, Shadow},
};
use smithay::{
    backend::renderer::{ImportAll, ImportMem, Renderer, gles::GlesRenderer, sync::SyncPoint},
    reexports::{
        calloop::{Interest, LoopHandle, Mode, PostAction, RegistrationToken, generic::Generic},
        wayland_protocols::ext::session_lock::v1::server::ext_session_lock_v1::ExtSessionLockV1 as Lock,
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
    os::fd::{AsFd, OwnedFd},
    path::Path,
    time::{Duration, Instant},
};

type Callbacks = Vec<(WlSurface, Vec<WlCallback>)>;

struct Flip<L = Lock> {
    sent: Instant,
    // None reserves the controller solely to drain an invalidated submission.
    callbacks: Option<Callbacks>,
    /// The waiting lock for which this frame is entirely black.
    dark: Option<L>,
}

impl<L> Flip<L> {
    fn new(sent: Instant, dark: Option<L>) -> Self {
        Self {
            sent,
            dark,
            callbacks: Some(Vec::new()),
        }
    }

    // Keep the controller reserved until the old event arrives. Return frame
    // requests to live surfaces in front of requests committed since submit.
    fn invalidate(&mut self) {
        if let Some(callbacks) = self.callbacks.take() {
            for (surface, mut saved) in callbacks {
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

    /// The lock this finished frame counts for. A frame drawn before the
    /// lock counts for none, and an invalidated one proves nothing.
    fn proof(&mut self) -> Option<L> {
        self.dark.take().filter(|_| self.callbacks.is_some())
    }

    fn resume(&mut self, now: Instant) {
        self.sent = now;
    }

    fn remaining(&self, now: Instant) -> Result<Duration> {
        Duration::from_secs(3)
            .checked_sub(now.duration_since(self.sent))
            .ok_or_else(|| "page flip timeout".into())
    }
}

/// Whether every head finished a black frame for this lock. Without any head
/// there is no evidence.
fn proven<'a, L: PartialEq + 'a>(lock: &L, heads: impl IntoIterator<Item = Option<&'a L>>) -> bool {
    let mut heads = heads.into_iter().peekable();
    heads.peek().is_some() && heads.all(|dark| dark == Some(lock))
}

struct Head {
    route: Route,
    scanout: Scanout,
    pending: Option<Flip>,
    dirty: bool,
    retired: bool,
    /// The controller is disabled, so this display shows nothing at all.
    off: bool,
    /// The lock whose black frame this controller finished showing. Every
    /// frame until the confirmation is black too, so this stays true.
    dark: Option<Lock>,
    // Damage each buffer has missed since it was painted. None is everything.
    stale: [Option<Regions>; 2],
    /// Pixels painted so far, to compare in tests.
    #[cfg(feature = "nested-fixture")]
    painted: u64,
    /// How often it had to remember damage while its flip was due.
    #[cfg(feature = "nested-fixture")]
    missed: u64,
}
impl Head {
    fn damage(&mut self, rect: Bounds) {
        for stale in self.stale.iter_mut().flatten() {
            stale.add(rect);
        }
    }

    fn invalidate(&mut self) {
        if let Some(flip) = &mut self.pending {
            flip.invalidate();
        }
        // The presented scene is forgotten too, so nothing can be compared.
        self.stale = [None, None];
        self.dark = None;
        self.dirty = true;
    }
}

pub(super) struct Heads {
    ports: [Option<Head>; 2],
    card: Card,
    pub(super) flips: RegistrationToken,
    // Since when the display refuses frames. The seat change that explains it
    // must follow shortly.
    /// Since when the kernel refuses, and what it said first.
    refused: Option<(Instant, String)>,
    /// The lid that the last scan went by.
    shut: bool,
}

fn projection(
    port: usize,
    left: bool,
    scale: impl Fn(u8, Scale) -> Scale,
) -> (Projection, Transform) {
    // The guest turns its second display, to test both ways.
    let (default, transform) = if port == 0 {
        (Scale::ONE, Transform::Normal)
    } else {
        (Scale::whole(2), Transform::_90)
    };
    let offset = if port == 1 && left { 800 } else { 0 };
    let pixels = Bounds::new(
        (offset, 0).into(),
        transform.transform_size((800, 600).into()),
    );
    let scale = scale(port as u8, default);
    (Projection::new(pixels, scale, port == 0), transform)
}

/// A display of a real computer, right of the ones before it.
fn upright(route: &Route, offset: i32, scale: Scale) -> (Projection, Transform) {
    let pixels = Bounds::new((offset, 0).into(), route.mode().size);
    (
        Projection::new(pixels, scale, route.port == 0),
        Transform::Normal,
    )
}

/// The shared scene as seen by one head.
struct View<'a> {
    host: &'a Host,
    scene: Scene<'a>,
    stale: &'a mut [Option<Regions>; 2],
    #[cfg(feature = "nested-fixture")]
    painted: &'a mut u64,
    full: Bounds,
    transform: Transform,
}
impl Paint for View<'_> {
    fn paint<R>(
        self,
        renderer: &mut R,
        fb: &mut R::Framebuffer<'_>,
        buffer: usize,
    ) -> Result<SyncPoint>
    where
        R: Renderer + crate::effects::Effects + ImportAll + ImportMem,
        R::TextureId: Send + Clone + 'static,
        R::Error: 'static,
    {
        let missed = self.stale[buffer].replace(Regions::default());
        let repaint = missed.unwrap_or_else(|| self.full.into());
        if repaint.clip(self.full).is_empty() {
            return Ok(SyncPoint::signaled());
        }
        #[cfg(feature = "nested-fixture")]
        {
            let parts = repaint.clip(self.full);
            *self.painted += parts
                .iter()
                .map(|r| (r.size.w * r.size.h) as u64)
                .sum::<u64>();
        }
        self.host.paint(
            renderer,
            fb,
            self.scene,
            self.full,
            &repaint,
            self.transform,
        )
    }
}

impl Heads {
    pub fn gles(&mut self) -> Option<&mut GlesRenderer> {
        self.card.painter.gles()
    }
    pub fn painter(&mut self) -> &mut crate::kms::Painter {
        &mut self.card.painter
    }

    pub fn new(
        sources: &LoopHandle<'_, Host>,
        choice: Choice,
        lent: Option<OwnedFd>,
        // The card of a real console, or None in the guest.
        path: Option<&Path>,
    ) -> Result<Self> {
        let card = Card::acquire(choice, lent, path.is_none())?;
        let name = (path.unwrap_or(Path::new(kms::DEVICE)).file_name())
            .ok_or("invalid graphics card")?
            .to_owned();
        let monitor = udev::MonitorBuilder::new_kernel()?
            .match_subsystem("drm")?
            .listen()?;
        sources.insert_source(
            Generic::new(monitor, Interest::READ, Mode::Level),
            move |_, monitor, host| {
                for event in monitor.iter() {
                    if event.sysname() == name {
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
            refused: None,
            shut: false,
        })
    }

    fn scan(&mut self, host: &mut Host) -> Result<()> {
        self.shut = host.lid_shut();
        let mut routes = if self.card.lab() {
            self.card.routes(2)?
        } else {
            let slot = |head: &Option<Head>| head.as_ref().filter(|h| !h.retired).map(|h| h.route);
            let used = [slot(&self.ports[0]), slot(&self.ports[1])];
            let gone = self.ports.iter().flatten();
            let gone = gone.filter(|h| h.retired && h.pending.is_some());
            let draining: Vec<_> = gone.map(|h| h.route.crtc).collect();
            self.card.displays(used, &draining, self.shut)?
        };
        if self.shut && routes.iter().flatten().any(|r| !r.panel) {
            for route in &mut routes {
                route.take_if(|r| r.panel);
            }
        }
        let mut changed = std::mem::take(&mut host.outputs.rescale);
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
                    head.invalidate();
                }
                if head.pending.is_some() {
                    continue;
                }
                // This display is still connected and may show windows.
                if self.shut && head.route.panel && !head.off {
                    head.scanout.clear()?;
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
                    off: false,
                    dark: None,
                    stale: [None, None],
                    #[cfg(feature = "nested-fixture")]
                    painted: 0,
                    #[cfg(feature = "nested-fixture")]
                    missed: 0,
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
        host.outputs.connectors = [None, None];
        for head in self.ports.iter().flatten().filter(|h| !h.retired) {
            let port = head.route.port;
            host.outputs.kms_refresh[port] = Some(head.scanout.mode.refresh);
            host.outputs.connectors[port] = Some(head.route.name());
            let scale = |port, default| host.outputs.scale(port, default);
            let (proj, transform) = if self.card.lab() {
                projection(port, size.w != 0, scale)
            } else {
                upright(&head.route, size.w, scale(port as u8, Scale::ONE))
            };
            size.w += proj.pixels.size.w;
            size.h = size.h.max(proj.pixels.size.h);
            layout.push((port as u8, proj, transform));
        }
        host.apply_layout(size, layout);
        host.power.relayout(&host.outputs.heads);
        println!("outputs {}x{}", size.w, size.h);
        Ok(())
    }

    /// Give the display to whoever has the seat now.
    pub fn yield_display(&mut self) {
        self.refused = None;
        self.card.pause();
    }

    /// Returns whether the display is really back. The seat can leave again
    /// before Wadi hears of it.
    pub fn retake_display(&mut self) -> Result<bool> {
        match self.card.resume() {
            Err(error) if kms::refused(error.as_ref()) => {
                self.card.pause();
                Ok(false)
            }
            result => result.map(|()| true),
        }
    }

    // Without a seat manager nobody else can take the display.
    fn unless_refused(&mut self, result: Result<()>) -> Result<()> {
        match result {
            Err(error) if kms::refused(error.as_ref()) => {
                if self.refused.is_none() {
                    println!("display refused, {error}");
                    self.refused = Some((Instant::now(), error.to_string()));
                }
                Ok(())
            }
            result => result,
        }
    }

    pub fn pause(&mut self, host: &mut Host) {
        host.presented.clear();
        host.shadows.clear();
        host.panels.presented.clear();
        host.cursor.presented.clear();
        for head in self.ports.iter_mut().flatten() {
            head.invalidate();
        }
    }

    pub fn resume(&mut self, host: &mut Host) -> Result<()> {
        // The guest retains its DRM file. Do not rely on an intervening
        // hotplug notification or charge inactive time to a pending flip.
        host.rescan = false;
        let result = self.scan(host);
        self.unless_refused(result)?;
        for head in self.ports.iter_mut().flatten() {
            if let Some(flip) = &mut head.pending {
                flip.resume(Instant::now());
            }
        }
        Ok(())
    }

    pub fn update(&mut self, host: &mut Host, start: Instant) -> Result<()> {
        let moved = self.shut != host.lid_shut();
        if host.active && (std::mem::take(&mut host.rescan) || host.outputs.rescale || moved) {
            // Another set of displays deserves another try.
            self.refused = None;
            let result = self.scan(host);
            self.unless_refused(result)?;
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
                let mut flip = head.pending.take().ok_or("unsolicited page flip")?;
                head.dark = flip.proof();
                if head.dark.is_some() {
                    println!("dark {}", head.route.port);
                }
                let Some(callbacks) = flip.callbacks else {
                    println!("drained {}", head.route.port);
                    retired |= head.retired;
                    continue;
                };
                for (_, list) in callbacks {
                    for callback in list {
                        if callback.is_alive() {
                            callback.done(start.elapsed().as_millis() as u32);
                        }
                    }
                }
            }
        }
        if retired && host.active {
            let result = self.scan(host);
            self.unless_refused(result)?;
        }
        if host.active && self.refused.is_none() {
            let mut live = self.ports.iter().flatten().filter(|h| !h.retired);
            host.settle_lid(live.any(|h| !h.route.panel));
        }
        self.confirm_lock(host);
        Ok(())
    }

    /// Grant a lock once every connected head has finished a black frame
    /// that was drawn for it. See decision 0005.
    fn confirm_lock(&self, host: &mut Host) {
        // A pending rescan can still add a head.
        if !host.active || host.rescan {
            return;
        }
        let Some(screen) = &mut host.screen else {
            return;
        };
        let Some(lock) = screen.waiting() else {
            return;
        };
        // A panel that leaves under a closed lid still shows its last frame.
        let live = (self.ports.iter().flatten()).filter(|h| !h.retired || h.route.panel);
        // A disabled display cannot show a window, and its next frame is drawn
        // under the lock.
        if !proven(
            lock,
            live.map(|h| {
                if h.off {
                    Some(lock)
                } else {
                    h.dark.as_ref().filter(|_| !h.retired)
                }
            }),
        ) {
            return;
        }
        screen.confirm();
        // The program may have drawn already and then has nothing left to do.
        host.lock_focus();
        host.dirty = true;
        println!("lock confirmed");
    }

    // Invoked only by the private serial harness. Compare identities across
    // inventory, policy and presentation, including parked clients.
    pub(super) fn inspect(&self, host: &Host) -> Result<()> {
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
        // Report what is on screen, so captured pixels can be compared.
        for shot in &host.cursor.presented {
            let r = shot.rect;
            println!(
                "cursor {} {} {} {} {}",
                shot.head.0, r.loc.x, r.loc.y, r.size.w, r.size.h
            );
        }
        if let Some(at) = host.pointer.at() {
            println!("pointer {} {}", at.x, at.y);
        }
        #[cfg(feature = "nested-fixture")]
        for head in self.ports.iter().flatten() {
            println!("painted {} {}", head.route.port, head.painted);
            println!("missed {} {}", head.route.port, head.missed);
        }
        #[cfg(feature = "nested-fixture")]
        println!("blurred {}", host.blur.made.get());
        println!("inspected");
        Ok(())
    }

    pub fn draining(&self) -> bool {
        self.ports.iter().flatten().any(|h| h.pending.is_some())
    }

    pub fn timeout(&self, dirty: bool, stopping: bool) -> Result<Option<Duration>> {
        if let Some((since, error)) = &self.refused {
            // Trying again would only spin until the seat change arrives.
            return Duration::from_secs(3)
                .checked_sub(since.elapsed())
                .map(Some)
                .ok_or_else(|| {
                    format!("the display was refused without a seat change: {error}").into()
                });
        }
        let mut wait = None;
        for head in self.ports.iter().flatten() {
            if let Some(flip) = &head.pending {
                let left = flip.remaining(Instant::now())?;
                wait = Some(wait.map_or(left, |prior: Duration| prior.min(left)));
            } else if !stopping && !head.off && (dirty || head.dirty) {
                wait = Some(Duration::ZERO);
            }
        }
        Ok(wait)
    }

    pub fn draw(&mut self, host: &mut Host) -> Result<()> {
        if self.refused.is_some() {
            return Ok(());
        }
        let result = self.switch(host).and_then(|()| self.submit(host));
        self.unless_refused(result)?;
        // A disabled display sends no completion that would check this later.
        self.confirm_lock(host);
        Ok(())
    }

    /// Follow the wishes in Power once no frame is in flight.
    fn switch(&mut self, host: &Host) -> Result<()> {
        for head in self.ports.iter_mut().flatten() {
            if head.retired || head.pending.is_some() {
                continue;
            }
            let port = head.route.port;
            let dark = host
                .outputs
                .heads
                .iter()
                .any(|h| usize::from(h.port) == port && host.power.dark(&h.output));
            if head.off == dark {
                continue;
            }
            if dark {
                head.scanout.clear()?;
            }
            head.off = dark;
            head.invalidate();
            println!("display {port} {}", if dark { "off" } else { "on" });
        }
        Ok(())
    }

    fn submit(&mut self, host: &mut Host) -> Result<()> {
        let dirty = std::mem::take(&mut host.dirty);
        let locked = host.screen.is_some();
        let waiting = host.screen.as_ref().and_then(|s| s.waiting()).cloned();
        if locked && dirty {
            // Locked frames track no damage beyond the cursor.
            host.outputs.touch(Bounds::from_size(host.outputs.size));
            for head in self.ports.iter_mut().flatten() {
                head.stale = [None, None];
            }
        }
        let mut ready = [false; 2];
        // Pointer motion alone submits only the heads that show the cursor.
        let moved = std::mem::take(&mut host.cursor.changed);
        let mut shots = if moved {
            host.cursor_shots()
        } else {
            Vec::new()
        };
        for head in self.ports.iter_mut().flatten().filter(|h| !h.retired) {
            head.dirty |= dirty;
            if moved
                && let Some(output) = host
                    .outputs
                    .heads
                    .iter()
                    .find(|o| usize::from(o.port) == head.route.port)
            {
                let old = on_head(&host.cursor.presented, output.id);
                head.dirty |= !on_head(&shots, output.id).eq(old);
            }
            ready[head.route.port] = head.dirty && !head.off && head.pending.is_none();
        }
        if !ready.contains(&true) {
            return Ok(());
        }
        if !moved {
            shots = host.cursor_shots();
        }
        let (mut layers, mut shadows, changed) = if locked {
            (Vec::new(), Vec::new(), None)
        } else {
            host.scene(Bounds::from_size(host.outputs.size))
        };
        let mut sheets = if locked { Vec::new() } else { host.sheets() };
        host.frames.full = false;
        // Even a busy head must remember this, because the scene reports
        // committed content only once.
        let regions = host.changes((&layers, &shadows, &sheets), changed);
        for output in &host.outputs.heads {
            if let Some(head) = &mut self.ports[usize::from(output.port)] {
                // Do not let damage of another head merge with this one's later.
                for rect in regions.clip(output.projection.pixels) {
                    #[cfg(feature = "nested-fixture")]
                    {
                        head.missed += u64::from(head.pending.is_some());
                    }
                    head.damage(rect);
                }
            }
        }
        for rect in regions.rects() {
            host.outputs.touch(*rect);
        }
        let mut submitted = [None, None];
        for output in &host.outputs.heads {
            let port = usize::from(output.port);
            if !ready[port] {
                continue;
            }
            let head = self.ports[port].as_mut().ok_or("missing scanout")?;
            let full = output.projection.pixels;
            let old = || on_head(&host.cursor.presented, output.id);
            let new = || on_head(&shots, output.id);
            let changed = !old().eq(new());
            if changed {
                for shot in old().chain(new()) {
                    head.damage(shot.rect);
                }
            }
            let view = View {
                host,
                scene: (&layers, &shadows, &shots),
                stale: &mut head.stale,
                #[cfg(feature = "nested-fixture")]
                painted: &mut head.painted,
                full,
                transform: output.output.current_transform(),
            };
            head.scanout.submit(&mut self.card.painter, view)?;
            head.pending = Some(Flip::new(Instant::now(), waiting.clone()));
            head.dirty = false;
            submitted[port] = Some((output.id, output.output.clone(), changed));
        }
        for (id, _, cursor) in submitted.iter().flatten() {
            if let Some(head) = host.outputs.heads.iter_mut().find(|h| h.id == *id) {
                head.submitted(*cursor);
            }
        }
        // Hit tests on busy heads must keep using the last submitted scene.
        let updated = |id| submitted.iter().flatten().any(|(head, ..)| *head == id);
        layers.retain(|p| updated(p.head));
        layers.extend(host.presented.iter().filter(|p| !updated(p.head)).copied());
        host.scratch = std::mem::replace(&mut host.presented, layers);
        shadows.retain(|s| updated(s.head));
        shadows.extend(host.shadows.iter().filter(|s| !updated(s.head)));
        Shadow::sort(&mut shadows);
        host.shadows = shadows;
        sheets.retain(|s| updated(s.head));
        let kept = std::mem::take(&mut host.panels.presented);
        sheets.extend(kept.into_iter().filter(|s| !updated(s.head)));
        host.panels.presented = sheets;
        shots.retain(|s| updated(s.head));
        shots.extend(host.cursor.presented.iter().filter(|s| !updated(s.head)));
        host.cursor.presented = shots;
        host.presented_roots(|root, output| {
            let Some(port) = submitted
                .iter()
                .position(|s| s.as_ref().is_some_and(|(_, o, _)| o == output))
            else {
                return;
            };
            let Some(callbacks) = self.ports[port]
                .as_mut()
                .and_then(|h| h.pending.as_mut())
                .and_then(|flip| flip.callbacks.as_mut())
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
    fn paused_flip_retains_only_its_drain_obligation_after_resume() {
        let start = Instant::now();
        let mut pending = Some(Flip::<u8>::new(start, None));
        let flip = pending.as_mut().unwrap();
        flip.invalidate();
        flip.invalidate();
        let resume = start + Duration::from_secs(60);
        assert!(flip.remaining(resume).is_err());
        flip.resume(resume);
        assert_eq!(flip.remaining(resume).unwrap(), Duration::from_secs(3));
        assert!(flip.remaining(resume + Duration::from_secs(4)).is_err());
        assert!(pending.take().unwrap().callbacks.is_none());
        assert!(pending.is_none());
        assert!(Flip::<u8>::new(resume, None).callbacks.is_some());
    }

    #[test]
    fn only_finished_black_frames_of_this_lock_confirm_it() {
        let now = Instant::now();
        // An ordinary frame was on its way when the lock arrived.
        assert_eq!(Flip::<u8>::new(now, None).proof(), None);
        let mut dark = Flip::new(now, Some(1));
        assert_eq!(dark.proof(), Some(1));
        // The seat left, so the late completion belongs to an old display.
        let mut stale = Flip::new(now, Some(1));
        stale.invalidate();
        assert_eq!(stale.proof(), None);

        assert!(proven(&1, [Some(&1), Some(&1)]));
        assert!(!proven(&1, [Some(&1), None]));
        assert!(!proven(&2, [Some(&1), Some(&2)]));
        assert!(!proven(&1, []));
    }

    #[test]
    fn oriented_projections_keep_physical_modes_and_round_trip_clicks() {
        for (port, left) in [(0, false), (1, true), (1, false)] {
            let (p, transform) = projection(port, left, |_, s| s);
            assert_eq!(transform.transform_size(p.pixels.size), (800, 600).into());
            assert_eq!(p.project(p.bounds()), p.pixels);
            for x in [p.area.x, p.area.x + p.area.width - 1] {
                for y in [0, p.area.height - 1] {
                    let (px, py) = p.origin((x, y)).into();
                    assert_eq!(
                        p.logical((px as f64, py as f64).into()),
                        Some((x as f64, y as f64).into())
                    );
                }
            }
        }
        let (primary, _) = projection(0, false, |_, s| s);
        let (secondary, _) = projection(1, true, |_, s| s);
        assert_eq!(primary.logical((800., 100.).into()), None);
        assert_eq!(
            secondary.logical((800., 100.).into()),
            Some((0., 50.).into())
        );
        assert_eq!(primary.logical((500., 700.).into()), None);
        assert_eq!(secondary.logical((500., 700.).into()), None);
    }
}
