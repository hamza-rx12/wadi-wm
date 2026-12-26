//! Optional drawing that needs a GPU. Nothing here is compiled or run until a
//! window asks for an effect.
#[cfg(feature = "direct")]
use smithay::backend::renderer::pixman::PixmanRenderer;
use smithay::{
    backend::allocator::Fourcc,
    backend::renderer::{
        Bind, Color32F, Frame, ImportAll, Offscreen, Renderer, Texture,
        element::{
            Element,
            surface::{WaylandSurfaceRenderElement, WaylandSurfaceTexture},
        },
        gles::{
            GlesError, GlesFrame, GlesPixelProgram, GlesRenderer, GlesTexProgram, GlesTexture,
            Uniform, UniformName, UniformType,
        },
    },
    utils::{Physical, Rectangle, Size, Transform},
};

type Bounds = Rectangle<i32, Physical>;

/// A rectangle with round corners, in pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Shape {
    pub rect: Bounds,
    pub radius: i32,
}

impl Shape {
    /// The radius is reduced until the corners fit.
    pub fn new(rect: Bounds, radius: i32) -> Self {
        let most = rect.size.w.min(rect.size.h) / 2;
        Self {
            rect,
            radius: radius.min(most).max(0),
        }
    }

    pub fn inset(self, by: i32) -> Self {
        let mut rect = self.rect;
        rect.loc += (by, by).into();
        rect.size.w = (rect.size.w - 2 * by).max(0);
        rect.size.h = (rect.size.h - 2 * by).max(0);
        Self::new(rect, self.radius - by)
    }

    /// Split disjoint areas into those in a corner square, which need a
    /// shader, and the rest, which is drawn as if the corners were square.
    pub fn split(self, areas: &[Bounds]) -> (Vec<Bounds>, Vec<Bounds>) {
        let (r, rect) = (self.radius, self.rect);
        if r == 0 {
            return (Vec::new(), areas.to_vec());
        }
        let far = rect.loc + rect.size;
        let squares = [
            (rect.loc.x, rect.loc.y),
            (far.x - r, rect.loc.y),
            (rect.loc.x, far.y - r),
            (far.x - r, far.y - r),
        ]
        .map(|at| Bounds::new(at.into(), (r, r).into()));
        let corners = areas
            .iter()
            .flat_map(|a| squares.iter().filter_map(|s| a.intersection(*s)))
            .filter(|r| !r.is_empty())
            .collect();
        let rest = Bounds::subtract_rects_many(areas.iter().copied(), squares);
        (corners, rest)
    }
}

/// How a frame lies in its buffer. Shaders see buffer pixels.
#[derive(Clone, Copy, Debug)]
pub struct View {
    /// The frame before its transform.
    pub size: Size<i32, Physical>,
    /// The transform given to the renderer.
    pub transform: Transform,
}

impl View {
    /// The center and half the size of a rectangle, in buffer pixels. This
    /// repeats the projection of Smithay 0.7.1's GLES frames.
    fn locate(self, rect: Bounds) -> [f32; 4] {
        let buffer = self.transform.transform_size(self.size);
        let turn = self.transform.matrix();
        let place = |x: i32, y: i32| {
            let x = 2. * x as f32 / self.size.w as f32 - 1.;
            let y = 1. - 2. * y as f32 / self.size.h as f32;
            (
                (turn[0][0] * x + turn[1][0] * y + 1.) / 2. * buffer.w as f32,
                (1. - turn[0][1] * x - turn[1][1] * y) / 2. * buffer.h as f32,
            )
        };
        let (a, b) = (
            place(rect.loc.x, rect.loc.y),
            place(rect.loc.x + rect.size.w, rect.loc.y + rect.size.h),
        );
        [
            (a.0 + b.0) / 2.,
            (a.1 + b.1) / 2.,
            (a.0 - b.0).abs() / 2.,
            (a.1 - b.1).abs() / 2.,
        ]
    }
}

// How much of a pixel lies inside the shape. The distance to its edge is exact
// for circles, so one sample gives smooth corners.
macro_rules! inside {
    () => {
        "
uniform vec4 shape;
uniform float radius;
float edge(vec4 shape, float radius) {
    vec2 q = abs(gl_FragCoord.xy - shape.xy) - shape.zw + radius;
    return length(max(q, 0.0)) + min(max(q.x, q.y), 0.0) - radius;
}
float inside() {
    return clamp(0.5 - edge(shape, radius), 0.0, 1.0);
}
"
    };
}

// Pixel positions need more than the ten bits that mediump promises.
macro_rules! precise {
    () => {
        "
#ifdef GL_FRAGMENT_PRECISION_HIGH
precision highp float;
#else
precision mediump float;
#endif
"
    };
}

const FILL: &str = concat!(
    precise!(),
    inside!(),
    "
uniform float alpha;
uniform vec4 color;
uniform vec4 hole;
uniform float hole_radius;
uniform float hole_opacity;
uniform float soft;
void main() {
    // A soft edge fades over its width on both sides.
    float cover = soft > 0.0
        ? 1.0 - smoothstep(-soft, soft, edge(shape, radius)) : inside();
    // An image with this opacity comes on top. Together they must cover a pixel
    // on the hole's edge as if each one took its own part of it.
    float image = clamp(0.5 - edge(hole, hole_radius), 0.0, 1.0);
    float border = (1.0 - image) / max(1.0 - image * hole_opacity, 0.001);
    gl_FragColor = color * cover * border * alpha;
}
"
);

macro_rules! texture {
    () => {
        concat!(
            "#version 100
//_DEFINES_
#if defined(EXTERNAL)
#extension GL_OES_EGL_image_external : require
#endif
",
            precise!(),
            "
#if defined(EXTERNAL)
uniform samplerExternalOES tex;
#else
uniform sampler2D tex;
#endif
#if defined(DEBUG_FLAGS)
uniform float tint;
#endif
uniform float alpha;
varying vec2 v_coords;
"
        )
    };
}

const IMAGE: &str = concat!(
    texture!(),
    inside!(),
    "
void main() {
    vec4 color = texture2D(tex, v_coords);
#if defined(NO_ALPHA)
    color.a = 1.0;
#endif
    gl_FragColor = color * inside() * alpha;
}
"
);

// A target texture repeats at its edges, so samples have to stay inside.
macro_rules! sample {
    () => {
        "
uniform vec2 texel;
vec4 sample_at(vec2 offset) {
    return texture2D(tex, clamp(v_coords + offset * texel, 0.5 * texel, 1.0 - 0.5 * texel));
}
"
    };
}

// The filter averages two by two pixels, so four samples cover four by four.
const SHRINK: &str = concat!(
    texture!(),
    sample!(),
    "
void main() {
    vec4 sum = sample_at(vec2(-1.0, -1.0)) + sample_at(vec2(1.0, -1.0))
        + sample_at(vec2(-1.0, 1.0)) + sample_at(vec2(1.0, 1.0));
    gl_FragColor = vec4(sum.rgb / 4.0, 1.0);
}
"
);

// One direction of a Gaussian blur. Its reach is 2.5 standard deviations.
const SPREAD: &str = concat!(
    texture!(),
    sample!(),
    "
uniform vec2 along;
uniform float reach;
void main() {
    vec3 sum = sample_at(vec2(0.0)).rgb;
    float total = 1.0;
    for (int i = 1; i <= 64; i++) {
        float at = float(i);
        if (at > reach) break;
        float part = 2.5 * at / reach;
        float weight = exp(-0.5 * part * part);
        sum += weight * (sample_at(at * along).rgb + sample_at(-at * along).rgb);
        total += 2.0 * weight;
    }
    gl_FragColor = vec4(sum / total, 1.0);
}
"
);

// The picture on the screen, inside a shape.
const SHOW: &str = concat!(
    texture!(),
    sample!(),
    inside!(),
    "
void main() {
    gl_FragColor = vec4(sample_at(vec2(0.0)).rgb, 1.0) * inside();
}
"
);

/// A blurred picture at a quarter of its size.
pub struct Blurred {
    texture: GlesTexture,
    shader: GlesTexProgram,
}

#[derive(Clone)]
struct BlurShaders {
    shrink: GlesTexProgram,
    spread: GlesTexProgram,
    show: GlesTexProgram,
}

type Failure = Box<dyn std::error::Error>;

#[derive(Clone)]
pub struct Shaders {
    fill: GlesPixelProgram,
    image: GlesTexProgram,
}

/// What drawing with shaders needs in one frame.
pub struct Brush {
    pub shaders: Shaders,
    pub view: View,
}

type Part<'a, R> = (&'a WaylandSurfaceRenderElement<R>, Bounds, Vec<Bounds>);

/// The part of an opaque region that is certainly covered. At a fractional scale
/// Smithay 0.7.1 can round its end one pixel too far, which would leave a line
/// undrawn below. The edges of the surface itself are exact.
fn covered(region: Bounds, surface: Bounds) -> Bounds {
    let (near, far) = (region.loc, region.loc + region.size);
    let end = surface.loc + surface.size;
    let start = |at: i32, edge: i32| if at > edge { at + 1 } else { at };
    let stop = |at: i32, edge: i32| if at < edge { at - 1 } else { at };
    let (x, y) = (start(near.x, surface.loc.x), start(near.y, surface.loc.y));
    let (w, h) = (stop(far.x, end.x) - x, stop(far.y, end.y) - y);
    Bounds::new((x, y).into(), (w.max(0), h.max(0)).into())
}

/// Each surface of an app, its place and its visible parts, from the bottom up.
/// What an opaque surface hides is left out. It would shine through wherever the
/// surfaces are blended.
fn visible<'a, R: Renderer + ImportAll>(
    scale: f64,
    elements: &'a [WaylandSurfaceRenderElement<R>],
    areas: &[Bounds],
) -> Vec<Part<'a, R>> {
    let mut hidden: Vec<Bounds> = Vec::new();
    let mut draws = Vec::with_capacity(elements.len());
    // The first element is on top.
    for element in elements {
        let place = element.geometry(scale.into());
        let inside = areas.iter().filter_map(|a| a.intersection(place));
        let parts = Bounds::subtract_rects_many(inside, hidden.iter().copied());
        if !parts.is_empty() {
            draws.push((element, place, parts));
        }
        let opaque = element.opaque_regions(scale.into());
        hidden.extend(opaque.into_iter().map(|mut region| {
            region.loc += place.loc;
            covered(region, place)
        }));
    }
    draws.reverse();
    draws
}

/// Draw an app's surfaces as one transparent image. Where the app itself blends
/// two visible surfaces, both are faded.
pub fn faded<R>(
    frame: &mut R::Frame<'_, '_>,
    scale: f64,
    elements: &[WaylandSurfaceRenderElement<R>],
    areas: &[Bounds],
    alpha: f32,
) -> Result<(), R::Error>
where
    R: Renderer + ImportAll,
    R::TextureId: 'static,
{
    let mut result = Ok(());
    for (element, place, parts) in visible(scale, elements, areas) {
        result = result.and(draw(frame, element, place, parts, alpha));
    }
    result
}

fn draw<R>(
    frame: &mut R::Frame<'_, '_>,
    element: &WaylandSurfaceRenderElement<R>,
    place: Bounds,
    mut parts: Vec<Bounds>,
    alpha: f32,
) -> Result<(), R::Error>
where
    R: Renderer + ImportAll,
    R::TextureId: 'static,
{
    for part in &mut parts {
        part.loc -= place.loc;
    }
    let alpha = alpha * element.alpha();
    match element.texture() {
        // An opaque area would switch off blending.
        WaylandSurfaceTexture::Texture(texture) => frame.render_texture_from_to(
            texture,
            element.src(),
            place,
            &parts,
            &[],
            element.transform(),
            alpha,
        ),
        WaylandSurfaceTexture::SolidColor(color) => frame.draw_solid(place, &parts, *color * alpha),
    }
}

/// Draws a picture into the given target.
pub type Draw<'a, R> = &'a mut dyn FnMut(
    &mut R,
    &mut <R as smithay::backend::renderer::RendererSuper>::Framebuffer<'_>,
) -> Result<(), Failure>;

/// Drawing inside the corners of a [Shape]. A renderer without shaders
/// returns none, and the caller draws square corners.
pub trait Effects: Renderer {
    fn shaders(&mut self) -> Option<Shaders>;

    /// Whether [faded] gives the right picture.
    fn fades(&mut self) -> bool;

    /// Fill a shape around an image of some opacity that comes on top. Its edge
    /// can be soft for some pixels to both sides.
    fn fill(
        frame: &mut Self::Frame<'_, '_>,
        brush: &Brush,
        shape: Shape,
        soft: i32,
        hole: Option<(Shape, f32)>,
        color: Color32F,
        areas: &[Bounds],
    ) -> Result<(), Self::Error>;

    /// Blur what a function draws. The reach is in pixels.
    fn blur(
        &mut self,
        size: Size<i32, Physical>,
        reach: i32,
        draw: Draw<'_, Self>,
    ) -> Result<Option<Blurred>, Failure>;

    /// Draw a blurred picture at a place, inside a shape.
    fn backdrop(
        frame: &mut Self::Frame<'_, '_>,
        brush: &Brush,
        shape: Shape,
        image: &Blurred,
        place: Bounds,
        areas: &[Bounds],
    ) -> Result<(), Self::Error>;

    fn image(
        frame: &mut Self::Frame<'_, '_>,
        brush: &Brush,
        shape: Shape,
        scale: f64,
        elements: &[WaylandSurfaceRenderElement<Self>],
        areas: &[Bounds],
        alpha: f32,
    ) -> Result<(), Self::Error>
    where
        Self: ImportAll + Sized;
}

#[cfg(feature = "direct")]
fn unavailable() {
    static REPORTED: std::sync::Once = std::sync::Once::new();
    REPORTED.call_once(|| eprintln!("wadi: visual effects need a GPU, so none are drawn"));
}

#[cfg(feature = "direct")]
impl Effects for PixmanRenderer {
    fn shaders(&mut self) -> Option<Shaders> {
        unavailable();
        None
    }

    // Smithay 0.7.1 replaces the background with a darkened image if the
    // client's buffer has no alpha channel. It would also be slow.
    fn fades(&mut self) -> bool {
        unavailable();
        false
    }

    fn fill(
        _: &mut Self::Frame<'_, '_>,
        _: &Brush,
        _: Shape,
        _: i32,
        _: Option<(Shape, f32)>,
        _: Color32F,
        _: &[Bounds],
    ) -> Result<(), Self::Error> {
        Ok(())
    }

    fn blur(
        &mut self,
        _: Size<i32, Physical>,
        _: i32,
        _: Draw<'_, Self>,
    ) -> Result<Option<Blurred>, Failure> {
        unavailable();
        Ok(None)
    }

    fn backdrop(
        _: &mut Self::Frame<'_, '_>,
        _: &Brush,
        _: Shape,
        _: &Blurred,
        _: Bounds,
        _: &[Bounds],
    ) -> Result<(), Self::Error> {
        Ok(())
    }

    fn image(
        _: &mut Self::Frame<'_, '_>,
        _: &Brush,
        _: Shape,
        _: f64,
        _: &[WaylandSurfaceRenderElement<Self>],
        _: &[Bounds],
        _: f32,
    ) -> Result<(), Self::Error> {
        Ok(())
    }
}

/// Draw a whole texture into a new one with a shader.
fn pass(
    renderer: &mut GlesRenderer,
    source: &GlesTexture,
    size: Size<i32, Physical>,
    shader: &GlesTexProgram,
    mut settings: Vec<Uniform<'_>>,
) -> Result<GlesTexture, GlesError> {
    let from = source.size();
    settings.push(Uniform::new(
        "texel",
        (1. / from.w as f32, 1. / from.h as f32),
    ));
    let mut made = renderer.create_buffer(Fourcc::Abgr8888, (size.w, size.h).into())?;
    let mut target = renderer.bind(&mut made)?;
    let mut frame = renderer.render(&mut target, size, Transform::Normal)?;
    let all = Bounds::from_size(size);
    frame.render_texture_from_to(
        source,
        Rectangle::from_size(from.to_f64()),
        all,
        &[all],
        &[],
        Transform::Normal,
        1.,
        Some(shader),
        &settings,
    )?;
    let _ = frame.finish()?;
    drop(target);
    Ok(made)
}

fn blur_shaders(renderer: &mut GlesRenderer) -> Option<BlurShaders> {
    if let Some(made) = renderer
        .egl_context()
        .user_data()
        .get::<Option<BlurShaders>>()
    {
        return made.clone();
    }
    let [texel, along] = ["texel", "along"].map(|n| UniformName::new(n, UniformType::_2f));
    let reach = UniformName::new("reach", UniformType::_1f);
    let made = renderer
        .compile_custom_texture_shader(SHRINK, std::slice::from_ref(&texel))
        .and_then(|shrink| {
            let shape = UniformName::new("shape", UniformType::_4f);
            let radius = UniformName::new("radius", UniformType::_1f);
            let show = [shape, radius, texel.clone()];
            let show = renderer.compile_custom_texture_shader(SHOW, &show)?;
            let spread = renderer.compile_custom_texture_shader(SPREAD, &[texel, along, reach])?;
            Ok(BlurShaders {
                shrink,
                spread,
                show,
            })
        });
    if let Err(error) = &made {
        eprintln!("wadi: the GPU cannot draw blur: {error}");
    }
    let made = made.ok();
    renderer
        .egl_context()
        .user_data()
        .insert_if_missing(|| made.clone());
    made
}

fn uniforms(view: View, shape: Shape) -> [Uniform<'static>; 2] {
    let [x, y, w, h] = view.locate(shape.rect);
    [
        Uniform::new("shape", (x, y, w, h)),
        Uniform::new("radius", shape.radius as f32),
    ]
}

impl Effects for GlesRenderer {
    fn fades(&mut self) -> bool {
        true
    }

    // Kept with the GL context, which also outlives every frame.
    fn shaders(&mut self) -> Option<Shaders> {
        if let Some(made) = self.egl_context().user_data().get::<Option<Shaders>>() {
            return made.clone();
        }
        let shape = [
            UniformName::new("shape", UniformType::_4f),
            UniformName::new("radius", UniformType::_1f),
        ];
        let [a, b] = shape.clone();
        let color = UniformName::new("color", UniformType::_4f);
        let hole = UniformName::new("hole", UniformType::_4f);
        let hole_radius = UniformName::new("hole_radius", UniformType::_1f);
        let hole_opacity = UniformName::new("hole_opacity", UniformType::_1f);
        let soft = UniformName::new("soft", UniformType::_1f);
        let fill = [a, b, color, hole, hole_radius, hole_opacity, soft];
        let made = self
            .compile_custom_pixel_shader(FILL, &fill)
            .and_then(|fill| {
                let image = self.compile_custom_texture_shader(IMAGE, &shape)?;
                Ok(Shaders { fill, image })
            });
        if let Err(error) = &made {
            eprintln!("wadi: the GPU cannot draw visual effects: {error}");
        }
        let made = made.ok();
        self.egl_context()
            .user_data()
            .insert_if_missing(|| made.clone());
        made
    }

    fn fill(
        frame: &mut GlesFrame<'_, '_>,
        brush: &Brush,
        shape: Shape,
        soft: i32,
        hole: Option<(Shape, f32)>,
        color: Color32F,
        areas: &[Bounds],
    ) -> Result<(), GlesError> {
        if areas.is_empty() {
            return Ok(());
        }
        let [a, b] = uniforms(brush.view, shape);
        let color = Uniform::new("color", (color.r(), color.g(), color.b(), color.a()));
        // No pixel is inside a negative size.
        let [x, y, w, h] =
            hole.map_or([0., 0., -1., -1.], |(hole, _)| brush.view.locate(hole.rect));
        let hole_radius = hole.map_or(0, |(hole, _)| hole.radius) as f32;
        let hole_opacity = hole.map_or(0., |(_, opacity)| opacity);
        frame.render_pixel_shader_to(
            &brush.shaders.fill,
            Rectangle::from_size((1., 1.).into()),
            Bounds::from_size(brush.view.size),
            (brush.view.size.w, brush.view.size.h).into(),
            Some(areas),
            1.,
            &[
                a,
                b,
                color,
                Uniform::new("hole", (x, y, w, h)),
                Uniform::new("hole_radius", hole_radius),
                Uniform::new("hole_opacity", hole_opacity),
                Uniform::new("soft", soft as f32),
            ],
        )
    }

    fn blur(
        &mut self,
        size: Size<i32, Physical>,
        reach: i32,
        draw: Draw<'_, Self>,
    ) -> Result<Option<Blurred>, Failure> {
        let Some(shaders) = blur_shaders(self) else {
            return Ok(None);
        };
        let mut sharp = self.create_buffer(Fourcc::Abgr8888, (size.w, size.h).into())?;
        let mut target = self.bind(&mut sharp)?;
        draw(self, &mut target)?;
        drop(target);
        let quarter = |v: i32| (v + 3) / 4;
        let size = (quarter(size.w), quarter(size.h)).into();
        let mut texture = pass(self, &sharp, size, &shaders.shrink, Vec::new())?;
        for along in [(1., 0.), (0., 1.)] {
            let settings = vec![
                Uniform::new("along", along),
                Uniform::new("reach", quarter(reach).min(64) as f32),
            ];
            texture = pass(self, &texture, size, &shaders.spread, settings)?;
        }
        let shader = shaders.show;
        Ok(Some(Blurred { texture, shader }))
    }

    fn backdrop(
        frame: &mut GlesFrame<'_, '_>,
        brush: &Brush,
        shape: Shape,
        image: &Blurred,
        place: Bounds,
        areas: &[Bounds],
    ) -> Result<(), GlesError> {
        let inside: Vec<Bounds> = areas
            .iter()
            .filter_map(|a| a.intersection(shape.rect)?.intersection(place))
            .collect();
        let (mut corners, mut rest) = shape.split(&inside);
        for area in corners.iter_mut().chain(&mut rest) {
            area.loc -= place.loc;
        }
        let texture = &image.texture;
        let size = texture.size().to_f64();
        let [a, b] = uniforms(brush.view, shape);
        let texel = Uniform::new("texel", (1. / size.w as f32, 1. / size.h as f32));
        let settings = [a, b, texel];
        // Only the corners need blending.
        let opaque = [Bounds::from_size(place.size)];
        for (areas, opaque) in [(&rest, &opaque[..]), (&corners, &[])] {
            if !areas.is_empty() {
                frame.render_texture_from_to(
                    texture,
                    Rectangle::from_size(size),
                    place,
                    areas,
                    opaque,
                    Transform::Normal,
                    1.,
                    Some(&image.shader),
                    &settings,
                )?;
            }
        }
        Ok(())
    }

    fn image(
        frame: &mut GlesFrame<'_, '_>,
        brush: &Brush,
        shape: Shape,
        scale: f64,
        elements: &[WaylandSurfaceRenderElement<Self>],
        areas: &[Bounds],
        alpha: f32,
    ) -> Result<(), GlesError> {
        let mut result = Ok(());
        for (element, place, parts) in visible(scale, elements, areas) {
            let drawn = if let WaylandSurfaceTexture::SolidColor(color) = element.texture() {
                Self::fill(
                    frame,
                    brush,
                    shape,
                    0,
                    None,
                    *color * (alpha * element.alpha()),
                    &parts,
                )
            } else {
                frame.override_default_tex_program(
                    brush.shaders.image.clone(),
                    uniforms(brush.view, shape).into(),
                );
                let drawn = draw(frame, element, place, parts, alpha);
                frame.clear_tex_program_override();
                drawn
            };
            result = result.and(drawn);
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x: i32, y: i32, w: i32, h: i32) -> Bounds {
        Bounds::new((x, y).into(), (w, h).into())
    }

    fn area(rects: &[Bounds]) -> i32 {
        rects.iter().map(|r| r.size.w * r.size.h).sum()
    }

    #[test]
    fn only_corner_squares_need_a_shader() {
        let shape = Shape::new(rect(10, 20, 100, 60), 8);
        let all = [rect(0, 0, 200, 200)];
        let (corners, rest) = shape.split(&all);
        assert_eq!((corners.len(), area(&corners)), (4, 4 * 64));
        assert_eq!(area(&rest), 200 * 200 - 4 * 64);
        assert!(corners.iter().all(|c| rest.iter().all(|r| !r.overlaps(*c))));
        // A repaint in the middle stays as cheap as without the effect.
        let middle = [rect(40, 40, 10, 10)];
        assert_eq!(shape.split(&middle), (vec![], middle.to_vec()));
        let square = Shape::new(shape.rect, 0);
        assert_eq!(square.split(&all), (vec![], all.to_vec()));
    }

    #[test]
    fn a_radius_fits_a_small_window_and_a_thick_border() {
        assert_eq!(Shape::new(rect(0, 0, 10, 40), 30).radius, 5);
        let shape = Shape::new(rect(0, 0, 100, 100), 12);
        assert_eq!(shape.inset(2), Shape::new(rect(2, 2, 96, 96), 10));
        assert_eq!(shape.inset(20).radius, 0);
        assert!(shape.inset(80).rect.is_empty());
    }

    #[test]
    fn an_opaque_region_hides_only_what_it_surely_covers() {
        let surface = rect(10, 10, 100, 80);
        assert_eq!(covered(surface, surface), surface);
        // The left and lower edges belong to the surface, the others do not.
        assert_eq!(covered(rect(10, 30, 50, 60), surface), rect(10, 31, 49, 59));
        assert!(covered(rect(40, 40, 1, 1), surface).is_empty());
    }

    #[test]
    fn a_shape_is_located_in_a_turned_buffer() {
        let at = |transform| {
            let view = View {
                size: (200, 100).into(),
                transform,
            };
            view.locate(rect(10, 20, 40, 30)).map(|v| v.round())
        };
        assert_eq!(at(Transform::Normal), [30., 35., 20., 15.]);
        assert_eq!(at(Transform::Flipped180), [30., 65., 20., 15.]);
        assert_eq!(at(Transform::_180), [170., 65., 20., 15.]);
        // Turned a quarter, the sides change places.
        for turned in [Transform::_90, Transform::_270] {
            let [x, y, w, h] = at(turned);
            assert_eq!((w, h), (15., 20.));
            assert!(rect(0, 0, 100, 200).contains((x as i32, y as i32)));
        }
    }
}
