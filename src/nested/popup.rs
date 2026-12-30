//! Popups belong to a mapped window or panel, never to the WM inventory. Creation
//! order keeps a parent before every descendant, including during teardown.
use super::{
    Host,
    layer::Panel,
    outputs::Head,
    render::{Bounds, Placement, geometry},
};
use smithay::{
    desktop::utils::bbox_from_surface_tree,
    reexports::wayland_server::{
        Resource,
        protocol::{wl_seat::WlSeat, wl_surface::WlSurface},
    },
    utils::{Logical, Physical, Point, Rectangle, Serial},
    wayland::{
        compositor::with_states,
        shell::xdg::{PopupSurface, PositionerState, XdgPopupSurfaceData},
    },
};
use wadi::{desktop::OutputId, layout::WindowId};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    Created,
    WaitingForBuffer,
    Mapped,
}

/// Where a popup starts, also through other popups.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Owner {
    Window(WindowId),
    Panel(WlSurface),
}

pub(super) struct Popup {
    pub id: u64,
    pub owner: Owner,
    pub parent: Option<u64>,
    pub surface: PopupSurface,
    phase: Phase,
    pub damaged: bool,
    /// Another number after every commit, never used by two popups.
    pub revision: u64,
    grabbed: bool,
    positioner: PositionerState,
}

impl Popup {
    // Only the state acked and subsequently committed by the client moves
    // pixels. A reposition request may still be awaiting a response.
    pub fn geometry(&self) -> Option<Rectangle<i32, Logical>> {
        with_states(self.surface.wl_surface(), |s| {
            let role = s.data_map.get::<XdgPopupSurfaceData>()?.lock().ok()?;
            Some(role.current.geometry)
        })
    }

    pub fn configure(
        &self,
        parent: (i32, i32),
        mut target: Rectangle<i32, Logical>,
        token: Option<u32>,
    ) {
        target.loc.x -= parent.0;
        target.loc.y -= parent.1;
        let geometry = self.positioner.get_unconstrained_geometry(target);
        self.surface.with_pending_state(|state| {
            state.positioner = self.positioner;
            state.geometry = geometry;
        });
        if let Some(token) = token {
            self.surface.send_repositioned(token);
        } else if let Err(e) = self.surface.send_pending_configure() {
            diagnostic!("wadi-nested: popup configure failed: {e}");
        }
    }

    pub fn mapped(&self) -> bool {
        self.phase == Phase::Mapped
    }

    pub fn needs_configure(&self) -> bool {
        match self.phase {
            Phase::Created => false,
            Phase::WaitingForBuffer => !self.surface.is_initial_configure_sent(),
            Phase::Mapped => self.positioner.reactive,
        }
    }
}

/// A popup that will learn its parent from another protocol. Some programs
/// ask for a grab or another place before that.
struct Orphan {
    surface: PopupSurface,
    positioner: PositionerState,
    grab: Option<(WlSeat, Serial)>,
    token: Option<u32>,
}

#[derive(Default)]
pub(super) struct Popups {
    pub items: Vec<Popup>,
    orphans: Vec<Orphan>,
    /// The last number given to a popup or to its content.
    last: u64,
    press: Option<(Serial, Owner)>,
}

/// A popup of a panel, where it shows now.
pub(super) struct PanelPopup<'a> {
    pub panel: &'a Panel,
    pub popup: &'a Popup,
    pub head: &'a Head,
    /// Where its window geometry starts.
    anchor: (i32, i32),
    /// The pixel where its surface tree starts, and all that can show of it.
    pub start: Point<i32, Physical>,
    pub pixels: Option<Bounds>,
}

impl Popups {
    pub fn get(&self, id: u64) -> Option<&Popup> {
        self.items.iter().find(|p| p.id == id && p.surface.alive())
    }
    pub fn grabbed(&self) -> Option<&Popup> {
        self.items.iter().rev().find(|p| p.grabbed)
    }
    pub fn pressed(&mut self, serial: Serial, owner: Owner) {
        self.press = Some((serial, owner));
    }
    /// A panel's menu that has the keyboard.
    pub fn panel_menu(&self) -> Option<&Popup> {
        // A submenu can still wait for its first picture.
        let mut menus = self.items.iter().rev().filter(|p| p.grabbed && p.mapped());
        menus.find(|p| matches!(p.owner, Owner::Panel(_)))
    }
    /// The popup or one of its subsurfaces has new content.
    pub fn touch(&mut self, index: usize) {
        self.last += 1;
        self.items[index].revision = self.last;
        self.items[index].damaged = true;
    }
    fn orphan(&mut self, surface: &PopupSurface) -> Option<&mut Orphan> {
        self.orphans.iter_mut().find(|o| o.surface == *surface)
    }
    /// It is gone, or has its parent now.
    pub fn forget_orphan(&mut self, root: &WlSurface) {
        self.orphans.retain(|o| o.surface.wl_surface() != root);
    }
    pub fn allows(&self, surface: &WlSurface) -> bool {
        self.grabbed()
            .is_none_or(|p| p.surface.wl_surface().id().same_client_as(&surface.id()))
    }
}

impl Host {
    pub(super) fn layer_surface(&self, place: &Placement) -> Option<&WlSurface> {
        if let Some(id) = place.popup {
            return Some(self.popups.get(id)?.surface.wl_surface());
        }
        Some(self.mapped.get(&place.slot.id)?.top.wl_surface())
    }

    pub(super) fn await_parent(&mut self, surface: PopupSurface, positioner: PositionerState) {
        self.popups.orphans.push(Orphan {
            surface,
            positioner,
            grab: None,
            token: None,
        });
    }

    /// Its parent is known. Do what was asked for before.
    pub(super) fn adopt_popup(&mut self, surface: &PopupSurface) {
        let mut orphans = self.popups.orphans.iter();
        let Some(i) = orphans.position(|o| o.surface == *surface) else {
            return;
        };
        let orphan = self.popups.orphans.remove(i);
        self.add_popup(orphan.surface.clone(), orphan.positioner);
        if let Some((seat, serial)) = orphan.grab {
            self.grab_popup(orphan.surface.clone(), seat, serial);
        }
        if let Some(token) = orphan.token {
            self.reposition(orphan.surface, orphan.positioner, token);
        }
    }

    pub(super) fn add_popup(&mut self, surface: PopupSurface, positioner: PositionerState) {
        if self.screen.is_some() {
            surface.send_popup_done();
            return;
        }
        let parent = surface.get_parent_surface();
        let Some((owner, parent)) = parent.and_then(|root| {
            if let Some(id) = self.id(&root) {
                return Some((Owner::Window(id), None));
            }
            let mut popups = self.popups.items.iter();
            if let Some(p) = popups.find(|p| p.surface.wl_surface() == &root) {
                return p.mapped().then(|| (p.owner.clone(), Some(p.id)));
            }
            self.shown_panel(&root)?;
            Some((Owner::Panel(root), None))
        }) else {
            surface.send_popup_done();
            return;
        };
        let root = surface.wl_surface().clone();
        self.popups.last += 1;
        self.popups.items.push(Popup {
            id: self.popups.last,
            owner,
            parent,
            surface,
            positioner,
            phase: Phase::Created,
            damaged: false,
            revision: 0,
            grabbed: false,
        });
        self.announce_scale(&root);
    }

    pub(super) fn grab_popup(&mut self, surface: PopupSurface, seat: WlSeat, serial: Serial) {
        let Some(index) = self.popups.items.iter().position(|p| p.surface == surface) else {
            if let Some(orphan) = self.popups.orphan(&surface) {
                orphan.grab = Some((seat, serial));
            }
            return;
        };
        let p = &self.popups.items[index];
        if p.mapped() {
            use smithay::reexports::wayland_protocols::xdg::shell::server::xdg_popup;
            surface
                .xdg_popup()
                .post_error(xdg_popup::Error::InvalidGrab, "grab after mapping");
            return;
        }
        let current = self.popups.grabbed();
        let allowed = self.active
            && self.managed()
            && self.seat.owns(&seat)
            && !p.grabbed
            && p.parent == current.map(|g| g.id)
            && current.is_none_or(|g| g.owner == p.owner)
            && matches!(&self.popups.press, Some((s, owner)) if (s, owner) == (&serial, &p.owner));
        if allowed {
            self.popups.items[index].grabbed = true;
        } else {
            self.remove_popup(index, true);
        }
    }

    fn configure_popup(&mut self, index: usize, token: Option<u32>) {
        let popup = &self.popups.items[index];
        let place = match &popup.owner {
            Owner::Window(id) => self
                .presented
                .iter()
                .find(|p| p.slot.id == *id && p.popup == popup.parent)
                .map(|p| (p.anchor, p.head)),
            // Nothing has to be shown first.
            Owner::Panel(root) => self.beside_panel(popup, root),
        };
        if let Some((anchor, head)) = place
            && let Some(head) = self.outputs.get(head)
        {
            popup.configure(anchor, head.projection.bounds(), token);
        } else if token.is_some() || matches!(popup.owner, Owner::Panel(_)) {
            self.remove_popup(index, true);
            self.sync_focus();
        } else {
            // Its mapped parent may still be waiting for the first swap.
            self.dirty = true;
        }
    }

    pub(super) fn reposition(
        &mut self,
        surface: PopupSurface,
        positioner: PositionerState,
        token: u32,
    ) {
        if let Some(i) = self.popups.items.iter().position(|p| p.surface == surface) {
            self.popups.items[i].positioner = positioner;
            self.configure_popup(i, Some(token));
        } else if let Some(orphan) = self.popups.orphan(&surface) {
            (orphan.positioner, orphan.token) = (positioner, Some(token));
        }
    }

    pub(super) fn popup_commit(&mut self, root: &WlSurface, buffer: bool) -> bool {
        let Some(i) = self
            .popups
            .items
            .iter()
            .position(|p| p.surface.wl_surface() == root)
        else {
            // It needed a parent before its first commit.
            let mut orphans = self.popups.orphans.iter();
            let Some(i) = orphans.position(|o| o.surface.wl_surface() == root) else {
                return false;
            };
            self.popups.orphans.remove(i).surface.send_popup_done();
            return true;
        };
        let p = &mut self.popups.items[i];
        if buffer {
            if p.surface.ensure_configured() {
                let first = !p.mapped();
                p.phase = Phase::Mapped;
                let grabbed = p.grabbed;
                self.popups.touch(i);
                self.dirty = true;
                if first {
                    self.enter_popup(i);
                    if grabbed {
                        self.sync_focus();
                    }
                }
                // Its own popups start from its new place.
                self.follow_panels();
            }
        } else if p.mapped() {
            self.remove_popup(i, false);
            self.sync_focus();
        } else if !p.surface.is_initial_configure_sent() {
            p.phase = Phase::WaitingForBuffer;
            self.configure_popup(i, None);
        }
        true
    }

    pub(super) fn remove_popup(&mut self, index: usize, notify: bool) {
        // Mark the subtree in creation order, then dismiss youngest first.
        let mut ids = vec![self.popups.items[index].id];
        for p in &self.popups.items[index + 1..] {
            if p.parent.is_some_and(|id| ids.contains(&id)) {
                ids.push(p.id);
            }
        }
        for i in (index..self.popups.items.len()).rev() {
            if !ids.contains(&self.popups.items[i].id) {
                continue;
            }
            let p = self.popups.items.remove(i);
            self.forget_surface_pointer(p.surface.wl_surface());
            self.outputs.membership(p.surface.wl_surface(), None);
            if (notify || i != index) && p.surface.alive() {
                p.surface.send_popup_done();
            }
        }
        self.dirty = true;
    }

    pub(super) fn dismiss_owner(&mut self, owner: &Owner) {
        while let Some(i) = self.popups.items.iter().rposition(|p| p.owner == *owner) {
            self.remove_popup(i, true);
        }
        if matches!(&self.popups.press, Some((_, o)) if o == owner) {
            self.popups.press = None;
        }
    }

    /// A mapped panel that no fullscreen window or lock hides.
    fn shown_panel(&self, root: &WlSurface) -> Option<&Panel> {
        let mut panels = self.panels.items.iter();
        let panel = panels.find(|p| p.surface.wl_surface() == root)?;
        (self.screen.is_none() && self.panel_shown(panel)).then_some(panel)
    }

    /// Where the parent of a panel's popup starts.
    fn beside_panel(&self, popup: &Popup, root: &WlSurface) -> Option<((i32, i32), OutputId)> {
        let panel = self.shown_panel(root)?;
        let start = panel.bounds.loc.into();
        let anchor = match popup.parent {
            Some(id) => {
                let popups = self.panel_popups();
                popups.iter().rev().find(|p| p.popup.id == id)?.anchor
            }
            None => start,
        };
        Some((anchor, panel.head))
    }

    /// A window's popup learns its display when it is drawn.
    fn enter_popup(&self, index: usize) {
        let popup = &self.popups.items[index];
        if let Owner::Panel(root) = &popup.owner
            && let Some(panel) = self.shown_panel(root)
        {
            let root = popup.surface.wl_surface();
            self.outputs.membership(root, Some(panel.head));
        }
    }

    /// The popups of panels, the lowest first. They lie above everything else.
    pub(super) fn panel_popups(&self) -> Vec<PanelPopup<'_>> {
        let mut shown: Vec<PanelPopup<'_>> = Vec::new();
        for popup in &self.popups.items {
            shown.extend(self.panel_popup(popup, &shown));
        }
        shown
    }

    /// Its parent is among those before it.
    fn panel_popup<'a>(
        &'a self,
        popup: &'a Popup,
        before: &[PanelPopup<'a>],
    ) -> Option<PanelPopup<'a>> {
        let Owner::Panel(root) = &popup.owner else {
            return None;
        };
        if !popup.mapped() || !popup.surface.alive() {
            return None;
        }
        let panel = self.shown_panel(root)?;
        let head = self.outputs.get(panel.head)?;
        let parent = match popup.parent {
            Some(id) => before.iter().rev().find(|p| p.popup.id == id)?.anchor,
            None => panel.bounds.loc.into(),
        };
        let at = popup.geometry()?.loc;
        let (x, y) = (parent.0.saturating_add(at.x), parent.1.saturating_add(at.y));
        let root = popup.surface.wl_surface();
        let inner = geometry(root).loc;
        let origin = (x.saturating_sub(inner.x), y.saturating_sub(inner.y));
        // With its shadow, which lies outside of its window geometry.
        let all = bbox_from_surface_tree(root, (0, 0));
        let (start, content) = head.projection.surface(origin, all);
        let shown = content.intersection(head.projection.pixels);
        Some(PanelPopup {
            panel,
            popup,
            head,
            anchor: (x, y),
            start,
            pixels: shown.filter(|r| !r.is_empty()),
        })
    }

    /// Panels were arranged. Popups follow, and some want another place then.
    pub(super) fn follow_panels(&self) {
        for popup in &self.popups.items {
            if let Owner::Panel(root) = &popup.owner
                && popup.mapped()
                && popup.needs_configure()
                && let Some((anchor, head)) = self.beside_panel(popup, root)
                && let Some(head) = self.outputs.get(head)
            {
                popup.configure(anchor, head.projection.bounds(), None);
            }
        }
    }

    /// Close what cannot stay open beside its panel.
    pub(super) fn close_panel_popups(&mut self) {
        while let Some(i) = self.popups.items.iter().rposition(
            |p| matches!(&p.owner, Owner::Panel(root) if self.shown_panel(root).is_none()),
        ) {
            self.remove_popup(i, true);
        }
        // Another panel wants the keyboard for itself.
        if let Some(taker) = self.panels.exclusive()
            && let Some(owner @ Owner::Panel(root)) = self.popups.grabbed().map(|p| &p.owner)
            && root != taker.surface.wl_surface()
        {
            self.dismiss_owner(&owner.clone());
        }
    }

    pub(super) fn popup_focus(&mut self, focus: Option<WindowId>) -> Option<WlSurface> {
        // The focus of the WM says nothing about panels.
        let lost = |owner: &Owner| matches!(owner, Owner::Window(id) if Some(*id) != focus);
        if matches!(&self.popups.press, Some((_, o)) if lost(o)) && !self.engine.busy() {
            self.popups.press = None;
        }
        if !self.active || !self.managed() {
            self.popups.press = None;
            while let Some(i) = self.popups.items.len().checked_sub(1) {
                self.remove_popup(i, true);
            }
        } else if let Some(owner) = self.popups.grabbed().map(|g| g.owner.clone())
            && lost(&owner)
            && !self.engine.busy()
        {
            self.dismiss_owner(&owner);
        }
        self.popups
            .items
            .iter()
            .rev()
            .find(|p| p.grabbed && p.mapped() && !lost(&p.owner) && p.surface.alive())
            .map(|p| p.surface.wl_surface().clone())
    }
}
