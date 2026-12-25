//! The lid of a laptop. Closed, its panel leaves the layout while another
//! display remains. Without one, the screen locks and goes dark. Whether the
//! computer sleeps is up to logind.
use super::Host;

#[derive(Default)]
pub(super) struct Lid {
    pub closed: bool,
    /// Closed, and there is no other display to look at.
    pub alone: bool,
}

#[cfg_attr(not(feature = "direct-input"), allow(dead_code))]
impl Host {
    /// Whether the panel is out of use.
    pub(super) fn lid_shut(&self) -> bool {
        self.lid.closed && self.away.lid()
    }

    /// The displays follow on the next turn, so a quick change is only one.
    pub(super) fn lid_moved(&mut self, closed: bool) {
        self.lid.closed = closed;
        if !closed {
            // Closed again before the next turn, it still has to go dark.
            self.lid.alone = false;
            // Someone is here. Closing it says the opposite.
            self.idle.touched = true;
            self.away.retry();
            self.power.wake(&self.outputs.heads);
        }
    }

    /// Call when the displays are known. A key press can still light the
    /// panel, because a broken sensor must not leave anyone in the dark.
    pub(super) fn settle_lid(&mut self, others: bool) {
        let alone = self.lid_shut() && !others;
        if alone && !std::mem::replace(&mut self.lid.alone, alone) {
            self.lock_screen();
            self.displays_off();
        }
        self.lid.alone = alone;
    }
}
