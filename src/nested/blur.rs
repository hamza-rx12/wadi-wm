//! What lies behind transparent windows, blurred. A tile shows the desktop, and
//! a floating window shows everything below it. The small pictures are kept until
//! something in them changes, so new content, scrolling and an idle desktop cost
//! no new one.
use super::{
    Host,
    effects::{Blurred, Effects},
    render::{Bounds, Painted, Picture, Placement, Regions, Shadow},
};
use smithay::{
    backend::renderer::{ImportAll, ImportMem, Renderer},
    reexports::wayland_server::protocol::wl_surface::WlSurface,
    utils::Transform,
    wayland::compositor::{TraversalAction, with_surface_tree_downward},
};
use std::cell::{Cell, RefCell};
use wadi::{desktop::OutputId, layout::WindowId};

/// How often a window or panel changed, and its number of surfaces. One of them
/// can disappear without a change of the window.
type Content = (u64, usize);

fn content(root: &WlSurface, revision: u64) -> Content {
    let mut count = 0;
    with_surface_tree_downward(
        root,
        (),
        |_, _, _| TraversalAction::DoChildren(()),
        |_, _, _| count += 1,
        |_, _, _| true,
    );
    (revision, count)
}

/// Everything a picture depends on.
#[derive(PartialEq)]
struct Key {
    area: Bounds,
    reach: i32,
    scale: super::outputs::Scale,
    panels: Vec<(
        WlSurface,
        smithay::utils::Rectangle<i32, smithay::utils::Logical>,
        Content,
    )>,
    layers: Vec<(Placement, Content)>,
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
    /// How many pictures were made.
    pub made: Cell<u64>,
    /// No picture can be made, until the next configuration.
    pub failed: Cell<bool>,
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

/// Add the blurred windows that show a change: a floating one what lies near
/// and below it, and a tile the panels below all windows. Those changed on
/// the given displays.
pub(super) fn spread(layers: &[Placement], desktops: &[OutputId], changed: &mut Regions) {
    for place in layers.iter().filter(|p| p.blur > 0) {
        let near = || around(place);
        if desktops.contains(&place.head)
            || place.slot.floating && changed.rects().iter().any(|r| near().overlaps(*r))
        {
            changed.add(place.pixels);
        }
    }
}

/// Windows that show in an area, also through the blur of one another, and the
/// area that all of them can show.
fn below(layers: &[Placement], head: OutputId, mut area: Bounds) -> (Vec<Placement>, Bounds) {
    let mut seen = Vec::new();
    for place in layers.iter().rev().filter(|p| p.head == head) {
        if place.pixels.overlaps(area) {
            if place.blur > 0 && place.slot.floating {
                area = area.merge(around(place));
            }
            seen.push(*place);
        }
    }
    (seen, area)
}

impl Host {
    fn content(&self, place: &Placement) -> Content {
        let revision = match place.popup {
            Some(id) => (self.popups.items.iter().find(|p| p.id == id)).map(|p| p.revision),
            None => self.mapped.get(&place.slot.id).map(|v| v.revision),
        };
        self.layer_surface(place)
            .zip(revision)
            .map_or_else(Content::default, |(root, revision)| content(root, revision))
    }

    /// Make the pictures that this scene needs and has not kept.
    pub(super) fn prepare_blur<R>(
        &self,
        renderer: &mut R,
        layers: &[Placement],
        shadows: &[Shadow],
        full: Bounds,
    ) where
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
            let (seen, reached) = below(layers, place.head, area);
            let key = Key {
                area,
                reach: place.blur,
                scale: head.projection.scale,
                panels: self
                    .panels
                    .items
                    .iter()
                    .filter(|p| p.head == place.head && !p.above() && self.panel_shown(p))
                    // One beyond the edge cannot show.
                    .filter(|p| p.place(head.projection).1.is_some())
                    .map(|p| {
                        (
                            p.surface.wl_surface().clone(),
                            p.bounds,
                            content(p.surface.wl_surface(), p.revision),
                        )
                    })
                    .collect(),
                layers: seen.iter().map(|p| (*p, self.content(p))).collect(),
                shadows: shadows
                    .iter()
                    .filter(|s| {
                        s.head == place.head && s.under(layers) && s.pixels().overlaps(reached)
                    })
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
            });
            // Windows are worth more than their blur.
            let image = image.unwrap_or_else(|error| {
                diagnostic!("wadi-nested: blur is off until the next reload: {error}");
                None
            });
            let mut kept = self.blur.kept.borrow_mut();
            let Some(image) = image else {
                self.blur.failed.set(true);
                kept.clear();
                return;
            };
            kept.retain(|b| (b.head, b.window) != (place.head, window));
            self.blur.made.set(self.blur.made.get() + 1);
            kept.push(Backdrop {
                head: place.head,
                window,
                key,
                image,
            });
        }
        // Another head's frame says nothing about this one's.
        let mut kept = self.blur.kept.borrow_mut();
        kept.retain(|b| {
            used.contains(&(b.head, b.window))
                || !b.key.area.overlaps(full) && self.outputs.get(b.head).is_some()
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render::tests::window;

    fn blurred(id: u64, x: i32, floating: bool) -> Placement {
        let mut place = window(id, x, floating);
        place.blur = 20;
        place
    }

    #[test]
    fn whole_blocks_surround_a_window() {
        let place = blurred(1, 103, true);
        let area = around(&place);
        assert_eq!((area.loc.x % 4, area.size.w % 4), (0, 0));
        assert!(area.loc.x <= 103 - 24 && area.loc.x > 103 - 28);
        let mut moved = place;
        moved.pixels.loc.x += 4;
        assert_eq!(around(&moved).size, area.size);
        moved.pixels.loc.x = -7;
        assert_eq!(around(&moved).loc.x, -32);
    }

    #[test]
    fn a_change_spreads_through_stacked_windows_only_upwards() {
        // Each one is 40 wide and reaches about 24 further.
        let tile = window(1, 0, false);
        let layers = [tile, blurred(2, 50, true), blurred(3, 110, true)];
        let after = |layers: &[Placement], desktops: &[OutputId]| {
            let mut changed = Regions::from(tile.pixels);
            spread(layers, desktops, &mut changed);
            changed.rects().to_vec()
        };
        let [first, second, third] = [0, 1, 2].map(|i| layers[i].pixels);
        assert_eq!(after(&layers, &[]), [first, second, third]);
        let upwards = [layers[2], layers[1], tile];
        assert_eq!(after(&upwards, &[]), [first, second]);
        // A tile shows the desktop, and a window without blur shows nothing new.
        for above in [blurred(2, 50, false), window(2, 50, true)] {
            assert_eq!(after(&[tile, above], &[]), [first]);
        }
        let far = blurred(2, 300, true);
        assert_eq!(after(&[tile, far], &[]), [first]);
        // Another panel below the windows shows through every blurred one.
        let beside = blurred(3, 200, false);
        let desktop = [tile, far, beside, window(4, 400, false)];
        let shown = [first, far.pixels, beside.pixels];
        assert_eq!(after(&desktop, &[tile.head]), shown);
        assert_eq!(after(&desktop, &[OutputId(9)]), [first]);
    }

    #[test]
    fn a_picture_depends_on_what_lower_blur_shows() {
        let layers = [
            window(1, 0, false),
            blurred(2, 50, true),
            window(4, 400, false),
        ];
        let area = around(&blurred(3, 110, true));
        assert!(!area.overlaps(layers[0].pixels));
        let (seen, reached) = below(&layers, layers[0].head, area);
        assert_eq!(seen.len(), 2);
        assert!(reached.overlaps(layers[0].pixels) && !reached.overlaps(layers[2].pixels));
        assert_eq!(below(&layers[..1], layers[0].head, area).0.len(), 0);
        assert_eq!(below(&layers, OutputId(9), area).0.len(), 0);
    }
}
