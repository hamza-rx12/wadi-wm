use super::protocol::{
    river_node_v1::RiverNodeV1,
    river_output_v1::RiverOutputV1,
    river_window_v1::{Capabilities, Edges, RiverWindowV1},
};
use std::time::Instant;
use wadi::layout::{
    Frame, Slot,
    motion::{Animation, Motion},
};
use wayland_client::Proxy;

pub(super) struct Window {
    pub proxy: RiverWindowV1,
    pub info: crate::config::WindowInfo,
    node: RiverNodeV1,
    pub actual: Option<(i32, i32)>,
    pub slot: Option<Slot>,
    pub next: Option<Slot>,
    pub motion: Option<Motion>,
    proposed: Option<(i32, i32)>,
    presented: Option<Frame>,
    border: Option<(i32, [u8; 3])>,
    hidden: bool,
    floating: Option<bool>,
    fullscreen: Option<RiverOutputV1>,
}

impl Window {
    pub fn new(proxy: RiverWindowV1, node: RiverNodeV1) -> Self {
        Self {
            proxy,
            info: Default::default(),
            node,
            actual: None,
            slot: None,
            next: None,
            motion: None,
            proposed: None,
            presented: None,
            border: None,
            hidden: false,
            floating: None,
            fullscreen: None,
        }
    }

    pub fn raise(&self) {
        self.node.place_top();
    }

    fn set_fullscreen(&mut self, output: Option<&RiverOutputV1>) {
        if self.fullscreen.as_ref() == output {
            return;
        }
        if let Some(output) = output {
            self.proxy.inform_fullscreen();
            self.proxy.fullscreen(output);
            if self.hidden {
                self.proxy.show();
                self.hidden = false;
            }
        } else {
            // An unplug implicitly exits fullscreen. Restore a valid fallback
            // even if this transaction also moves us to a hidden workspace.
            if self.fullscreen.as_ref().is_some_and(Proxy::is_alive) {
                self.proxy.exit_fullscreen();
            }
            self.proxy.inform_not_fullscreen();
            if let Some(slot) = self.next.or(self.slot) {
                self.proxy.propose_dimensions(slot.width, slot.height);
                self.proposed = Some((slot.width, slot.height));
                let pos = slot
                    .frame((slot.width, slot.height))
                    .map_or((0, 0), |f| (f.x, f.y));
                self.node.set_position(pos.0, pos.1);
            }
            self.presented = None;
        }
        self.fullscreen = output.cloned();
    }

    pub fn arrange(
        &mut self,
        output: Option<&RiverOutputV1>,
        animation: Option<(Instant, Animation)>,
        trace: bool,
    ) {
        if self.proposed.is_none() && self.floating.is_none() {
            self.proxy.set_capabilities(Capabilities::Fullscreen);
            self.proxy.use_ssd();
        }
        let previous_fullscreen = self.fullscreen.is_some();
        self.set_fullscreen(output);
        let Some(slot) = self.next.take() else {
            // A window can open while outputs are disconnected, or become
            // hidden in its first batch. River still needs an initial proposal
            // before it will send the client's first configure.
            if self.proposed.is_none() && output.is_none() {
                self.proxy.propose_dimensions(0, 0);
                self.proposed = Some((0, 0));
            }
            self.motion = None;
            self.slot = None;
            return;
        };
        if previous_fullscreen || output.is_some() || animation.is_none() {
            self.motion = None;
        } else if let (Some(old), Some((now, settings))) = (self.slot, animation)
            && old != slot
        {
            let from = self.motion.map_or(old, |m| m.sample(old, now).0);
            self.motion = Motion::start(from, slot, settings, now);
        }
        self.propose(slot, trace);
    }

    fn propose(&mut self, slot: Slot, trace: bool) {
        if self.floating != Some(slot.floating) {
            self.proxy.set_tiled(if slot.floating {
                Edges::empty()
            } else {
                Edges::all()
            });
            self.floating = Some(slot.floating);
        }
        if self.fullscreen.is_none() && self.proposed != Some((slot.width, slot.height)) {
            if trace {
                diagnostic!("propose {:?} {}x{}", slot.id, slot.width, slot.height);
            }
            self.proxy.propose_dimensions(slot.width, slot.height);
            self.proposed = Some((slot.width, slot.height));
        }
        self.slot = Some(slot);
    }

    pub fn render(&mut self, color: [u8; 3], trace: bool, now: Instant) {
        if self.fullscreen.is_some() {
            return;
        }
        let sample = match (self.slot, self.motion) {
            (Some(slot), Some(motion)) => {
                let (sample, more) = motion.sample(slot, now);
                if !more {
                    self.motion = None;
                }
                Some(sample)
            }
            _ => self.slot,
        };
        let visible = sample
            .zip(self.actual)
            .and_then(|(s, a)| s.frame(a).map(|f| (s, f)));
        let Some((slot, frame)) = visible else {
            if !self.hidden {
                self.proxy.hide();
                self.hidden = true;
                if trace {
                    diagnostic!("hide {:?}", self.slot.map(|s| s.id));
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
                diagnostic!("place {:?} {frame:?}", slot.id);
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
        let color = if slot.border == 0 { [0; 3] } else { color };
        if self.border != Some((slot.border, color)) {
            // River represents each channel as a fraction of u32::MAX.
            let [r, g, b] = color.map(|c| u32::from(c) * 0x01010101);
            self.proxy
                .set_borders(Edges::all(), slot.border, r, g, b, u32::MAX);
            self.border = Some((slot.border, color));
        }
    }

    pub fn destroy(self) {
        self.node.destroy();
        self.proxy.destroy();
    }
}
