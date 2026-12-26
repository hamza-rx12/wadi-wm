//! What lies behind transparent windows, blurred. A tile shows the desktop, and
//! a floating window shows everything below it. The small pictures are kept until
//! something in them changes, so new content, scrolling and an idle desktop cost
//! no new one.
use super::{
    Host, Result,
    effects::{Blurred, Effects},
    render::{Bounds, Picture, Placement, Regions, Shadow},
};
use smithay::{
    backend::renderer::{ImportAll, ImportMem, Renderer},
    reexports::wayland_server::protocol::wl_surface::WlSurface,
    utils::Transform,
};
use std::cell::{Cell, RefCell};
use wadi::{desktop::OutputId, layout::WindowId};

/// Everything a picture depends on.
#[derive(PartialEq)]
struct Key {
    area: Bounds,
    reach: i32,
    epoch: u64,
    panels: Vec<(
        WlSurface,
        smithay::utils::Rectangle<i32, smithay::utils::Logical>,
        u64,
    )>,
    layers: Vec<Placement>,
    shadows: Vec<Shadow>,
}

pub(super) struct Backdrop {
    head: OutputId,
    /// A floating window has its own. Tiles share one.
    window: Option<WindowId>,
    key: Key,
    pub image: Blurred,
}

impl Backdrop {
    pub fn area(&self) -> Bounds {
        self.key.area
    }
}

#[derive(Default)]
pub(super) struct Blur {
    pub kept: RefCell<Vec<Backdrop>>,
    /// Changes when a surface disappears without telling its window.
    pub epoch: u64,
    /// How many pictures were made.
    pub made: Cell<u64>,
}

pub(super) fn find<'a>(kept: &'a [Backdrop], place: &Placement) -> Option<&'a Backdrop> {
    let window = place.slot.floating.then_some(place.slot.id);
    kept.iter()
        .find(|b| b.head == place.head && b.window == window)
}

/// The part of the screen that a blurred window can show. Whole blocks of four
/// pixels keep the picture steady while the window moves.
fn around(place: &Placement) -> Bounds {
    let (reach, r) = (place.blur + 4, place.pixels);
    let near = |v: i32| (v - reach).div_euclid(4) * 4;
    let far = |v: i32| -((-v - reach).div_euclid(4) * 4);
    let (x, y) = (near(r.loc.x), near(r.loc.y));
    let end = (far(r.loc.x + r.size.w), far(r.loc.y + r.size.h));
    Bounds::new((x, y).into(), (end.0 - x, end.1 - y).into())
}

/// A change below a floating window also changes what it shows.
pub(super) fn spread(layers: &[Placement], mut changed: Bounds) -> Bounds {
    for place in layers.iter().filter(|p| p.blur > 0 && p.slot.floating) {
        if around(place).overlaps(changed) {
            changed = changed.merge(place.pixels);
        }
    }
    changed
}

/// Windows that show in an area, also through the blur of one another.
fn below(layers: &[Placement], head: OutputId, mut area: Bounds) -> Vec<Placement> {
    let mut seen = Vec::new();
    for place in layers.iter().rev().filter(|p| p.head == head) {
        if place.pixels.overlaps(area) {
            if place.blur > 0 && place.slot.floating {
                area = area.merge(around(place));
            }
            seen.push(*place);
        }
    }
    seen
}

impl Host {
    /// Make the pictures that this scene needs and has not kept.
    pub(super) fn prepare_blur<R>(
        &self,
        renderer: &mut R,
        layers: &[Placement],
        shadows: &[Shadow],
        full: Bounds,
    ) -> Result<()>
    where
        R: Renderer + Effects + ImportAll + ImportMem,
        R::TextureId: Send + Clone + 'static,
        R::Error: 'static,
    {
        let blurred = layers
            .iter()
            .enumerate()
            .filter(|(_, p)| p.blur > 0 && p.pixels.overlaps(full));
        let mut used: Vec<(OutputId, Option<WindowId>)> = Vec::new();
        for (index, place) in blurred {
            let window = place.slot.floating.then_some(place.slot.id);
            let Some(head) = self.outputs.get(place.head) else {
                continue;
            };
            if used.contains(&(place.head, window)) {
                continue;
            }
            used.push((place.head, window));
            let desktop = head.projection.pixels;
            let (area, layers, shadows) = if window.is_some() {
                let area = around(place).intersection(desktop).unwrap_or(desktop);
                (area, &layers[..index], shadows)
            } else {
                (desktop, &[][..], &[][..])
            };
            let key = Key {
                area,
                reach: place.blur,
                epoch: self.blur.epoch,
                panels: self
                    .panels
                    .items
                    .iter()
                    .filter(|p| p.head == place.head && !p.above() && self.panel_shown(p))
                    .map(|p| (p.surface.wl_surface().clone(), p.bounds, p.revision))
                    .collect(),
                layers: below(layers, place.head, area),
                shadows: shadows
                    .iter()
                    .filter(|s| s.head == place.head && s.under(layers))
                    .copied()
                    .collect(),
            };
            if find(&self.blur.kept.borrow(), place).is_some_and(|b| b.key == key) {
                continue;
            }
            let picture = Picture {
                layers,
                shadows,
                shots: &[],
                above: false,
            };
            let image = renderer.blur(area.size, place.blur, &mut |renderer, target| {
                let all = Regions::from(area);
                // The next pass runs in the same context, so it needs no fence.
                let _ = self.compose(renderer, target, picture, area, &all, Transform::Normal)?;
                Ok(())
            })?;
            let mut kept = self.blur.kept.borrow_mut();
            kept.retain(|b| (b.head, b.window) != (place.head, window));
            if let Some(image) = image {
                self.blur.made.set(self.blur.made.get() + 1);
                kept.push(Backdrop {
                    head: place.head,
                    window,
                    key,
                    image,
                });
            }
        }
        // Another head's frame says nothing about this one's.
        let mut kept = self.blur.kept.borrow_mut();
        kept.retain(|b| used.contains(&(b.head, b.window)) || !b.key.area.overlaps(full));
        Ok(())
    }
}
