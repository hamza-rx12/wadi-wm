//! Switch displays of the private compositor off and on. Each stdin line is
//! an output number and a mode, such as "0 off". Every event is printed.
#[path = "test-connection.rs"]
mod connection;
use rustix::event::{PollFd, PollFlags, poll};
use std::{error::Error, io};
use wayland_client::{
    Connection, Dispatch, QueueHandle, WEnum, delegate_noop,
    globals::{GlobalListContents, registry_queue_init},
    protocol::{wl_output::WlOutput, wl_registry},
};
use wayland_protocols_wlr::output_power_management::v1::client::{
    zwlr_output_power_manager_v1::ZwlrOutputPowerManagerV1 as Manager,
    zwlr_output_power_v1::{Event, Mode, ZwlrOutputPowerV1 as Control},
};

struct Client;
delegate_noop!(Client: Manager);
delegate_noop!(Client: ignore WlOutput);

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for Client {
    fn event(
        _: &mut Self,
        _: &wl_registry::WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<Control, usize> for Client {
    fn event(
        _: &mut Self,
        _: &Control,
        event: Event,
        index: &usize,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            Event::Mode {
                mode: WEnum::Value(mode),
            } => println!("power {index} {mode:?}"),
            Event::Failed => println!("power {index} failed"),
            _ => {}
        }
    }
}

fn main() -> Result<(), Box<dyn Error>> {
    let conn = connection::private_connection()?;
    let (globals, mut queue) = registry_queue_init::<Client>(&conn)?;
    let qh = queue.handle();
    let manager: Manager = globals.bind(&qh, 1..=1, ())?;
    let controls: Vec<Control> = globals
        .contents()
        .clone_list()
        .iter()
        .filter(|g| g.interface == "wl_output")
        .map(|g| globals.registry().bind(g.name, 1, &qh, ()))
        .enumerate()
        .map(|(i, output): (usize, WlOutput)| manager.get_output_power(&output, &qh, i))
        .collect();
    queue.roundtrip(&mut Client)?;
    println!("ready");
    let stdin = io::stdin();
    loop {
        queue.dispatch_pending(&mut Client)?;
        queue.flush()?;
        let Some(guard) = queue.prepare_read() else {
            continue;
        };
        let mut fds = [
            PollFd::from_borrowed_fd(guard.connection_fd(), PollFlags::IN),
            PollFd::new(&stdin, PollFlags::IN),
        ];
        poll(&mut fds, None)?;
        let input = !fds[1].revents().is_empty();
        if fds[0].revents().is_empty() {
            drop(guard);
        } else {
            guard.read()?;
        }
        if input {
            let mut bytes = [0; 256];
            let count = rustix::io::read(&stdin, &mut bytes)?;
            if count == 0 {
                return Ok(());
            }
            for line in std::str::from_utf8(&bytes[..count])?.lines() {
                let (index, mode) = line.split_once(' ').ok_or("expected INDEX MODE")?;
                controls[index.parse::<usize>()?].set_mode(match mode {
                    "on" => Mode::On,
                    "off" => Mode::Off,
                    _ => return Err("mode is on or off".into()),
                });
            }
        }
    }
}
