use crate::app::run_in_background;
use core_victorhqc_com::{
    aws::{
        S3,
        image_size::{ImageSize, ImageType},
    },
    models::photo::Photo,
};
use gpui_kit::{
    App, Asset, Div, InteractiveElement, ObjectFit, ParentElement, RenderImage, SharedString,
    Styled, StyledImage, Window,
    base::TestSupportExt,
    component::{ActiveTheme, h_flex, label::Label},
    img,
};
use image::{Frame, ImageFormat};
use std::{
    hash::{Hash, Hasher},
    sync::Arc,
    time::Duration,
};
use tokio::{sync::OnceCell, time::timeout};

#[derive(Clone)]
pub(crate) struct Thumbnails {
    bucket: Arc<str>,
    client: Arc<OnceCell<S3>>,
}

pub(crate) enum ThumbnailState {
    Loading,
    Unavailable,
    Ready(Arc<RenderImage>),
}

impl ThumbnailState {
    pub(crate) fn frame(self, fit: ObjectFit, unavailable: SharedString, cx: &App) -> Div {
        let frame = h_flex()
            .w_full()
            .flex_shrink_0()
            .justify_center()
            .rounded_md()
            .overflow_hidden()
            .bg(cx.theme().muted);
        match self {
            Self::Loading => frame,
            Self::Unavailable => frame.child(
                Label::new(unavailable)
                    .id("thumbnail-unavailable")
                    .text_xs()
                    .text_color(cx.theme().muted_foreground),
            ),
            Self::Ready(image) => frame.child(
                img(image)
                    .size_full()
                    .object_fit(fit)
                    .rounded_md()
                    .id("thumbnail")
                    .test_support(),
            ),
        }
    }
}

impl Thumbnails {
    pub(crate) fn configured() -> Option<Self> {
        let bucket = std::env::var("AWS_BUCKET_NAME").ok()?;
        (!bucket.trim().is_empty()).then(|| Self {
            bucket: bucket.into(),
            client: Arc::default(),
        })
    }

    pub(crate) fn image(&self, photo: &Photo, window: &mut Window, cx: &mut App) -> ThumbnailState {
        match window.use_asset::<Thumbnail>(&self.request(photo), cx) {
            None => ThumbnailState::Loading,
            Some(None) => ThumbnailState::Unavailable,
            Some(Some(image)) => ThumbnailState::Ready(image),
        }
    }

    pub(crate) fn invalidate(&self, photo: &Photo, window: &mut Window, cx: &mut App) {
        let request = self.request(photo);
        if let Some(Some(image)) = window.get_asset::<Thumbnail>(&request, cx) {
            let _ = window.drop_image(image);
        }
        cx.remove_asset::<Thumbnail>(&request);
    }

    fn request(&self, photo: &Photo) -> ThumbnailRequest {
        ThumbnailRequest {
            photo: photo.clone(),
            storage: self.clone(),
        }
    }
}

#[derive(Clone)]
struct ThumbnailRequest {
    photo: Photo,
    storage: Thumbnails,
}

impl Hash for ThumbnailRequest {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.storage.bucket.hash(state);
        self.photo.hash(state);
    }
}

struct Thumbnail;

impl Asset for Thumbnail {
    type Source = ThumbnailRequest;
    type Output = Option<Arc<RenderImage>>;

    fn load(
        source: ThumbnailRequest,
        cx: &mut App,
    ) -> impl Future<Output = Self::Output> + Send + 'static {
        run_in_background(cx, async move {
            let bytes = timeout(Duration::from_secs(5), async {
                let storage = &source.storage;
                let client = storage
                    .client
                    .get_or_init(|| S3::new(&storage.bucket))
                    .await;
                let object = client
                    .download_from_aws_s3((&source.photo, &ImageSize::Sm, &ImageType::Jpeg))
                    .await
                    .ok()?;
                Some(object.body.collect().await.ok()?.into_bytes())
            })
            .await
            .ok()??;

            let image = image::load_from_memory_with_format(&bytes, ImageFormat::Jpeg).ok()?;
            let mut bgra = image.thumbnail(512, 512).into_rgba8();
            for pixel in bgra.pixels_mut() {
                pixel.0.swap(0, 2);
            }
            Some(Arc::new(RenderImage::new([Frame::new(bgra)])))
        })
    }
}
