//! One cursor image, drawn last. A window leaves named shapes to its outer
//! compositor, and only surfaces supplied by clients are composited there.
use super::{
    Host, Result,
    outputs::Scale,
    render::{Bounds, Regions, draw_client},
};
use smithay::{
    backend::{
        allocator::Fourcc,
        renderer::{
            ImportAll, ImportMem, Renderer,
            element::{
                Kind,
                memory::{MemoryRenderBuffer, MemoryRenderBufferRenderElement},
                surface::{WaylandSurfaceRenderElement, render_elements_from_surface_tree},
            },
            utils::{draw_render_elements, with_renderer_surface_state},
        },
    },
    delegate_cursor_shape,
    desktop::utils::bbox_from_surface_tree,
    input::pointer::{CursorIcon, CursorImageStatus as Image, CursorImageSurfaceData},
    reexports::{
        wayland_server::{Resource, protocol::wl_surface::WlSurface},
        winit::window::Window,
    },
    utils::{Logical, Physical, Point, Rectangle, Size, Transform},
    wayland::{
        compositor::{SurfaceAttributes, SurfaceData, get_parent, get_role, with_states},
        tablet_manager::TabletSeatHandler,
    },
};
use std::collections::HashMap;
use wadi::desktop::OutputId;
use xcursor::{CursorTheme, parser::parse_xcursor};

// Used when no theme provides a shape. X is the outline, o the fill.
const ARROW: [&str; 16] = [
    "X          ",
    "XX         ",
    "XoX        ",
    "XooX       ",
    "XoooX      ",
    "XooooX     ",
    "XoooooX    ",
    "XooooooX   ",
    "XoooooooX  ",
    "XooooooooX ",
    "XoooooXXXXX",
    "XooXooX    ",
    "XoX XooX   ",
    "XX  XooX   ",
    "X    XooX  ",
    "      XX   ",
];

struct Sprite {
    buffer: MemoryRenderBuffer,
    source: Size<i32, Logical>,
    size: Size<i32, Physical>,
    hotspot: Point<i32, Physical>,
}

impl Sprite {
    // Enlarge by whole steps when a theme lacks the size of a scaled output.
    fn new(pixels: &[u8], (w, h): (i32, i32), hotspot: (i32, i32), factor: i32) -> Self {
        Self {
            buffer: MemoryRenderBuffer::from_slice(
                pixels,
                Fourcc::Argb8888,
                (w, h),
                1,
                Transform::Normal,
                None,
            ),
            source: (w, h).into(),
            size: (w * factor, h * factor).into(),
            hotspot: (hotspot.0 * factor, hotspot.1 * factor).into(),
        }
    }

    fn fallback(factor: i32) -> Self {
        let pixels: Vec<u8> = ARROW
            .iter()
            .flat_map(|row| row.bytes())
            .flat_map(|dot| match dot {
                b'X' => [0, 0, 0, 255],
                b'o' => [255; 4],
                _ => [0; 4],
            })
            .collect();
        let size = (ARROW[0].len() as i32, ARROW.len() as i32);
        Self::new(&pixels, size, (0, 0), factor)
    }

    fn themed(theme: &CursorTheme, icon: CursorIcon, wanted: u32) -> Option<Self> {
        let path = std::iter::once(icon.name())
            .chain(icon.alt_names().iter().copied())
            .chain(["default", "left_ptr"])
            .find_map(|name| theme.load_icon(name))?;
        // Only the first frame. An animated shape would need a timer.
        let image = parse_xcursor(&std::fs::read(path).ok()?)?
            .into_iter()
            .min_by_key(|image| image.size.abs_diff(wanted))?;
        let factor = (wanted / image.size.max(1)).clamp(1, 8);
        Some(Self::new(
            &image.pixels_rgba,
            (image.width as i32, image.height as i32),
            (image.xhot as i32, image.yhot as i32),
            factor as i32,
        ))
    }
}

/// The cursor as submitted on one head, in the shared pixel space.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) struct Shot {
    pub head: OutputId,
    pub rect: Bounds,
    origin: Point<i32, Physical>,
    scale: Scale,
    // Distinguishes images and commits that keep the same geometry.
    version: u64,
    /// What is dragged, and not the cursor above it.
    pub icon: bool,
}

/// The picture that an app shows for what it drags.
struct Icon {
    surface: WlSurface,
    /// From the pointer to its corner.
    offset: Point<i32, Logical>,
}

/// All that one head shows. A drag adds its picture to the cursor.
pub(super) fn on_head(shots: &[Shot], id: OutputId) -> impl Iterator<Item = &Shot> {
    shots.iter().filter(move |s| s.head == id)
}

pub(super) struct Cursor {
    pub image: Image,
    icon: Option<Icon>,
    version: u64,
    /// This host owns the pointer position and draws every shape.
    pub own: bool,
    /// Something visible may have changed since the last submission.
    pub changed: bool,
    pub presented: Vec<Shot>,
    theme: Option<CursorTheme>,
    size: u32,
    sprites: HashMap<(CursorIcon, Scale), Sprite>,
    // What the outer window was last told. None means hidden.
    outer: Option<CursorIcon>,
}

impl Cursor {
    pub fn new(own: bool) -> Self {
        Self {
            image: Image::default_named(),
            icon: None,
            version: 0,
            own,
            changed: false,
            presented: Vec::new(),
            theme: None,
            size: std::env::var("XCURSOR_SIZE")
                .ok()
                .and_then(|s| s.parse().ok())
                .filter(|s| (8..=256).contains(s))
                .unwrap_or(24),
            sprites: HashMap::new(),
            outer: Some(CursorIcon::Default),
        }
    }

    /// For programs, so that their own cursors match. Without it, X11 apps
    /// derive a size from the height of the display.
    pub fn size(&self) -> u32 {
        self.size
    }

    /// Whether moving the pointer changes composited pixels.
    pub fn drawn(&self) -> bool {
        self.icon.as_ref().is_some_and(|i| has_buffer(&i.surface)) || self.shape_drawn()
    }

    fn shape_drawn(&self) -> bool {
        match self.image {
            Image::Hidden => false,
            Image::Named(_) => self.own,
            // Clients may also hide the cursor with an empty surface.
            Image::Surface(ref surface) => has_buffer(surface),
        }
    }

    /// Every surface that belongs to this shot.
    pub fn surface_of(&self, shot: &Shot) -> Option<&WlSurface> {
        if shot.icon {
            self.icon.as_ref().map(|i| &i.surface)
        } else {
            self.surface()
        }
    }

    pub fn surface(&self) -> Option<&WlSurface> {
        match &self.image {
            Image::Surface(surface) if surface.is_alive() => Some(surface),
            _ => None,
        }
    }

    fn sprite(&mut self, icon: CursorIcon, scale: Scale) -> &Sprite {
        let wanted = scale.pixels(self.size as i32).max(1) as u32;
        let theme = &mut self.theme;
        self.sprites.entry((icon, scale)).or_insert_with(|| {
            let theme = theme.get_or_insert_with(|| {
                CursorTheme::load(&std::env::var("XCURSOR_THEME").unwrap_or("default".into()))
            });
            Sprite::themed(theme, icon, wanted)
                .unwrap_or_else(|| Sprite::fallback(((wanted as i32 + 12) / 24).max(1)))
        })
    }

    /// Winit keeps the last request, so repeat none of them.
    pub fn sync_window(&mut self, window: &Window) {
        let wanted = match self.image {
            Image::Named(icon) if !self.own => Some(icon),
            _ => None,
        };
        if wanted == self.outer {
            return;
        }
        if let Some(icon) = wanted {
            window.set_cursor(icon);
        }
        window.set_cursor_visible(wanted.is_some());
        self.outer = wanted;
    }

    pub fn damage(&self, shots: &[Shot], regions: &mut Regions) {
        if self.presented != shots {
            for shot in self.presented.iter().chain(shots) {
                regions.add(shot.rect);
            }
        }
    }

    /// Images were loaded when the shots were computed.
    pub fn elements<R>(
        &self,
        renderer: &mut R,
        shot: &Shot,
        offset: Point<i32, Physical>,
    ) -> Result<Elements<R>>
    where
        R: Renderer + ImportAll + ImportMem,
        R::TextureId: Send + Clone + 'static,
        R::Error: 'static,
    {
        let origin = shot.origin - offset;
        if let Some(surface) = self.surface_of(shot) {
            return Ok(Elements::Client(
                render_elements_from_surface_tree(
                    renderer,
                    surface,
                    origin,
                    shot.scale.factor(),
                    1.,
                    Kind::Cursor,
                ),
                shot.scale.factor(),
            ));
        }
        Ok(match &self.image {
            Image::Named(icon) if !shot.icon => match self.sprites.get(&(*icon, shot.scale)) {
                Some(sprite) => {
                    Elements::Theme(vec![MemoryRenderBufferRenderElement::from_buffer(
                        renderer,
                        origin.to_f64(),
                        &sprite.buffer,
                        None,
                        Some(Rectangle::from_size(sprite.source.to_f64())),
                        // Drawn at scale 1, where logical units are pixels.
                        Some(sprite.size.to_logical(1)),
                        Kind::Cursor,
                    )?])
                }
                None => Elements::Theme(Vec::new()),
            },
            _ => Elements::Theme(Vec::new()),
        })
    }
}

pub(super) enum Elements<R: Renderer> {
    Theme(Vec<MemoryRenderBufferRenderElement<R>>),
    Client(Vec<WaylandSurfaceRenderElement<R>>, f64),
}

impl<R> Elements<R>
where
    R: Renderer + ImportAll + ImportMem,
    R::TextureId: Clone + 'static,
    R::Error: 'static,
{
    pub fn draw(&self, frame: &mut R::Frame<'_, '_>, clips: &[Bounds]) -> Result<()> {
        match self {
            Self::Theme(list) => {
                draw_render_elements(frame, 1., list, clips)?;
            }
            Self::Client(list, scale) => draw_client(frame, *scale, list, clips),
        }
        Ok(())
    }
}

fn has_buffer(surface: &WlSurface) -> bool {
    with_renderer_surface_state(surface, |state| state.buffer().is_some()).unwrap_or(false)
}

/// The pixels of a surface with its subsurfaces.
fn covered(surface: &WlSurface, origin: Point<i32, Physical>, scale: Scale) -> Bounds {
    let mut area = bbox_from_surface_tree(surface, (0, 0))
        .to_f64()
        .to_physical(scale.factor())
        .to_i32_up::<i32>();
    area.loc += origin;
    area
}

/// How far this commit moves the picture.
fn offset(states: &SurfaceData) -> Option<Point<i32, Logical>> {
    let mut cache = states.cached_state.get::<SurfaceAttributes>();
    cache.current().buffer_delta.take()
}
fn taken_offset(surface: &WlSurface) -> Option<Point<i32, Logical>> {
    with_states(surface, offset)
}

impl Host {
    pub(super) fn set_icon(&mut self, surface: Option<WlSurface>) {
        if let Some(old) = self.cursor.icon.take() {
            self.outputs.membership(&old.surface, None);
            self.cursor.changed = true;
        }
        self.cursor.icon = surface.map(|surface| Icon {
            surface,
            offset: Default::default(),
        });
        self.cursor.version += 1;
        self.cursor.changed |= self.cursor.drawn();
    }

    pub(super) fn set_cursor(&mut self, image: Image) {
        // Reusing a surface can still move its hotspot.
        if image == self.cursor.image && !matches!(image, Image::Surface(_)) {
            return;
        }
        if self.cursor.image != image
            && let Some(old) = self.cursor.surface()
        {
            self.outputs.membership(old, None);
        }
        let before = self.cursor.drawn();
        self.cursor.image = image;
        self.cursor.version += 1;
        self.cursor.changed |= before || self.cursor.drawn();
    }

    /// Report whether this commit belongs to a cursor and nothing else.
    pub(super) fn cursor_commit(&mut self, surface: &WlSurface) -> bool {
        // An attach offset moves the image under a fixed pointer position.
        let role = with_states(surface, |states| {
            let Some(role) = states.data_map.get::<CursorImageSurfaceData>() else {
                return false;
            };
            if let Some(delta) = offset(states)
                && let Ok(mut role) = role.lock()
            {
                role.hotspot -= delta;
            }
            true
        });
        let mut root = surface.clone();
        while let Some(parent) = get_parent(&root) {
            root = parent;
        }
        if let Some(icon) = self.cursor.icon.as_mut().filter(|i| i.surface == root) {
            if *surface == root {
                icon.offset += taken_offset(surface).unwrap_or_default();
            }
        } else if self.cursor.surface() != Some(&root) {
            return role || get_role(surface) == Some(super::clipboard::ICON_ROLE);
        }
        self.cursor.version += 1;
        self.cursor.changed = true;
        true
    }

    pub(super) fn retire_cursor(&mut self, surface: &WlSurface) {
        if matches!(&self.cursor.image, Image::Surface(s) if s == surface) {
            self.set_cursor(Image::default_named());
        }
        // The drag goes on without its picture.
        if (self.cursor.icon.as_ref()).is_some_and(|i| i.surface == *surface) {
            self.set_icon(None);
        }
    }

    /// An image can cross onto a neighbour, so consider every head.
    pub(super) fn cursor_shots(&mut self) -> Vec<Shot> {
        let mut shots = Vec::new();
        // Until the lock is confirmed every pixel must be black.
        if self.screen.as_ref().is_some_and(|s| s.unconfirmed()) {
            return shots;
        }
        let Some(at) = self.pointer.at().filter(|_| self.cursor.drawn()) else {
            return shots;
        };
        self.icon_shots(at, &mut shots);
        if !self.cursor.shape_drawn() {
            return shots;
        }
        let client = self.cursor.surface().cloned();
        let hotspot = client.as_ref().map(|surface| {
            with_states(surface, |states| {
                states
                    .data_map
                    .get::<CursorImageSurfaceData>()
                    .and_then(|role| role.lock().ok().map(|role| role.hotspot))
                    .unwrap_or_default()
            })
        });
        for head in &self.outputs.heads {
            let projection = head.projection;
            let tip = projection.pixel(at);
            // Skip far heads before loading a shape at their scale. Themes
            // draw within a few nominal sizes of the hotspot.
            let near = projection.scale.pixels(self.cursor.size as i32 * 4);
            let mut reach = projection.pixels;
            reach.loc -= (near, near).into();
            reach.size += (2 * near, 2 * near).into();
            if client.is_none() && !reach.contains(tip) {
                continue;
            }
            let (origin, area) = match (&self.cursor.image, &client, hotspot) {
                (Image::Named(icon), ..) => {
                    let icon = *icon;
                    let sprite = self.cursor.sprite(icon, projection.scale);
                    let origin = tip - sprite.hotspot;
                    (origin, Bounds::new(origin, sprite.size))
                }
                (_, Some(surface), Some(hotspot)) => {
                    let origin = tip - hotspot.to_physical_precise_round(projection.scale.factor());
                    (origin, covered(surface, origin, projection.scale))
                }
                _ => break,
            };
            if let Some(rect) = area
                .intersection(projection.pixels)
                .filter(|r| !r.is_empty())
            {
                shots.push(Shot {
                    head: head.id,
                    rect,
                    origin,
                    scale: projection.scale,
                    version: self.cursor.version,
                    icon: false,
                });
            }
        }
        if let Some(surface) = &client {
            self.outputs.membership(surface, self.head_at(at));
        }
        shots
    }

    fn head_at(&self, at: Point<f64, Logical>) -> Option<OutputId> {
        let mut heads = self.outputs.heads.iter();
        let head = heads.find(|h| h.projection.bounds().to_f64().contains(at));
        head.map(|h| h.id)
    }

    fn icon_shots(&self, at: Point<f64, Logical>, shots: &mut Vec<Shot>) {
        let Some(Icon { surface, offset }) = &self.cursor.icon else {
            return;
        };
        for head in &self.outputs.heads {
            let projection = head.projection;
            let scale = projection.scale;
            let shift: Point<i32, Physical> = offset.to_physical_precise_round(scale.factor());
            let origin = projection.pixel(at) + shift;
            let area = covered(surface, origin, scale).intersection(projection.pixels);
            if let Some(rect) = area.filter(|r| !r.is_empty()) {
                shots.push(Shot {
                    head: head.id,
                    rect,
                    origin,
                    scale,
                    version: self.cursor.version,
                    icon: true,
                });
            }
        }
        self.outputs.membership(surface, self.head_at(at));
    }
}

// Required by cursor-shape. No tablet global exists, so no tool can bind.
impl TabletSeatHandler for Host {}
delegate_cursor_shape!(Host);

#[cfg(test)]
mod tests {
    use super::*;

    fn cursor() -> Cursor {
        Cursor {
            // Never read the developer's installed theme.
            theme: Some(CursorTheme::load("wadi-no-such-theme")),
            size: 24,
            ..Cursor::new(true)
        }
    }

    #[test]
    fn fallback_covers_every_scale_and_keeps_its_tip() {
        let mut cursor = cursor();
        for scale in 1..=3 {
            let sprite = Sprite::fallback(scale);
            assert_eq!(sprite.size, (11 * scale, 16 * scale).into());
            assert_eq!(sprite.hotspot, (0, 0).into());
            let _ = cursor.sprite(CursorIcon::Text, Scale::whole(scale));
        }
        assert_eq!(cursor.sprites.len(), 3);
        assert!(ARROW.iter().all(|row| row.len() == ARROW[0].len()));
    }

    #[test]
    fn only_visible_changes_are_damaged() {
        let mut cursor = cursor();
        let shot = |x, version| Shot {
            head: OutputId(1),
            rect: Bounds::new((x, 0).into(), (10, 10).into()),
            origin: (x, 0).into(),
            scale: Scale::ONE,
            version,
            icon: false,
        };
        let damage = |cursor: &Cursor, shots: &[Shot]| {
            let mut regions = Regions::default();
            cursor.damage(shots, &mut regions);
            regions.rects().len()
        };
        assert_eq!(damage(&cursor, &[]), 0);
        cursor.presented = vec![shot(0, 1)];
        assert_eq!(damage(&cursor, &[shot(0, 1)]), 0);
        assert_eq!(damage(&cursor, &[shot(0, 2)]), 1);
        assert_eq!(damage(&cursor, &[shot(500, 1)]), 2);
        assert_eq!(damage(&cursor, &[]), 1);
        assert!(cursor.drawn());
        cursor.image = Image::Hidden;
        assert!(!cursor.drawn());
        cursor.image = Image::default_named();
        cursor.own = false;
        assert!(!cursor.drawn(), "the outer window draws named shapes");
    }
}
