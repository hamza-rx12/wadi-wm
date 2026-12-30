//! Apply a complete accepted batch during management. Rendering only samples it.
use wadi::{
    layout::{Slot, WindowId},
    wm::{Decisions, Target},
};

#[derive(Default)]
pub(super) struct Scene {
    // Last submitted relative order, bottom first. New nodes have no
    // guaranteed initial position. Retired IDs can never match again.
    submitted: Vec<WindowId>,
}

impl Scene {
    pub fn apply<'a>(
        &mut self,
        decisions: &'a Decisions,
        mut arrange: impl FnMut(WindowId, Option<Slot>),
    ) -> &'a [WindowId] {
        for &target in decisions.targets() {
            match target {
                Target::Hidden(id) | Target::Minimized(id) => arrange(id, None),
                Target::Placed(_, slot) => arrange(slot.id, Some(slot)),
            }
        }

        let order = decisions.stack();
        if self.submitted == order {
            return &[];
        }
        // place_top preserves the relative order of all untouched nodes.
        // Keep the longest prefix already in that order, ignoring closures.
        // Even with no known order we can leave the bottom node in place.
        let mut old = self.submitted.iter();
        let prefix = order.iter().take_while(|id| old.any(|w| w == *id)).count();
        self.submitted.clear();
        self.submitted.extend_from_slice(order);
        &order[prefix.max(1).min(order.len())..]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wadi::{
        desktop::OutputId,
        layout::Rect,
        wm::{Change, Inventory, Output, Window},
    };

    #[test]
    fn apply_overlap_hiding_and_stack_independently_of_focus() {
        let mut scene = Scene::default();
        let mut inventory = Inventory::default();
        let output = OutputId(1);
        let area = Rect {
            x: 0,
            y: 0,
            width: 800,
            height: 600,
        };
        inventory
            .apply(Change::Connect(Output {
                id: output,
                area,
                usable: Some(area),
            }))
            .unwrap();
        let [a, b, c, d] = [1, 2, 3, 4].map(WindowId);
        for id in [a, b, c, d] {
            inventory.apply(Change::Open(Window::new(id))).unwrap();
        }
        let tile = |id, x| {
            Slot::new(
                id,
                area,
                Rect {
                    x,
                    y: 0,
                    width: 200,
                    height: 150,
                },
                2,
                true,
            )
            .unwrap()
        };
        let first = tile(a, 10);
        let second = tile(b, 80);
        let outside = tile(d, -300);
        let targets = [
            Target::Placed(output, first),
            Target::Placed(output, second),
            Target::Hidden(c),
            Target::Placed(output, outside),
        ];
        let batch = inventory
            .publish(&targets, Some(&[d, c, a, b]), Some(output), Some(a), &[])
            .unwrap();
        let mut slots = Vec::new();
        let raises = scene.apply(batch, |id, slot| slots.push((id, slot)));
        assert_eq!(
            slots,
            [
                (a, Some(first)),
                (b, Some(second)),
                (c, None),
                (d, Some(outside))
            ]
        );
        assert_eq!(raises, &[c, a, b]);
        assert!(scene.apply(batch, |_, _| {}).is_empty());

        let batch = inventory
            .publish(&[], Some(&[d, c, b, a]), Some(output), Some(a), &[])
            .unwrap();
        assert_eq!(scene.apply(batch, |_, _| {}), &[a]);
        inventory.apply(Change::Close(b)).unwrap();
        let batch = inventory
            .publish(&[], None, Some(output), Some(a), &[])
            .unwrap();
        assert!(scene.apply(batch, |id, _| assert_ne!(id, b)).is_empty());
        assert_eq!(scene.submitted, [d, c, a]);
        for id in [a, c, d] {
            inventory.apply(Change::Close(id)).unwrap();
        }
        assert!(
            scene
                .apply(inventory.decisions(), |_, _| unreachable!())
                .is_empty()
        );
    }
}
