//! Private value types for this executable only. No protocol objects, raw
//! key events, script values or process-control requests cross this boundary.
use super::{
    Input, Profile,
    restore::{Restore, State},
};
use serde::{Deserialize, Serialize};
use wadi::{
    desktop::{DragKind, Edges, OutputId},
    layout::{Rect, SizeHints, Slot, WindowId},
    wm::{Change, Decisions, Inventory, Output, Target, Window, Workspace},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Stamp {
    pub session: u64,
    pub sequence: u64,
}

#[derive(Serialize, Deserialize)]
pub struct Request {
    pub stamp: Stamp,
    /// Only the first request to a replacement worker has one.
    pub restore: Option<Restore>,
    pub batch: Vec<Message>,
}

#[derive(Serialize, Deserialize)]
pub struct Reply {
    #[cfg(feature = "nested-fixture")]
    pub calls: [u64; 3],
    pub stop: bool,
    pub launches: Vec<Vec<String>>,
    pub asks: Vec<super::Ask>,
    pub fullscreen: Vec<u64>,
    pub state: State,
    pub stamp: Stamp,
    pub result: Result<Snapshot, String>,
    pub profile: Option<Profile>,
    pub report: Option<super::Report>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Bounds(i32, i32, i32, i32);
impl From<Rect> for Bounds {
    fn from(r: Rect) -> Self {
        Self(r.x, r.y, r.width, r.height)
    }
}
impl From<Bounds> for Rect {
    fn from(b: Bounds) -> Self {
        Self {
            x: b.0,
            y: b.1,
            width: b.2,
            height: b.3,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Geometry {
    area: Bounds,
    outer: Bounds,
    border: i32,
    floating: bool,
    maximized: bool,
}
impl Geometry {
    fn encode(s: Slot) -> Result<Self, String> {
        Ok(Self {
            area: s.work_area().into(),
            outer: s.outer_rect().ok_or("unrepresentable slot")?.into(),
            border: s.border,
            floating: s.floating,
            maximized: s.maximized,
        })
    }
    fn decode(self, id: u64) -> Result<Slot, String> {
        let mut slot = Slot::new(
            WindowId(id),
            self.area.into(),
            self.outer.into(),
            self.border,
            self.floating,
        )
        .ok_or("invalid slot")?;
        slot.maximized = self.maximized;
        Ok(slot)
    }
}

#[derive(Serialize, Deserialize)]
pub struct Message(Body);

/// The app, the title, and whether the window wants to open maximized.
type Metadata = (Option<String>, Option<String>, bool);

#[derive(Clone, Serialize, Deserialize)]
enum Body {
    Window {
        metadata: Option<Metadata>,
        open: bool,
        id: u64,
        parent: Option<u64>,
        min: (i32, i32),
        max: (i32, i32),
        size: (i32, i32),
        focusable: bool,
    },
    Close(u64),
    Output {
        connect: bool,
        id: u64,
        area: Bounds,
        usable: Option<Bounds>,
    },
    Disconnect(u64),
    Focus(u64),
    Reveal(u64),
    Maximize(u64, bool),
    Minimize(u64),
    Workspace(u64, u32),
    Binding(u64),
    Saved,
    Begin {
        id: u64,
        sample: Geometry,
        moving: bool,
        resize: Option<[bool; 4]>,
        grip: (i32, i32),
    },
    Drag(u64, (i32, i32)),
    End(u64),
}

impl Message {
    pub fn encode(event: Input) -> Result<Self, String> {
        let window = |w: Window, open, metadata| Body::Window {
            metadata,
            open,
            id: w.id.0,
            parent: w.parent.map(|p| p.0),
            min: (w.hints.min_width, w.hints.min_height),
            max: (w.hints.max_width, w.hints.max_height),
            size: (w.hints.width, w.hints.height),
            focusable: w.focusable,
        };
        Ok(Self(match event {
            Input::Open(w, info, maximized) => {
                window(w, true, Some((info.app_id, info.title, maximized)))
            }
            Input::Change(change) => match change {
                Change::Open(w) => window(w, true, None),
                Change::Update(w) => window(w, false, None),
                Change::Close(id) => Body::Close(id.0),
                Change::Connect(o) | Change::Output(o) => Body::Output {
                    connect: matches!(change, Change::Connect(_)),
                    id: o.id.0,
                    area: o.area.into(),
                    usable: o.usable.map(Into::into),
                },
                Change::Disconnect(id) => Body::Disconnect(id.0),
            },
            Input::Focus(id) => Body::Focus(id.0),
            Input::Reveal(id) => Body::Reveal(id.0),
            Input::Maximize(id, on) => Body::Maximize(id.0, on),
            Input::Minimize(id) => Body::Minimize(id.0),
            Input::Workspace(output, number) => Body::Workspace(output.0, number),
            Input::Binding(index) => Body::Binding(index),
            Input::Saved => Body::Saved,
            Input::BeginDrag {
                sample,
                moving,
                kind,
                grip,
            } => Body::Begin {
                id: sample.id.0,
                sample: Geometry::encode(sample)?,
                moving,
                grip,
                resize: match kind {
                    DragKind::Move => None,
                    DragKind::Resize(e) => Some([e.left, e.right, e.top, e.bottom]),
                },
            },
            Input::Drag { id, delta } => Body::Drag(id.0, delta),
            Input::EndDrag(id) => Body::End(id.0),
        }))
    }
    pub fn decode(&self) -> Result<Input, String> {
        Ok(match self.0.clone() {
            Body::Window {
                metadata,
                open,
                id,
                parent,
                min,
                max,
                size,
                focusable,
            } => {
                let w = Window {
                    id: WindowId(id),
                    parent: parent.map(WindowId),
                    hints: SizeHints {
                        min_width: min.0,
                        min_height: min.1,
                        max_width: max.0,
                        max_height: max.1,
                        width: size.0,
                        height: size.1,
                    },
                    focusable,
                };
                if let Some((app_id, title, maximized)) = metadata {
                    return Ok(Input::Open(
                        w,
                        Box::new(crate::config::WindowInfo {
                            app_id,
                            title,
                            parent: w.parent,
                        }),
                        maximized,
                    ));
                }
                Input::Change(if open {
                    Change::Open(w)
                } else {
                    Change::Update(w)
                })
            }
            Body::Close(id) => Input::Change(Change::Close(WindowId(id))),
            Body::Output {
                connect,
                id,
                area,
                usable,
            } => {
                let o = Output {
                    id: OutputId(id),
                    area: area.into(),
                    usable: usable.map(Into::into),
                };
                Input::Change(if connect {
                    Change::Connect(o)
                } else {
                    Change::Output(o)
                })
            }
            Body::Disconnect(id) => Input::Change(Change::Disconnect(OutputId(id))),
            Body::Focus(id) => Input::Focus(WindowId(id)),
            Body::Reveal(id) => Input::Reveal(WindowId(id)),
            Body::Maximize(id, on) => Input::Maximize(WindowId(id), on),
            Body::Minimize(id) => Input::Minimize(WindowId(id)),
            Body::Workspace(output, number) => Input::Workspace(OutputId(output), number),
            Body::Binding(index) => Input::Binding(index),
            Body::Saved => Input::Saved,
            Body::Begin {
                id,
                sample,
                moving,
                resize,
                grip,
            } => Input::BeginDrag {
                sample: sample.decode(id)?,
                moving,
                grip,
                kind: resize.map_or(DragKind::Move, |[left, right, top, bottom]| {
                    DragKind::Resize(Edges {
                        left,
                        right,
                        top,
                        bottom,
                    })
                }),
            },
            Body::Drag(id, delta) => Input::Drag {
                id: WindowId(id),
                delta,
            },
            Body::End(id) => Input::EndDrag(WindowId(id)),
        })
    }
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
enum Place {
    Hidden,
    Minimized,
    On(u64, Geometry),
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Snapshot {
    targets: Vec<(u64, Place)>,
    stack: Vec<u64>,
    active: Option<u64>,
    focus: Option<u64>,
    pub drag: Option<u64>,
    /// Output, number, name, and whether it is shown.
    workspaces: Vec<(u64, u32, String, bool)>,
}
impl Snapshot {
    pub fn focus(&self) -> Option<WindowId> {
        self.focus.map(WindowId)
    }
    pub fn encode(d: &Decisions, drag: Option<WindowId>) -> Result<Self, String> {
        let mut targets = Vec::with_capacity(d.targets().len());
        for &t in d.targets() {
            targets.push((
                t.id().0,
                match t {
                    Target::Hidden(_) => Place::Hidden,
                    Target::Minimized(_) => Place::Minimized,
                    Target::Placed(o, s) => Place::On(o.0, Geometry::encode(s)?),
                },
            ));
        }
        Ok(Self {
            targets,
            stack: d.stack().iter().map(|id| id.0).collect(),
            active: d.active().map(|o| o.0),
            focus: d.focus().map(|w| w.0),
            drag: drag.map(|w| w.0),
            workspaces: d
                .workspaces()
                .iter()
                .map(|w| (w.output.0, w.number, w.name.clone(), w.shown))
                .collect(),
        })
    }

    pub fn publish(self, inventory: &mut Inventory) -> Result<(), String> {
        let n = inventory.live().windows().len();
        if self.targets.len() != n
            || self.stack.len() != n
            || self.drag.is_some() && self.drag != self.focus
        {
            return Err("incomplete or inconsistent worker decision".into());
        }
        let mut targets = Vec::with_capacity(n);
        for (id, place) in self.targets {
            targets.push(match place {
                Place::Hidden => Target::Hidden(WindowId(id)),
                Place::Minimized => Target::Minimized(WindowId(id)),
                Place::On(o, s) => Target::Placed(OutputId(o), s.decode(id)?),
            });
        }
        let stack: Vec<_> = self.stack.into_iter().map(WindowId).collect();
        let workspaces = self.workspaces.into_iter();
        let workspaces: Vec<_> = workspaces
            .map(|(output, number, name, shown)| Workspace {
                output: OutputId(output),
                number,
                name,
                shown,
            })
            .collect();
        inventory
            .publish(
                &targets,
                Some(&stack),
                self.active.map(OutputId),
                self.focus.map(WindowId),
                &workspaces,
            )
            .map_err(|e| format!("invalid worker decision: {e:?}"))?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn malformed_full_replies_leave_the_accepted_scene_untouched() {
        let mut inventory = Inventory::default();
        let area = Rect {
            x: 0,
            y: 0,
            width: 800,
            height: 600,
        };
        let output = OutputId(1);
        let id = WindowId(1);
        inventory
            .apply(Change::Connect(Output {
                id: output,
                area,
                usable: Some(area),
            }))
            .unwrap();
        inventory.apply(Change::Open(Window::new(id))).unwrap();
        let slot = Slot::new(id, area, area, 2, false).unwrap();
        let accepted = inventory
            .publish(
                &[Target::Placed(output, slot)],
                Some(&[id]),
                Some(output),
                Some(id),
                &[Workspace {
                    output,
                    number: 1,
                    name: String::new(),
                    shown: true,
                }],
            )
            .unwrap()
            .clone();
        for fault in 0..11 {
            let mut bad = Snapshot::encode(&accepted, None).unwrap();
            let Place::On(_, slot) = &mut bad.targets[0].1 else {
                panic!("hidden window");
            };
            match fault {
                0 => bad.focus = Some(2),
                1 => bad.stack[0] = 2,
                2 => bad.targets.clear(),
                3 => slot.border = i32::MAX,
                4 => slot.area.0 = 1,
                5 => bad.drag = Some(2),
                6 => bad.workspaces[0].0 = 2,
                7 => bad.workspaces[0].1 = 0,
                8 => bad.workspaces.push(bad.workspaces[0].clone()),
                // Wayland text cannot carry this one.
                9 => bad.workspaces[0].2 = "a\0".into(),
                _ => bad.workspaces[0].2 = "a".repeat(Workspace::NAME + 1),
            }
            assert!(bad.publish(&mut inventory).is_err());
            assert_eq!(inventory.decisions(), &accepted);
        }
    }
}
