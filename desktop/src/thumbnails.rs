mod cache;

use crate::{app::io_runtime, components::DesktopIcon};
use cache::Cache;
use core_victorhqc_com::{
    aws::{S3, image_size::ImageVariant},
    models::photo::{Orientation, Photo},
};
use gpui_kit::{
    App, Asset, Div, InteractiveElement, ObjectFit, ParentElement, RenderImage, Styled,
    StyledImage, Window,
    base::TestSupportExt,
    component::{ActiveTheme, Sizable, button::Button, h_flex, label::Label},
    div, img,
};
use image::{Frame, ImageFormat, RgbaImage};
use rust_i18n::t;
use sha2::{Digest, Sha256};
use std::{
    cell::RefCell,
    collections::HashMap,
    hash::{Hash, Hasher},
    sync::Arc,
    time::Duration,
};
use tokio::{sync::OnceCell, time::timeout};

pub(crate) struct Thumbnails {
    storage: Option<Arc<Storage>>,
    local: RefCell<HashMap<String, Option<Arc<RenderImage>>>>,
    locale: &'static str,
}

struct Storage {
    bucket: String,
    endpoint: String,
    client: OnceCell<S3>,
    cache: Option<Cache>,
}

pub(crate) struct Preview {
    pub frame: Div,
    pub reload: Option<Div>,
}

fn reload_button(request: ThumbnailRequest, locale: &'static str) -> Div {
    let name = t!("reload_photo", locale = locale, title = request.photo.title).into_owned();
    div()
        .absolute()
        .top_4()
        .right_4()
        .block_mouse_except_scroll()
        .child(
            Button::new(format!("reload-{}", request.photo.id))
                .small()
                .icon(DesktopIcon::RotateCw)
                .label(t!("reload", locale = locale).into_owned())
                .accessibility_label(name)
                .on_click(move |_, window, cx| {
                    cx.remove_asset::<Thumbnail>(&request);
                    window.refresh();
                }),
        )
}

impl Thumbnails {
    pub(crate) fn configured(locale: &'static str) -> Self {
        let storage = std::env::var("AWS_BUCKET_NAME")
            .ok()
            .filter(|bucket| !bucket.trim().is_empty())
            .map(|bucket| {
                Arc::new(Storage {
                    cache: Cache::configured(),
                    endpoint: std::env::var("AWS_ENDPOINT_URL_S3")
                        .or_else(|_| std::env::var("AWS_ENDPOINT_URL"))
                        .unwrap_or_default(),
                    bucket,
                    client: OnceCell::new(),
                })
            });
        Self {
            storage,
            local: RefCell::default(),
            locale,
        }
    }

    pub(crate) fn preview(
        &self,
        photo: &Photo,
        digest: Option<&[u8]>,
        fit: ObjectFit,
        window: &mut Window,
        cx: &mut App,
    ) -> Preview {
        let frame = h_flex()
            .w_full()
            .flex_shrink_0()
            .justify_center()
            .rounded_md()
            .overflow_hidden()
            .bg(cx.theme().muted);
        let picture = |image: Arc<RenderImage>, id: &'static str| {
            img(image)
                .size_full()
                .object_fit(fit)
                .rounded_md()
                .id(id)
                .test_support()
        };
        let (loading, reload) = if let Some(request) = self.request(photo, digest) {
            match window.use_asset::<Thumbnail>(&request, cx) {
                Some(Some(image)) => {
                    self.drop_local(photo, window);
                    return Preview {
                        frame: frame.child(picture(image, "thumbnail")),
                        reload: None,
                    };
                }
                Some(None) => (false, Some(reload_button(request, self.locale))),
                None => (true, None),
            }
        } else {
            (false, None)
        };
        let frame = if let Some(image) = self.local_preview(photo) {
            frame.child(picture(image, "local-preview"))
        } else {
            let (id, key) = if loading {
                ("preview-placeholder", "preview_loading")
            } else {
                ("thumbnail-unavailable", "thumbnail_unavailable")
            };
            frame.child(
                Label::new(t!(key, locale = self.locale).into_owned())
                    .id(id)
                    .text_xs()
                    .text_color(cx.theme().muted_foreground),
            )
        };
        Preview { frame, reload }
    }

    fn local_preview(&self, photo: &Photo) -> Option<Arc<RenderImage>> {
        let hash = photo.blurhash.as_deref()?;
        self.local
            .borrow_mut()
            .entry(photo.id.clone())
            .or_insert_with(|| decode_preview(hash, photo.orientation))
            .clone()
    }

    fn drop_local(&self, photo: &Photo, window: &mut Window) {
        if let Some(Some(image)) = self.local.borrow_mut().remove(&photo.id) {
            let _ = window.drop_image(image);
        }
    }

    pub(crate) fn invalidate(
        &self,
        photo: &Photo,
        digest: Option<&[u8]>,
        window: &mut Window,
        cx: &mut App,
    ) {
        self.drop_local(photo, window);
        let Some(request) = self.request(photo, digest) else {
            return;
        };
        if let Some(Some(image)) = window.get_asset::<Thumbnail>(&request, cx) {
            let _ = window.drop_image(image);
        }
        cx.remove_asset::<Thumbnail>(&request);
    }

    fn request(&self, photo: &Photo, digest: Option<&[u8]>) -> Option<ThumbnailRequest> {
        Some(ThumbnailRequest {
            storage: self.storage.clone()?,
            photo: photo.clone(),
            digest: digest.map(<[u8]>::to_vec),
        })
    }
}

#[derive(Clone)]
struct ThumbnailRequest {
    photo: Photo,
    digest: Option<Vec<u8>>,
    storage: Arc<Storage>,
}

impl Hash for ThumbnailRequest {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.storage.bucket.hash(state);
        self.storage.endpoint.hash(state);
        self.photo.hash(state);
        self.digest.hash(state);
    }
}

struct Thumbnail;

impl Asset for Thumbnail {
    type Source = ThumbnailRequest;
    type Output = Option<Arc<RenderImage>>;

    fn load(
        source: ThumbnailRequest,
        _: &mut App,
    ) -> impl Future<Output = Self::Output> + Send + 'static {
        let task = io_runtime().spawn(async move {
            let storage = &source.storage;
            if let Some(cache) = &storage.cache {
                let path = cache.path(&source);
                let digest = source.digest.clone();
                let cache = cache.clone();
                let cached = tokio::task::spawn_blocking(move || {
                    decode_sm(&cache.read(&path)?, digest.as_deref())
                })
                .await;
                if let Ok(Some(image)) = cached {
                    return Some(image);
                }
            }
            let bytes = timeout(Duration::from_secs(30), async {
                let client = storage
                    .client
                    .get_or_init(|| S3::new(&storage.bucket))
                    .await;
                let variant = ImageVariant::SM_JPEG;
                let object = client
                    .download_from_aws_s3((&source.photo, &variant.size, &variant.kind))
                    .await
                    .ok()?;
                Some(object.body.collect().await.ok()?.into_bytes())
            })
            .await
            .ok()??;

            tokio::task::spawn_blocking(move || {
                let image = decode_sm(&bytes, source.digest.as_deref())?;
                if let Some(cache) = &source.storage.cache {
                    let _ = cache.store(&cache.path(&source), &bytes);
                }
                Some(image)
            })
            .await
            .ok()
            .flatten()
        });
        async move { task.await.ok().flatten() }
    }
}

fn decode_sm(bytes: &[u8], digest: Option<&[u8]>) -> Option<Arc<RenderImage>> {
    if digest.is_some_and(|expected| expected != &Sha256::digest(bytes)[..]) {
        return None;
    }
    let image = image::load_from_memory_with_format(bytes, ImageFormat::Jpeg).ok()?;
    Some(render_image(image.thumbnail(512, 512).into_rgba8()))
}

fn decode_preview(hash: &str, orientation: Orientation) -> Option<Arc<RenderImage>> {
    let (width, height) = match orientation {
        Orientation::Landscape => (32, 24),
        Orientation::Portrait => (24, 32),
    };
    let pixels = blurhash::decode(hash, width, height, 1.).ok()?;
    Some(render_image(RgbaImage::from_raw(width, height, pixels)?))
}

fn render_image(mut bgra: RgbaImage) -> Arc<RenderImage> {
    for pixel in bgra.pixels_mut() {
        pixel.0.swap(0, 2);
    }
    Arc::new(RenderImage::new([Frame::new(bgra)]))
}
