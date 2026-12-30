// Modified by qbt-rs (https://github.com/linyisin/qbt-rs), 2026-12-31: damaged regions that overlap
// are merged (merge); only what changed is sent to the window system (present). MIT license, see
// ../../LICENSE.

use crate::core::{Color, Rectangle, Size};
use crate::graphics::compositor::{self, Information};
use crate::graphics::damage;
use crate::graphics::error::{self, Error};
use crate::graphics::{self, Shell, Viewport};
use crate::{Layer, Renderer, Settings};

use std::collections::VecDeque;
use std::num::NonZeroU32;

pub struct Compositor {
    context: softbuffer::Context<Box<dyn compositor::Display>>,
    settings: Settings,
}

pub struct Surface {
    window: softbuffer::Surface<
        Box<dyn compositor::Display>,
        Box<dyn compositor::Window>,
    >,
    clip_mask: tiny_skia::Mask,
    layer_stack: VecDeque<Vec<Layer>>,
    background_color: Color,
    max_age: u8,
}

impl crate::graphics::Compositor for Compositor {
    type Renderer = Renderer;
    type Surface = Surface;

    async fn with_backend(
        settings: graphics::Settings,
        display: impl compositor::Display,
        _compatible_window: impl compositor::Window,
        _shell: Shell,
        backend: Option<&str>,
    ) -> Result<Self, Error> {
        match backend {
            None | Some("tiny-skia") | Some("tiny_skia") => {
                Ok(new(settings.into(), display))
            }
            Some(backend) => Err(Error::GraphicsAdapterNotFound {
                backend: "tiny-skia",
                reason: error::Reason::DidNotMatch {
                    preferred_backend: backend.to_owned(),
                },
            }),
        }
    }

    fn create_renderer(&self) -> Self::Renderer {
        Renderer::new(
            self.settings.default_font,
            self.settings.default_text_size,
        )
    }

    fn create_surface<W: compositor::Window + Clone>(
        &mut self,
        window: W,
        width: u32,
        height: u32,
    ) -> Self::Surface {
        let window = softbuffer::Surface::new(
            &self.context,
            Box::new(window.clone()) as _,
        )
        .expect("Create softbuffer surface for window");

        let mut surface = Surface {
            window,
            clip_mask: tiny_skia::Mask::new(1, 1).expect("Create clip mask"),
            layer_stack: VecDeque::new(),
            background_color: Color::BLACK,
            max_age: 0,
        };

        if width > 0 && height > 0 {
            self.configure_surface(&mut surface, width, height);
        }

        surface
    }

    fn configure_surface(
        &mut self,
        surface: &mut Self::Surface,
        width: u32,
        height: u32,
    ) {
        surface
            .window
            .resize(
                NonZeroU32::new(width).expect("Non-zero width"),
                NonZeroU32::new(height).expect("Non-zero height"),
            )
            .expect("Resize surface");

        surface.clip_mask =
            tiny_skia::Mask::new(width, height).expect("Create clip mask");
        surface.layer_stack.clear();
    }

    fn information(&self) -> Information {
        Information {
            adapter: String::from("CPU"),
            backend: String::from("tiny-skia"),
        }
    }

    fn present(
        &mut self,
        renderer: &mut Self::Renderer,
        surface: &mut Self::Surface,
        viewport: &Viewport,
        background_color: Color,
        on_pre_present: impl FnOnce(),
    ) -> Result<(), compositor::SurfaceError> {
        present(
            renderer,
            surface,
            viewport,
            background_color,
            on_pre_present,
        )
    }

    fn screenshot(
        &mut self,
        renderer: &mut Self::Renderer,
        viewport: &Viewport,
        background_color: Color,
    ) -> Vec<u8> {
        screenshot(renderer, viewport, background_color)
    }
}

pub fn new(
    settings: Settings,
    display: impl compositor::Display,
) -> Compositor {
    #[allow(unsafe_code)]
    let context = softbuffer::Context::new(Box::new(display) as _)
        .expect("Create softbuffer context");

    Compositor { context, settings }
}

/// Merges regions as long as that is cheaper than drawing them one by one: every region takes a walk
/// over all layers, and `damage::group` only compares neighbours in one order, so its regions may
/// overlap.
fn merge(mut regions: Vec<Rectangle>) -> Vec<Rectangle> {
    /// About as many pixels as can be filled in the time of a walk over the layers.
    const WALK: f32 = 20_000.0;

    let mut i = 0;
    while i < regions.len() {
        let found = (i + 1..regions.len()).find(|&j| {
            let union = regions[i].union(&regions[j]).area();
            union <= regions[i].area() + regions[j].area() + WALK
        });
        match found {
            Some(j) => {
                let other = regions.swap_remove(j);
                regions[i] = regions[i].union(&other);
                // The larger region may now reach earlier ones.
                i = 0;
            }
            None => i += 1,
        }
    }
    regions
}

pub fn present(
    renderer: &mut Renderer,
    surface: &mut Surface,
    viewport: &Viewport,
    background_color: Color,
    on_pre_present: impl FnOnce(),
) -> Result<(), compositor::SurfaceError> {
    let physical_size = viewport.physical_size();

    let mut buffer = surface
        .window
        .buffer_mut()
        .map_err(|_| compositor::SurfaceError::Lost)?;

    let whole = Rectangle::with_size(viewport.logical_size());
    let age = buffer.age();

    if surface.background_color != background_color {
        // Every buffer has to be drawn anew.
        surface.background_color = background_color;
        surface.layer_stack.clear();
    }

    surface.max_age = surface.max_age.max(age);
    surface.layer_stack.truncate(surface.max_age as usize);

    // What has to be drawn: what changed since this buffer was drawn.
    let mut damage = changes(
        (age as usize)
            .checked_sub(1)
            .and_then(|i| surface.layer_stack.get(i)),
        renderer,
        whole,
    );
    // What has to be shown: what changed since the last frame, which may be in another buffer.
    let shown = if age == 1 {
        None
    } else {
        Some(changes(surface.layer_stack.front(), renderer, whole))
    };

    surface.layer_stack.push_front(renderer.layers().to_vec());

    if !damage.is_empty() {
        damage = merge(damage::group(damage, whole));

        let mut pixels = tiny_skia::PixmapMut::from_bytes(
            bytemuck::cast_slice_mut(&mut buffer),
            physical_size.width,
            physical_size.height,
        )
        .expect("Create pixel map");

        renderer.draw(
            &mut pixels,
            &mut surface.clip_mask,
            viewport,
            &damage,
            background_color,
        );
    }

    let shown = match shown {
        Some(shown) => merge(damage::group(shown, whole)),
        None => damage,
    };
    let shown: Vec<_> = shown
        .into_iter()
        .filter_map(|region| {
            to_pixels(region * viewport.scale_factor(), physical_size)
        })
        .collect();

    on_pre_present();
    // Without any change, the window system wants the picture again: a part of the window may have
    // been covered until now (X11 without a compositor).
    if shown.is_empty() {
        buffer.present()
    } else {
        buffer.present_with_damage(&shown)
    }
    .map_err(|_| compositor::SurfaceError::Lost)
}

/// The regions that differ from `last`; everything if there is nothing to compare with.
fn changes(
    last: Option<&Vec<Layer>>,
    renderer: &mut Renderer,
    whole: Rectangle,
) -> Vec<Rectangle> {
    match last {
        Some(last) => damage::diff(
            last,
            renderer.layers(),
            |layer| vec![layer.bounds],
            Layer::damage,
        ),
        None => vec![whole],
    }
}

/// All pixels that a region touches.
fn to_pixels(region: Rectangle, size: Size<u32>) -> Option<softbuffer::Rect> {
    let left = region.x.floor().max(0.0) as u32;
    let top = region.y.floor().max(0.0) as u32;
    let right = ((region.x + region.width).ceil().max(0.0) as u32).min(size.width);
    let bottom =
        ((region.y + region.height).ceil().max(0.0) as u32).min(size.height);

    Some(softbuffer::Rect {
        x: left,
        y: top,
        width: NonZeroU32::new(right.checked_sub(left)?)?,
        height: NonZeroU32::new(bottom.checked_sub(top)?)?,
    })
}

pub fn screenshot(
    renderer: &mut Renderer,
    viewport: &Viewport,
    background_color: Color,
) -> Vec<u8> {
    let size = viewport.physical_size();

    let mut offscreen_buffer: Vec<u32> =
        vec![0; size.width as usize * size.height as usize];

    let mut clip_mask = tiny_skia::Mask::new(size.width, size.height)
        .expect("Create clip mask");

    renderer.draw(
        &mut tiny_skia::PixmapMut::from_bytes(
            bytemuck::cast_slice_mut(&mut offscreen_buffer),
            size.width,
            size.height,
        )
        .expect("Create offscreen pixel map"),
        &mut clip_mask,
        viewport,
        &[Rectangle::with_size(Size::new(
            size.width as f32,
            size.height as f32,
        ))],
        background_color,
    );

    offscreen_buffer.iter().fold(
        Vec::with_capacity(offscreen_buffer.len() * 4),
        |mut acc, pixel| {
            const A_MASK: u32 = 0xFF_00_00_00;
            const R_MASK: u32 = 0x00_FF_00_00;
            const G_MASK: u32 = 0x00_00_FF_00;
            const B_MASK: u32 = 0x00_00_00_FF;

            let a = ((A_MASK & pixel) >> 24) as u8;
            let r = ((R_MASK & pixel) >> 16) as u8;
            let g = ((G_MASK & pixel) >> 8) as u8;
            let b = (B_MASK & pixel) as u8;

            acc.extend([r, g, b, a]);
            acc
        },
    )
}
