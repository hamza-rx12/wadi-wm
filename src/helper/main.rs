//! Talks to D-Bus for Wadi's own compositor, which starts this program. It
//! holds sleep back until the screen is locked and collects the requests of
//! programs that want the screen to stay on. If it crashes, nothing else does.
//!
//! Standard input is a socket. One byte is one message, see `Said`. The end
//! of the socket ends this program, and that lets go of everything it holds.
#![forbid(unsafe_code)]

use dbus::{
    Message,
    arg::OwnedFd,
    channel::{BusType, Channel, default_reply},
    message::MessageType,
    strings::ErrorName,
};
use std::{
    collections::BTreeMap,
    error::Error,
    io::{self, IsTerminal},
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};

type Result<T> = std::result::Result<T, Box<dyn Error>>;

/// Messages to the compositor. It answers `Sleep` with GO, once.
#[derive(Clone, Copy)]
#[repr(u8)]
enum Said {
    Sleep = b'S',
    Woke = b'W',
    StayAwake = b'I',
    Idle = b'R',
}
const GO: u8 = b'G';

const TIMEOUT: Duration = Duration::from_secs(5);
/// Far above any real use. A program could otherwise fill the memory.
const REQUESTS: usize = 256;

fn main() {
    if std::env::args_os().len() > 1 || io::stdin().is_terminal() {
        eprintln!("wadi-helper is started by Wadi and has no use on its own");
        std::process::exit(2);
    }
    if let Err(error) = run() {
        eprintln!("wadi-helper: {error}");
        std::process::exit(1);
    }
}

fn tell(said: Said) -> Result<()> {
    rustix::io::write(io::stdin(), &[said as u8])?;
    Ok(())
}

fn run() -> Result<()> {
    let login = explain("sleep cannot wait for the lock", Login::open());
    let saver = explain("programs cannot keep the screen on", Saver::open());
    if login.is_none() && saver.is_none() {
        return Ok(());
    }
    // Each bus gets a thread that sleeps until a message arrives.
    let held = login.as_ref().map(|login| login.held.clone());
    if let Some(mut login) = login {
        serve(move || {
            let message = next(&login.bus)?;
            login.handle(&message)
        });
    }
    if let Some(mut saver) = saver {
        serve(move || {
            let message = next(&saver.bus)?;
            saver.handle(message)
        });
    }
    loop {
        let mut byte = [0];
        match rustix::io::retry_on_intr(|| rustix::io::read(io::stdin(), &mut byte))? {
            0 => return Ok(()),
            _ if byte[0] == GO => {
                if let Some(held) = &held {
                    let mut held = held.lock().unwrap_or_else(PoisonError::into_inner);
                    // An answer can arrive after the sleep was called off.
                    if held.sleeping {
                        held.inhibitor = None;
                    }
                }
            }
            _ => return Err("unexpected message from the compositor".into()),
        }
    }
}

/// A failure on one bus ends the program. The compositor starts a new one.
fn serve(mut turn: impl FnMut() -> Result<()> + Send + 'static) {
    std::thread::spawn(move || {
        loop {
            if let Err(error) = turn() {
                eprintln!("wadi-helper: {error}");
                std::process::exit(1);
            }
        }
    });
}

fn explain<T>(lost: &str, result: Result<T>) -> Option<T> {
    result
        .map_err(|error| eprintln!("wadi-helper: {lost}: {error}"))
        .ok()
}

/// Wait for the next message.
fn next(bus: &Channel) -> Result<Message> {
    loop {
        // A blocking call can queue messages, so look before waiting.
        if let Some(message) = bus.pop_message() {
            return Ok(message);
        }
        bus.read_write(None).map_err(|()| "a message bus is gone")?;
    }
}

fn send(bus: &Channel, message: Message) -> Result<()> {
    bus.send(message).map_err(|()| "cannot send a message")?;
    bus.flush();
    Ok(())
}

fn call(bus: &Channel, message: Message) -> Result<Message> {
    Ok(bus.send_with_reply_and_block(message, TIMEOUT)?)
}

fn ask_bus(method: &str) -> Result<Message> {
    Ok(Message::new_method_call(
        "org.freedesktop.DBus",
        "/org/freedesktop/DBus",
        "org.freedesktop.DBus",
        method,
    )?)
}

/// Sleep starts once every delay inhibitor is closed, or after a few seconds.
struct Login {
    bus: Channel,
    held: Arc<Mutex<Held>>,
}

#[derive(Default)]
struct Held {
    inhibitor: Option<OwnedFd>,
    sleeping: bool,
}

impl Login {
    fn open() -> Result<Self> {
        let bus = Channel::get_private(BusType::System)?;
        let rule = "type='signal',sender='org.freedesktop.login1',\
                    interface='org.freedesktop.login1.Manager',member='PrepareForSleep'";
        call(&bus, ask_bus("AddMatch")?.append1(rule))?;
        let login = Self {
            bus,
            held: Default::default(),
        };
        login.take()?;
        Ok(login)
    }

    fn held(&self) -> std::sync::MutexGuard<'_, Held> {
        self.held.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn take(&self) -> Result<()> {
        let message = Message::new_method_call(
            "org.freedesktop.login1",
            "/org/freedesktop/login1",
            "org.freedesktop.login1.Manager",
            "Inhibit",
        )?
        .append3("sleep", "Wadi", "Lock the screen")
        .append1("delay");
        let inhibitor = call(&self.bus, message)?.read1()?;
        self.held().inhibitor = Some(inhibitor);
        Ok(())
    }

    fn handle(&mut self, message: &Message) -> Result<()> {
        if message.msg_type() != MessageType::Signal
            || message.member().as_deref() != Some("PrepareForSleep")
        {
            return Ok(());
        }
        let sleeping = message.read1()?;
        self.held().sleeping = sleeping;
        if sleeping {
            return tell(Said::Sleep);
        }
        if self.held().inhibitor.is_none() {
            explain("the next sleep cannot wait for the lock", self.take());
        }
        tell(Said::Woke)
    }
}

/// `org.freedesktop.ScreenSaver`, which browsers and games use.
struct Saver {
    bus: Channel,
    requests: BTreeMap<u32, String>,
    last: u32,
}

impl Saver {
    fn open() -> Result<Self> {
        let bus = Channel::get_private(BusType::Session)?;
        const DO_NOT_QUEUE: u32 = 4;
        const OWNER: u32 = 1;
        let reply: u32 = call(
            &bus,
            ask_bus("RequestName")?.append2("org.freedesktop.ScreenSaver", DO_NOT_QUEUE),
        )?
        .read1()?;
        if reply != OWNER {
            return Err("another program already offers org.freedesktop.ScreenSaver".into());
        }
        Ok(Self {
            bus,
            requests: BTreeMap::new(),
            last: 0,
        })
    }

    fn handle(&mut self, message: Message) -> Result<()> {
        let before = self.requests.is_empty();
        match message.msg_type() {
            MessageType::MethodCall => {
                let reply = self.answer(&message)?;
                if let Some(reply) = reply {
                    send(&self.bus, reply)?;
                }
            }
            MessageType::Signal if message.member().as_deref() == Some("NameOwnerChanged") => {
                let (name, _, new): (String, String, String) = message.read3()?;
                if new.is_empty() {
                    self.forget(&name)?;
                }
            }
            _ => {}
        }
        match (before, self.requests.is_empty()) {
            (true, false) => tell(Said::StayAwake),
            (false, true) => tell(Said::Idle),
            _ => Ok(()),
        }
    }

    fn answer(&mut self, message: &Message) -> Result<Option<Message>> {
        let path = message.path();
        let ours = matches!(
            path.as_deref(),
            Some("/org/freedesktop/ScreenSaver" | "/ScreenSaver")
        ) && message
            .interface()
            .is_none_or(|i| &*i == "org.freedesktop.ScreenSaver");
        let member = message.member();
        let (Some(sender), true) = (message.sender(), ours) else {
            return Ok(default_reply(message));
        };
        let refuse = |text| message.error(&ErrorName::from(FAILED), text);
        Ok(Some(match member.as_deref() {
            Some("Inhibit") => {
                if message.read2::<&str, &str>().is_err() {
                    refuse(c"expected a program name and a reason")
                } else if self.requests.len() >= REQUESTS {
                    refuse(c"too many requests")
                } else {
                    let cookie = self.add(&sender)?;
                    message.method_return().append1(cookie)
                }
            }
            Some("UnInhibit") => {
                let owned = message
                    .read1::<u32>()
                    .ok()
                    .filter(|cookie| self.requests.get(cookie).is_some_and(|s| **s == *sender));
                match owned {
                    Some(cookie) => {
                        self.requests.remove(&cookie);
                        self.unwatch(&sender)?;
                        message.method_return()
                    }
                    None => refuse(c"unknown cookie"),
                }
            }
            _ => return Ok(default_reply(message)),
        }))
    }

    fn add(&mut self, sender: &str) -> Result<u32> {
        if !self.requests.values().any(|s| s == sender) {
            // Watch only programs that asked, so others never wake this one.
            call(&self.bus, ask_bus("AddMatch")?.append1(rule(sender)))?;
        }
        // Some programs treat zero as no cookie.
        loop {
            self.last = self.last.wrapping_add(1);
            if self.last != 0 && !self.requests.contains_key(&self.last) {
                break;
            }
        }
        self.requests.insert(self.last, sender.to_owned());
        // It may have left before the rule was in place.
        let here: bool = call(&self.bus, ask_bus("NameHasOwner")?.append1(sender))?.read1()?;
        if !here {
            self.forget(sender)?;
        }
        Ok(self.last)
    }

    fn forget(&mut self, sender: &str) -> Result<()> {
        let before = self.requests.len();
        self.requests.retain(|_, s| s != sender);
        if self.requests.len() != before {
            self.unwatch(sender)?;
        }
        Ok(())
    }

    fn unwatch(&self, sender: &str) -> Result<()> {
        if !self.requests.values().any(|s| s == sender) {
            call(&self.bus, ask_bus("RemoveMatch")?.append1(rule(sender)))?;
        }
        Ok(())
    }
}

const FAILED: &str = "org.freedesktop.DBus.Error.Failed";

fn rule(sender: &str) -> String {
    format!(
        "type='signal',sender='org.freedesktop.DBus',interface='org.freedesktop.DBus',\
         member='NameOwnerChanged',arg0='{sender}'"
    )
}
