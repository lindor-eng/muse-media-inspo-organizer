//! Muse's look: sizes and colours in Tailwind's terms, as 1.6.0's components are written.

use std::time::{Duration, Instant};

use gpui::{
    App, BoxShadow, Div, ElementId, FontWeight, Hsla, InteractiveElement, IntoElement,
    ParentElement, Rems, RenderOnce, Rgba, SharedString, Stateful, StatefulInteractiveElement,
    Styled, Svg, Transformation, Window, canvas, div, point, px, radians, rems, rgb, svg,
};

pub use crate::palette::*;
use crate::tabbing::Tabbed;

/// CSS pixels, which the View menu's zoom makes larger or smaller.
pub fn r(px: f32) -> Rems {
    rems(px / 16.)
}

/// One of the palette's colours.
pub fn c(color: u32) -> Hsla {
    rgb(color).into()
}

/// `text-blue-400/50` is `ca(BLUE_400, 0.5)`.
pub fn ca(color: u32, alpha: f32) -> Hsla {
    c(color).opacity(alpha)
}

pub fn white(alpha: f32) -> Hsla {
    gpui::white().opacity(alpha)
}

pub fn black(alpha: f32) -> Hsla {
    gpui::black().opacity(alpha)
}

pub const CLEAR: Hsla = gpui::transparent_black();

/// Written as sRGB, shown in the window's Display P3.
pub fn srgb(color: u32) -> Hsla {
    let to_linear = |v: u32| {
        let v = (v & 0xff) as f32 / 255.;
        if v <= 0.04045 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    };
    let [r, g, b] = to_p3([
        to_linear(color >> 16),
        to_linear(color >> 8),
        to_linear(color),
    ]);
    let encode = |v: f32| {
        if v <= 0.0031308 {
            v * 12.92
        } else {
            1.055 * v.powf(1. / 2.4) - 0.055
        }
    };
    Rgba {
        r: encode(r),
        g: encode(g),
        b: encode(b),
        a: 1.,
    }
    .into()
}

/// Linear sRGB to linear Display P3.
pub fn to_p3([r, g, b]: [f32; 3]) -> [f32; 3] {
    [
        0.822_462_1 * r + 0.177_538 * g,
        0.033_194_1 * r + 0.966_805_8 * g,
        0.017_082_7 * r + 0.072_397_4 * g + 0.910_519_9 * b,
    ]
}

/// `#rrggbb` as saved with tags and palettes.
pub fn hex(text: &str) -> Option<Hsla> {
    u32::from_str_radix(text.strip_prefix('#')?, 16)
        .ok()
        .map(srgb)
}

/// Part of the way from one colour to another, as CSS transitions go.
pub fn mix(from: Hsla, to: Hsla, t: f32) -> Hsla {
    if t <= 0. || from == to {
        return from;
    }
    if t >= 1. {
        return to;
    }
    let (f, o) = (Rgba::from(from), Rgba::from(to));
    let a = f.a + (o.a - f.a) * t;
    let blend = |x: f32, y: f32| {
        if a > 0. {
            (x * f.a + (y * o.a - x * f.a) * t) / a
        } else {
            0.
        }
    };
    Rgba {
        r: blend(f.r, o.r),
        g: blend(f.g, o.g),
        b: blend(f.b, o.b),
        a,
    }
    .into()
}

/// A CSS `cubic-bezier`.
pub fn bezier(x1: f32, y1: f32, x2: f32, y2: f32) -> impl Fn(f32) -> f32 + Copy {
    let at = |a: f32, b: f32, t: f32| {
        let u = 1. - t;
        3. * u * u * t * a + 3. * u * t * t * b + t * t * t
    };
    move |x| {
        if x <= 0. || x >= 1. {
            return x.clamp(0., 1.);
        }
        let (mut low, mut high) = (0., 1.);
        for _ in 0..20 {
            let mid = (low + high) / 2.;
            if at(x1, x2, mid) < x {
                low = mid
            } else {
                high = mid
            }
        }
        at(y1, y2, low)
    }
}

/// CSS's own `ease-out`, not Tailwind's.
pub fn css_ease_out(t: f32) -> f32 {
    bezier(0., 0., 0.58, 1.)(t)
}

/// Tailwind's `ease-out`.
pub fn ease_out(t: f32) -> f32 {
    bezier(0., 0., 0.2, 1.)(t)
}

/// Tailwind's `ease-in-out`, which its transitions use unless told otherwise.
pub fn ease_in_out(t: f32) -> f32 {
    bezier(0.4, 0., 0.2, 1.)(t)
}

/// The curve pictures open and close on.
pub fn swift(t: f32) -> f32 {
    bezier(0.2, 0.9, 0.3, 1.)(t)
}

struct Moving {
    from: f32,
    to: f32,
    since: Option<Instant>,
}

/// Goes to `target` over `length` whenever that changes, starting from wherever it had got to.
pub fn ease_to(
    id: impl Into<ElementId>,
    target: f32,
    length: Duration,
    curve: impl Fn(f32) -> f32,
    window: &mut Window,
    cx: &mut App,
) -> f32 {
    let state = window.use_keyed_state(id, cx, |_, _| Moving {
        from: target,
        to: target,
        since: None,
    });
    let now = Instant::now();
    let (value, moving) = state.update(cx, |state, _| {
        let at = |state: &Moving| match state.since {
            Some(since) if now - since < length => {
                let t = curve((now - since).as_secs_f32() / length.as_secs_f32());
                (state.from + (state.to - state.from) * t, true)
            }
            _ => (state.to, false),
        };
        if state.to != target {
            state.from = at(state).0;
            state.to = target;
            state.since = Some(now);
        }
        at(state)
    });
    if moving {
        window.request_animation_frame();
    }
    value
}

/// Tailwind's `transition-colors`: something whose look depends on how far it's hovered, 0 to 1.
pub fn hot(
    id: impl Into<ElementId>,
    window: &mut Window,
    cx: &mut App,
    look: impl FnOnce(Stateful<Div>, f32) -> Stateful<Div>,
) -> Stateful<Div> {
    let id = id.into();
    let key = |part: &'static str| ElementId::from((id.clone(), SharedString::from(part)));
    let over = window.use_keyed_state(key("over"), cx, |_, _| false);
    let target = if *over.read(cx) { 1. } else { 0. };
    let t = ease_to(
        key("fade"),
        target,
        Duration::from_millis(150),
        ease_in_out,
        window,
        cx,
    );
    look(div().id(id), t).on_hover(move |hovered, _, cx| {
        over.update(cx, |over, cx| {
            *over = *hovered;
            cx.notify();
        });
    })
}

pub fn icon(name: &str, size: f32) -> Svg {
    svg()
        .path(SharedString::from(format!("{name}.svg")))
        .size(r(size))
        .flex_none()
}

pub fn turned(icon: Svg, degrees: f32) -> Svg {
    icon.with_transformation(Transformation::rotate(radians(degrees.to_radians())))
}

/// Tailwind's `animate-spin`, `seconds` a turn.
pub fn spinning(icon: Svg, id: impl Into<ElementId>, seconds: f32) -> impl IntoElement {
    use gpui::{Animation, AnimationExt as _};
    icon.with_animation(
        id,
        Animation::new(Duration::from_secs_f32(seconds)).repeat(),
        |icon, t| turned(icon, t * 360.),
    )
}

/// Tailwind's `animate-pulse`.
pub fn pulsing<E: Styled + IntoElement + 'static>(
    element: E,
    id: impl Into<ElementId>,
) -> impl IntoElement {
    use gpui::{Animation, AnimationExt as _};
    let curve = bezier(0.4, 0., 0.6, 1.);
    element.with_animation(
        id,
        Animation::new(Duration::from_secs(2)).repeat(),
        move |element, t| {
            let half = if t < 0.5 {
                curve(t * 2.)
            } else {
                1. - curve(t * 2. - 1.)
            };
            element.opacity(1. - half * 0.5)
        },
    )
}

fn shadow(y: f32, blur: f32, spread: f32, alpha: f32) -> BoxShadow {
    BoxShadow {
        color: black(alpha),
        offset: point(px(0.), px(y)),
        // CSS's blur is twice the spread of the bell curve; GPUI's is the spread itself.
        blur_radius: px(blur / 2.),
        spread_radius: px(spread),
        inset: false,
    }
}

/// A ring round its parent, `box-shadow: 0 0 0 <width>` from `gap` out. GPUI's own shadows are solid,
/// so would show through. `border` and `radius` are the parent's.
pub fn ring(width: f32, gap: f32, border: f32, radius: Option<f32>, color: Hsla) -> Div {
    let out = r(-(width + gap + border));
    let ring = div()
        .absolute()
        .top(out)
        .left(out)
        .right(out)
        .bottom(out)
        .border(r(width))
        .border_color(color);
    match radius {
        Some(radius) => ring.rounded(r(radius + width + gap)),
        None => ring.rounded_full(),
    }
}

pub trait Look: Styled + Sized {
    fn xs(self) -> Self {
        self.text_size(r(12.)).line_height(r(16.))
    }
    fn sm(self) -> Self {
        self.text_size(r(14.)).line_height(r(20.))
    }
    fn base(self) -> Self {
        self.text_size(r(16.)).line_height(r(24.))
    }
    fn medium(self) -> Self {
        self.font_weight(FontWeight::MEDIUM)
    }
    fn semibold(self) -> Self {
        self.font_weight(FontWeight::SEMIBOLD)
    }
    /// Tailwind 4's shadows differ from GPUI's.
    fn drop_xl(self) -> Self {
        self.shadow(vec![shadow(20., 25., -5., 0.1), shadow(8., 10., -6., 0.1)])
    }
    fn drop_lg(self) -> Self {
        self.shadow(vec![shadow(10., 15., -3., 0.1), shadow(4., 6., -4., 0.1)])
    }
    fn drop_2xl(self) -> Self {
        self.shadow(vec![shadow(25., 50., -12., 0.25)])
    }
}

impl<T: Styled> Look for T {}

/// Text with room between its letters, which GPUI has no setting for.
#[derive(IntoElement)]
pub struct Spaced {
    text: SharedString,
    gap: f32,
}

pub fn spaced(text: &str, gap: f32) -> Spaced {
    Spaced {
        text: text.to_string().into(),
        gap,
    }
}

impl RenderOnce for Spaced {
    fn render(self, window: &mut Window, _: &mut App) -> impl IntoElement {
        let style = window.text_style();
        let (unit, height) = (window.rem_size(), window.line_height());
        let gap = r(self.gap).to_pixels(unit);
        let line = window.text_system().shape_line(
            self.text.clone(),
            style.font_size.to_pixels(unit),
            &[style.to_run(self.text.len())],
            None,
        );
        let width = line.width + gap * self.text.chars().count() as f32;
        canvas(
            |_, _, _| {},
            move |bounds, _, window, _| {
                let top = (height - line.ascent - line.descent) / 2. + line.ascent;
                let glyphs = line
                    .runs
                    .iter()
                    .flat_map(|run| run.glyphs.iter().map(|glyph| (run.font_id, glyph)));
                for (n, (font, glyph)) in glyphs.enumerate() {
                    let at = bounds.origin + glyph.position + point(gap * n as f32, top);
                    if let Err(e) =
                        window.paint_glyph(at, font, glyph.id, line.font_size, style.color)
                    {
                        log::warn!("couldn't draw a letter: {e}");
                    }
                }
            },
        )
        .w(width)
        .h(height)
        .flex_none()
    }
}

/// A line of text cut short with "…" when there's no room.
pub fn line(text: impl Into<SharedString>) -> Div {
    div().min_w_0().truncate().child(text.into())
}

/// What a button in the original has: a pointer stays an arrow, and it takes the click.
pub trait Press: StatefulInteractiveElement + ParentElement + Sized {
    /// A button.
    fn press(self, action: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.button().tap(action)
    }

    /// A button that can't always be pressed, which Tab then passes by.
    fn press_if(self, can: bool, action: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        if can { self.press(action) } else { self }
    }

    /// Something only the mouse can press.
    fn tap(self, action: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_click(move |_, window, cx| {
            cx.stop_propagation();
            action(window, cx)
        })
    }
}

impl<T: StatefulInteractiveElement + ParentElement> Press for T {}

/// 1.6.0's `animate-fade-in-y`: rises 8 into place.
pub fn fade_in_y<E: IntoElement + 'static>(
    id: impl Into<ElementId>,
    element: E,
) -> impl IntoElement {
    use gpui::{Animation, AnimationExt as _};
    div().relative().child(element).with_animation(
        id,
        Animation::new(Duration::from_millis(200)),
        |element, t| {
            let t = css_ease_out(t);
            element.opacity(t).top(r(8. * (1. - t)))
        },
    )
}

/// Back from the window's Display P3, for a script to compare with 1.6.0's pictures.
#[cfg(feature = "driver")]
pub fn to_srgb(color: [u8; 3]) -> [u8; 3] {
    let [r, g, b] = color.map(|v| {
        let v = v as f32 / 255.;
        if v <= 0.04045 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    });
    [
        1.224_940_2 * r - 0.224_940_2 * g,
        -0.042_056_9 * r + 1.042_057 * g,
        -0.019_637_6 * r - 0.078_636_1 * g + 1.098_273_7 * b,
    ]
    .map(|v| {
        let v = v.clamp(0., 1.);
        let v = if v <= 0.0031308 {
            v * 12.92
        } else {
            1.055 * v.powf(1. / 2.4) - 0.055
        };
        (v * 255.).round() as u8
    })
}

/// The key most shortcuts are with, as it's shown.
pub const CONTROL: &str = if cfg!(windows) { "Ctrl" } else { "⌘" };

/// For codes and paths, as the system writes them.
pub const MONO: &str = if cfg!(windows) { "Consolas" } else { "Menlo" };
