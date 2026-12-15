#[path = "capture.rs"]
mod capture;

use gpui_kit::{
    AppContext, AtlasKey, AtlasTile, Bounds, Context, DevicePixels, HeadlessAppContext,
    HeadlessAtlas, Hsla, IntoElement, NoopTextSystem, ParentElement, Pixels, PlatformAtlas,
    PlatformTextSystem, Render, SharedString, Size, Styled, TileId, Window,
    component::{
        ActiveTheme, Icon, Sizable,
        button::{Button, ButtonVariants},
        h_flex,
    },
    px, size,
    test::TestWindowExt,
};
use image::Rgba;
use std::{
    borrow::Cow,
    collections::BTreeMap,
    sync::{Arc, Mutex},
};

struct IconReferences<const N: usize>([(&'static str, &'static [u8]); N]);

impl<const N: usize> Render for IconReferences<N> {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        h_flex()
            .size_full()
            .bg(cx.theme().background)
            .children(self.0.map(|(id, bytes)| {
                Button::new(id)
                    .ghost()
                    .small()
                    .icon(Icon::default().data(bytes))
            }))
    }
}

#[derive(Default)]
pub(super) struct SceneRecorder {
    atlas: Arc<RecordingAtlas>,
    capture: capture::Capture,
}

impl SceneRecorder {
    pub(super) fn app(&self) -> HeadlessAppContext {
        self.app_with_text_system(NoopTextSystem)
    }

    pub(super) fn app_with_text_system(
        &self,
        text: impl PlatformTextSystem + 'static,
    ) -> HeadlessAppContext {
        let mut cx = self.capture.app(Arc::new(text), self.atlas.clone());
        cx.update(desktop_victorhqc_com::init);
        cx
    }

    pub(super) fn minimum_text_contrast(&self, window: &Window, bounds: Bounds<Pixels>) -> f32 {
        let bounds = bounds.scale(window.scale_factor());
        let quads = window.painted_quads();
        let sprites = self.capture.sprites(window);
        sprites
            .monochrome
            .iter()
            .filter_map(|glyph| {
                let center = glyph.bounds.center();
                if !bounds.contains(&center) || !glyph.content_mask.bounds.contains(&center) {
                    return None;
                }
                let background = quads
                    .iter()
                    .filter(|quad| {
                        quad.bounds.contains(&center) && quad.content_mask.bounds.contains(&center)
                    })
                    .filter_map(|quad| quad.background.as_solid())
                    .reduce(Hsla::blend)
                    .expect("no background behind text");
                let a = relative_luminance(background);
                let b = relative_luminance(background.blend(glyph.color));
                Some((a.max(b) + 0.05) / (a.min(b) + 0.05))
            })
            .reduce(f32::min)
            .expect("no text painted inside label")
    }

    pub(super) fn reference_icons<const N: usize>(
        &self,
        cx: &mut HeadlessAppContext,
        files: [(&'static str, &'static [u8]); N],
    ) -> [AtlasTile; N] {
        let handle = cx
            .open_window(size(px(120.), px(64.)), |_, cx| {
                cx.new(|_| IconReferences(files))
            })
            .unwrap();
        cx.update_window(handle.into(), |_, window, cx| {
            window.render_frame(cx);
            files.map(|(id, _)| self.painted_tile(window, window.find(id).bounds()))
        })
        .unwrap()
    }

    pub(super) fn painted_svg_path(&self, window: &Window, bounds: Bounds<Pixels>) -> SharedString {
        self.svg_path(self.painted_tile(window, bounds))
    }

    pub(super) fn svg_path(&self, tile: AtlasTile) -> SharedString {
        self.atlas.svg_paths.lock().unwrap()[&tile.tile_id].clone()
    }

    pub(super) fn painted_tile(&self, window: &Window, bounds: Bounds<Pixels>) -> AtlasTile {
        let bounds = bounds.scale(window.scale_factor());
        let sprites = self.capture.sprites(window);
        let mut matches = sprites.monochrome.iter().filter(|sprite| {
            let center = sprite.bounds.center();
            bounds.contains(&center)
                && sprite.content_mask.bounds.contains(&center)
                && sprite.color.a > 0.
        });
        let icon = matches.next().expect("expected a painted icon");
        assert!(matches.next().is_none(), "found multiple painted icons");
        icon.tile
    }

    pub(super) fn painted_image_source_color(
        &self,
        window: &Window,
        bounds: Bounds<Pixels>,
    ) -> Rgba<u8> {
        let center = bounds.center().scale(window.scale_factor());
        let sprites = self.capture.sprites(window);
        let mut matches = sprites.images.iter().filter(|sprite| {
            sprite.bounds.contains(&center)
                && sprite.content_mask.bounds.contains(&center)
                && sprite.opacity > 0.
        });
        let image = matches.next().expect("thumbnail must paint an image");
        assert!(
            matches.next().is_none(),
            "thumbnail painted multiple images"
        );
        self.atlas.image_centers.lock().unwrap()[&image.tile.tile_id]
    }
}

fn relative_luminance(color: Hsla) -> f32 {
    let rgb = gpui_kit::Rgba::from(color);
    let [r, g, b] = [rgb.r, rgb.g, rgb.b].map(|v| {
        if v <= 0.04045 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    });
    0.2126 * r + 0.7152 * g + 0.0722 * b
}

#[derive(Default)]
struct RecordingAtlas {
    atlas: HeadlessAtlas,
    svg_paths: Mutex<BTreeMap<TileId, SharedString>>,
    image_centers: Mutex<BTreeMap<TileId, Rgba<u8>>>,
}

impl PlatformAtlas for RecordingAtlas {
    fn get_or_insert_with<'a>(
        &self,
        key: AtlasKey,
        build: &mut dyn FnMut() -> gpui_kit::Result<Option<(Size<DevicePixels>, Cow<'a, [u8]>)>>,
    ) -> gpui_kit::Result<Option<AtlasTile>> {
        let svg_path = match &key {
            AtlasKey::Svg(params) => Some(params.path.clone()),
            _ => None,
        };
        let is_image = matches!(key, AtlasKey::Image(_));
        let mut color = None;
        let tile = self.atlas.get_or_insert_with(key, &mut || {
            let pixels = build()?;
            if let Some((size, bytes)) = pixels.as_ref().filter(|_| is_image) {
                let center = ((size.height.0 / 2) * size.width.0 + size.width.0 / 2) as usize * 4;
                let [b, g, r, a] = bytes[center..center + 4].try_into().unwrap();
                color = Some(Rgba([r, g, b, a]));
            }
            Ok(pixels)
        })?;
        if let (Some(tile), Some(path)) = (tile, svg_path) {
            self.svg_paths.lock().unwrap().insert(tile.tile_id, path);
        }
        if let (Some(tile), Some(color)) = (tile, color) {
            self.image_centers
                .lock()
                .unwrap()
                .insert(tile.tile_id, color);
        }
        Ok(tile)
    }

    fn remove(&self, key: &AtlasKey) {
        self.atlas.remove(key);
    }

    fn contains(&self, key: &AtlasKey) -> bool {
        self.atlas.contains(key)
    }
}
