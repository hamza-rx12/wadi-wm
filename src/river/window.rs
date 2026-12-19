use super::protocol::{
    river_node_v1::RiverNodeV1,
    river_window_v1::{Capabilities, Edges, RiverWindowV1},
};
use wadi::layout::{Frame, Slot};

pub(super) struct Window {
    pub proxy: RiverWindowV1,
    node: RiverNodeV1,
    pub actual: Option<(i32, i32)>,
    pub slot: Option<Slot>,
    proposed: Option<(i32, i32)>,
    presented: Option<Frame>,
    border: Option<(i32, bool)>,
    hidden: bool,
}

impl Window {
    pub fn new(proxy: RiverWindowV1, node: RiverNodeV1) -> Self {
        Self {
            proxy,
            node,
            actual: None,
            slot: None,
            proposed: None,
            presented: None,
            border: None,
            hidden: false,
        }
    }

    pub fn propose(&mut self, slot: Slot) {
        if self.proposed.is_none() {
            self.proxy.set_capabilities(Capabilities::empty());
            self.proxy.set_tiled(Edges::all());
            self.proxy.use_ssd();
        }
        if self.proposed != Some((slot.width, slot.height)) {
            self.proxy.propose_dimensions(slot.width, slot.height);
            self.proposed = Some((slot.width, slot.height));
        }
        self.slot = Some(slot);
    }

    pub fn render(&mut self, focused: bool, trace: bool) {
        let visible = self
            .slot
            .zip(self.actual)
            .and_then(|(s, a)| s.frame(a).map(|f| (s, f)));
        let Some((slot, frame)) = visible else {
            if !self.hidden {
                self.proxy.hide();
                self.hidden = true;
                if trace {
                    eprintln!("hide {:?}", self.slot.map(|s| s.id));
                }
            }
            return;
        };
        if self.hidden {
            self.proxy.show();
            self.hidden = false;
        }
        if self.presented != Some(frame) {
            if trace {
                eprintln!("place {:?} {frame:?}", slot.id);
            }
            if self.presented.map(|f| (f.x, f.y)) != Some((frame.x, frame.y)) {
                self.node.set_position(frame.x, frame.y);
            }
            if self.presented.map(|f| f.clip) != Some(frame.clip) {
                let c = frame.clip;
                self.proxy.set_clip_box(c.x, c.y, c.width, c.height);
            }
            if self.presented.map(|f| (f.content_width, f.content_height))
                != Some((frame.content_width, frame.content_height))
            {
                self.proxy
                    .set_content_clip_box(0, 0, frame.content_width, frame.content_height);
            }
            self.presented = Some(frame);
        }
        if self.border != Some((slot.border, focused)) {
            let (r, g, b) = if focused {
                (0x70707070, 0xcacacaca, 0xc0c0c0c0)
            } else {
                (0x40404040, 0x46464646, 0x50505050)
            };
            self.proxy
                .set_borders(Edges::all(), slot.border, r, g, b, u32::MAX);
            self.border = Some((slot.border, focused));
        }
    }

    pub fn destroy(self) {
        self.node.destroy();
        self.proxy.destroy();
    }
}
