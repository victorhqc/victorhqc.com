use gpui_kit::{
    AppContext, AtlasKey, AtlasTile, Bounds, Context, DevicePixels, HeadlessAppContext,
    HeadlessAtlas, IntoElement, MonochromeSprite, NoopTextSystem, ParentElement, Pixels,
    PlatformAtlas, PlatformHeadlessRenderer, PolychromeSprite, Render, Scene, Size, Styled, TileId,
    Window,
    assets::Assets,
    component::{
        ActiveTheme, Icon, Sizable,
        button::{Button, ButtonVariants},
        h_flex,
    },
    px, size,
    test::TestWindowExt,
};
use image::{Rgba, RgbaImage};
use std::{
    borrow::Cow,
    cell::{Ref, RefCell},
    collections::BTreeMap,
    rc::Rc,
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

#[derive(Clone, Default)]
pub(super) struct SceneRecorder {
    atlas: Arc<RecordingAtlas>,
    sprites: Rc<RefCell<RecordedSprites>>,
}

#[derive(Default)]
struct RecordedSprites {
    icons: Vec<MonochromeSprite>,
    images: Vec<PolychromeSprite>,
}

impl SceneRecorder {
    pub(super) fn app(&self) -> HeadlessAppContext {
        let recorder = self.clone();
        let mut cx = HeadlessAppContext::with_platform(
            Arc::new(NoopTextSystem),
            Arc::new(Assets),
            move || Ok(Some(Box::new(recorder.clone()))),
        );
        cx.update(desktop::init);
        cx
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

    pub(super) fn painted_tile(&self, window: &Window, bounds: Bounds<Pixels>) -> AtlasTile {
        let bounds = bounds.scale(window.scale_factor());
        let sprites = self.capture(window);
        let mut matches = sprites.icons.iter().filter(|sprite| {
            let center = sprite.bounds.center();
            bounds.contains(&center)
                && sprite.content_mask.bounds.contains(&center)
                && sprite.color.a > 0.
        });
        let icon = matches.next().expect("button must paint an icon");
        assert!(matches.next().is_none(), "button painted multiple icons");
        icon.tile
    }

    pub(super) fn painted_image_source_color(
        &self,
        window: &Window,
        bounds: Bounds<Pixels>,
    ) -> Rgba<u8> {
        let center = bounds.center().scale(window.scale_factor());
        let sprites = self.capture(window);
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

    fn capture(&self, window: &Window) -> Ref<'_, RecordedSprites> {
        // GPUI hands the finished scene to the test renderer through its screenshot API.
        window.render_to_image().expect("record painted sprites");
        self.sprites.borrow()
    }
}

impl PlatformHeadlessRenderer for SceneRecorder {
    fn render_scene_to_image(
        &mut self,
        scene: &Scene,
        _: Size<DevicePixels>,
    ) -> gpui_kit::Result<RgbaImage> {
        let mut sprites = self.sprites.borrow_mut();
        sprites.icons.clone_from(&scene.monochrome_sprites);
        sprites.images.clone_from(&scene.polychrome_sprites);
        Ok(RgbaImage::default())
    }

    fn render_scene(&mut self, _: &Scene, _: Size<DevicePixels>) -> gpui_kit::Result<()> {
        Ok(())
    }

    fn sprite_atlas(&self) -> Arc<dyn PlatformAtlas> {
        self.atlas.clone()
    }
}

#[derive(Default)]
struct RecordingAtlas {
    atlas: HeadlessAtlas,
    image_centers: Mutex<BTreeMap<TileId, Rgba<u8>>>,
}

impl PlatformAtlas for RecordingAtlas {
    fn get_or_insert_with<'a>(
        &self,
        key: AtlasKey,
        build: &mut dyn FnMut() -> gpui_kit::Result<Option<(Size<DevicePixels>, Cow<'a, [u8]>)>>,
    ) -> gpui_kit::Result<Option<AtlasTile>> {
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
