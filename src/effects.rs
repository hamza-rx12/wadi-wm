//! Optional drawing that needs shaders. Only GLES has them. Nothing here is
//! compiled or run until a window asks for an effect.
#[cfg(feature = "direct")]
use smithay::backend::renderer::pixman::PixmanRenderer;
use smithay::{
    backend::renderer::{
        Color32F, ImportAll, Renderer,
        element::{
            Element, RenderElement,
            surface::{WaylandSurfaceRenderElement, WaylandSurfaceTexture},
        },
        gles::{
            GlesError, GlesFrame, GlesPixelProgram, GlesRenderer, GlesTexProgram, Uniform,
            UniformName, UniformType,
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
float inside() {
    vec2 q = abs(gl_FragCoord.xy - shape.xy) - shape.zw + radius;
    float edge = length(max(q, 0.0)) + min(max(q.x, q.y), 0.0) - radius;
    return clamp(0.5 - edge, 0.0, 1.0);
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
void main() {
    gl_FragColor = color * inside() * alpha;
}
"
);

const IMAGE: &str = concat!(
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
",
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

#[derive(Clone)]
pub struct Shaders {
    fill: GlesPixelProgram,
    image: GlesTexProgram,
}

/// Drawing inside the corners of a [Shape]. A renderer without shaders
/// returns none, and the caller draws square corners.
pub trait Effects: Renderer {
    fn shaders(&mut self) -> Option<Shaders>;

    fn fill(
        frame: &mut Self::Frame<'_, '_>,
        shaders: &Shaders,
        view: View,
        shape: Shape,
        color: Color32F,
        areas: &[Bounds],
    ) -> Result<(), Self::Error>;

    fn image(
        frame: &mut Self::Frame<'_, '_>,
        shaders: &Shaders,
        view: View,
        shape: Shape,
        scale: f64,
        elements: &[WaylandSurfaceRenderElement<Self>],
        areas: &[Bounds],
    ) -> Result<(), Self::Error>
    where
        Self: ImportAll + Sized;
}

#[cfg(feature = "direct")]
impl Effects for PixmanRenderer {
    fn shaders(&mut self) -> Option<Shaders> {
        static REPORTED: std::sync::Once = std::sync::Once::new();
        REPORTED.call_once(|| eprintln!("wadi: visual effects need a GPU, so none are drawn"));
        None
    }

    fn fill(
        _: &mut Self::Frame<'_, '_>,
        _: &Shaders,
        _: View,
        _: Shape,
        _: Color32F,
        _: &[Bounds],
    ) -> Result<(), Self::Error> {
        Ok(())
    }

    fn image(
        _: &mut Self::Frame<'_, '_>,
        _: &Shaders,
        _: View,
        _: Shape,
        _: f64,
        _: &[WaylandSurfaceRenderElement<Self>],
        _: &[Bounds],
    ) -> Result<(), Self::Error> {
        Ok(())
    }
}

fn uniforms(view: View, shape: Shape) -> [Uniform<'static>; 2] {
    let [x, y, w, h] = view.locate(shape.rect);
    [
        Uniform::new("shape", (x, y, w, h)),
        Uniform::new("radius", shape.radius as f32),
    ]
}

impl Effects for GlesRenderer {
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
        let made = self
            .compile_custom_pixel_shader(FILL, &[a, b, color])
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
        shaders: &Shaders,
        view: View,
        shape: Shape,
        color: Color32F,
        areas: &[Bounds],
    ) -> Result<(), GlesError> {
        if areas.is_empty() {
            return Ok(());
        }
        let [a, b] = uniforms(view, shape);
        let color = Uniform::new("color", (color.r(), color.g(), color.b(), color.a()));
        frame.render_pixel_shader_to(
            &shaders.fill,
            Rectangle::from_size((1., 1.).into()),
            Bounds::from_size(view.size),
            (view.size.w, view.size.h).into(),
            Some(areas),
            1.,
            &[a, b, color],
        )
    }

    fn image(
        frame: &mut GlesFrame<'_, '_>,
        shaders: &Shaders,
        view: View,
        shape: Shape,
        scale: f64,
        elements: &[WaylandSurfaceRenderElement<Self>],
        areas: &[Bounds],
    ) -> Result<(), GlesError> {
        // The first element is on top. What it hides must not be blended into
        // the edge, where it would shine through.
        let mut hidden: Vec<Bounds> = Vec::new();
        let mut draws = Vec::with_capacity(elements.len());
        for element in elements {
            let place = element.geometry(scale.into());
            let visible = areas.iter().filter_map(|a| a.intersection(place));
            let parts = Bounds::subtract_rects_many(visible, hidden.iter().copied());
            if !parts.is_empty() {
                draws.push((element, place, parts));
            }
            hidden.extend(
                element
                    .opaque_regions(scale.into())
                    .into_iter()
                    .map(|mut region| {
                        region.loc += place.loc;
                        region
                    }),
            );
        }
        let mut result = Ok(());
        for (element, place, mut parts) in draws.into_iter().rev() {
            let drawn = if let WaylandSurfaceTexture::SolidColor(color) = element.texture() {
                Self::fill(frame, shaders, view, shape, *color, &parts)
            } else {
                for part in &mut parts {
                    part.loc -= place.loc;
                }
                frame.override_default_tex_program(
                    shaders.image.clone(),
                    uniforms(view, shape).into(),
                );
                // An opaque area would switch off the blending that corners need.
                let drawn = element.draw(frame, element.src(), place, &parts, &[]);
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
