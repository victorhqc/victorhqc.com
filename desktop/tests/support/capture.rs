use gpui_kit::{
    DevicePixels, HeadlessAppContext, MonochromeSprite, PlatformAtlas, PlatformHeadlessRenderer,
    PlatformTextSystem, PolychromeSprite, Scene, Size, Window, assets::Assets,
};
use image::RgbaImage;
use std::{
    cell::{Ref, RefCell},
    rc::Rc,
    sync::Arc,
};

#[derive(Default)]
pub struct Sprites {
    pub monochrome: Vec<MonochromeSprite>,
    pub images: Vec<PolychromeSprite>,
}

#[derive(Clone, Default)]
pub struct Capture(Rc<RefCell<Sprites>>);

impl Capture {
    pub fn app(
        &self,
        text: Arc<dyn PlatformTextSystem>,
        atlas: Arc<dyn PlatformAtlas>,
    ) -> HeadlessAppContext {
        let capture = self.clone();
        HeadlessAppContext::with_platform(text, Arc::new(Assets), move || {
            Ok(Some(Box::new(Renderer {
                atlas: atlas.clone(),
                capture: capture.clone(),
            })))
        })
    }

    pub fn sprites(&self, window: &Window) -> Ref<'_, Sprites> {
        // GPUI hands the last painted scene to the renderer without drawing another frame.
        window.render_to_image().expect("record painted sprites");
        self.0.borrow()
    }
}

struct Renderer {
    atlas: Arc<dyn PlatformAtlas>,
    capture: Capture,
}

impl PlatformHeadlessRenderer for Renderer {
    fn render_scene_to_image(
        &mut self,
        scene: &Scene,
        _: Size<DevicePixels>,
    ) -> gpui_kit::Result<RgbaImage> {
        let mut sprites = self.capture.0.borrow_mut();
        sprites.monochrome.clone_from(&scene.monochrome_sprites);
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
