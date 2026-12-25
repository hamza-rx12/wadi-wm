//! Displays that a program switched off, through wlr-output-power-management.
//! This records the wish. The direct host then disables the controller.
use super::{Host, outputs::Head};
use smithay::{
    output::Output,
    reexports::{
        wayland_protocols_wlr::output_power_management::v1::server::{
            zwlr_output_power_manager_v1::{self as manager, ZwlrOutputPowerManagerV1 as Manager},
            zwlr_output_power_v1::{self as control, Mode, ZwlrOutputPowerV1 as Control},
        },
        wayland_server::{
            Client, DataInit, Dispatch, DisplayHandle, GlobalDispatch, New, Resource, WEnum,
            backend::ClientId,
        },
    },
};

#[derive(Default)]
pub(super) struct Power {
    off: Vec<Output>,
    controls: Vec<(Control, Output)>,
}

impl Power {
    /// Only a host that owns its displays can switch them off.
    pub fn new(display: &DisplayHandle, owned: bool) -> Self {
        if owned {
            display.create_global::<Host, Manager, _>(1, ());
        }
        Self::default()
    }

    pub fn dark(&self, output: &Output) -> bool {
        self.off.contains(output)
    }

    fn mode(&self, output: &Output) -> Mode {
        if self.dark(output) {
            Mode::Off
        } else {
            Mode::On
        }
    }

    fn set(&mut self, output: &Output, mode: Mode) {
        if self.mode(output) == mode {
            return;
        }
        if mode == Mode::Off {
            self.off.push(output.clone());
        } else {
            self.off.retain(|o| o != output);
        }
        for (control, _) in self.controls.iter().filter(|(_, o)| o == output) {
            control.mode(mode);
        }
    }

    pub fn sleep(&mut self, heads: &[Head]) {
        for head in heads {
            self.set(&head.output, Mode::Off);
        }
    }

    /// Input must always lead out of the dark, even when the program that
    /// switched the displays off is gone. While one is on, leave the rest.
    #[cfg_attr(not(feature = "direct-input"), allow(dead_code))]
    pub fn wake(&mut self, heads: &[Head]) {
        if self.off.is_empty() || !heads.iter().all(|h| self.dark(&h.output)) {
            return;
        }
        for head in heads {
            self.set(&head.output, Mode::On);
        }
    }

    /// Forget displays that are gone. One that returns starts switched on.
    #[cfg_attr(not(feature = "direct-input"), allow(dead_code))]
    pub fn relayout(&mut self, heads: &[Head]) {
        let live = |output: &Output| heads.iter().any(|h| h.output == *output);
        self.off.retain(live);
        self.controls.retain(|(control, output)| {
            let keep = live(output);
            if !keep {
                control.failed();
            }
            keep
        });
    }
}

impl GlobalDispatch<Manager, ()> for Host {
    fn bind(
        _: &mut Self,
        _: &DisplayHandle,
        _: &Client,
        manager: New<Manager>,
        _: &(),
        init: &mut DataInit<'_, Self>,
    ) {
        init.init(manager, ());
    }
}

impl Dispatch<Manager, ()> for Host {
    fn request(
        host: &mut Self,
        _: &Client,
        _: &Manager,
        request: manager::Request,
        _: &(),
        _: &DisplayHandle,
        init: &mut DataInit<'_, Self>,
    ) {
        let manager::Request::GetOutputPower { id, output } = request else {
            return;
        };
        let control = init.init(id, ());
        let output = Output::from_resource(&output)
            .filter(|output| host.outputs.heads.iter().any(|h| h.output == *output));
        if let Some(output) = output {
            control.mode(host.power.mode(&output));
            host.power.controls.push((control, output));
        } else {
            control.failed();
        }
    }
}

impl Dispatch<Control, ()> for Host {
    fn request(
        host: &mut Self,
        _: &Client,
        control: &Control,
        request: control::Request,
        _: &(),
        _: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
        let control::Request::SetMode { mode } = request else {
            return;
        };
        let WEnum::Value(mode) = mode else {
            control.post_error(control::Error::InvalidMode, "unknown power mode");
            return;
        };
        // A control whose display is gone has already failed.
        let power = &mut host.power;
        let found = power.controls.iter().find(|(c, _)| c == control);
        if let Some(output) = found.map(|(_, output)| output.clone()) {
            power.set(&output, mode);
        }
    }

    fn destroyed(host: &mut Self, _: ClientId, control: &Control, _: &()) {
        host.power.controls.retain(|(c, _)| c != control);
    }
}
