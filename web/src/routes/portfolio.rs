use super::context::{RenderArgs, TemplateKind, render_content};
use super::get_user_agent;
use crate::{
    analytics,
    prefetch::{Collection, Photo, PhotoFallback, PrefetchedCollections},
    state::AppState,
};
use actix_web::{
    HttpRequest, HttpResponse, Responder, Result, error::ResponseError, get,
    http::header::LOCATION, web,
};
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use snafu::prelude::*;
use tera::Context;

#[derive(Debug, serde::Serialize)]
struct PortfolioPhoto<'a> {
    photo: &'a Photo,
    next_id: &'a str,
    prev_id: &'a str,
    len: usize,
    index: usize,
}

#[derive(Debug, serde::Serialize)]
struct CollectionRoute {
    name: String,
    path: String,
    ajax_path: String,
}

#[derive(serde::Serialize)]
struct CollectionMenuItem<'a> {
    #[serde(flatten)]
    route: CollectionRoute,
    title: &'a str,
}

#[get("/photography")]
pub async fn photography(data: web::Data<AppState>, req: HttpRequest) -> Result<impl Responder> {
    render_collection(data.prefetched.landing(), &data, &req)
}

#[get("/photography/{name}")]
pub async fn portfolio_collection(
    path: web::Path<String>,
    data: web::Data<AppState>,
    req: HttpRequest,
) -> Result<impl Responder> {
    if data.prefetched.is_retired(&path) {
        return Ok(permanent_landing_redirect());
    }
    let collection = get_collection(&path, &data.prefetched)?;
    render_collection(collection, &data, &req)
}

fn render_collection(
    collection: &Collection,
    data: &web::Data<AppState>,
    req: &HttpRequest,
) -> Result<HttpResponse> {
    let ua = get_user_agent(req);
    let mut context = Context::new();
    context.insert("portfolio_photos", &collection.photos);
    insert_collection_menu(&mut context, collection, &data.prefetched);

    let content = render_content(RenderArgs {
        route: "portfolio",
        route_to_record: Some(analytics::routes::Route::Photography),
        kind: TemplateKind::Html,
        ctx: &mut context,
        data,
        user_agent: ua.get(),
    })?;

    Ok(HttpResponse::Ok().body(content))
}

#[get("/collection/{name}")]
pub async fn ajax_collection(
    path: web::Path<String>,
    data: web::Data<AppState>,
    req: HttpRequest,
) -> Result<impl Responder> {
    let ua = get_user_agent(&req);
    let collection = get_collection(&path, &data.prefetched)?;
    let mut context = Context::new();

    context.insert("collection_route", &CollectionRoute::from(collection));
    context.insert("portfolio_photos", &collection.photos);

    let args = RenderArgs {
        route: "_ajax/portfolio_collection",
        route_to_record: None,
        kind: TemplateKind::Html,
        ctx: &mut context,
        data: &data,
        user_agent: ua.get(),
    };
    let content = render_content(args)?;

    Ok(HttpResponse::Ok().body(content))
}

#[get("/one_photo/{name}/{id}")]
pub async fn ajax_one_photo(
    path: web::Path<(String, String)>,
    data: web::Data<AppState>,
    req: HttpRequest,
) -> Result<impl Responder> {
    let ua = get_user_agent(&req);
    let (name, id) = path.into_inner();
    let collection = get_collection(&name, &data.prefetched)?;
    let mut context = Context::new();

    let photo = photo_for_view(&collection.photos, &id).context(UnknownPhotoSnafu { id })?;
    context.insert("collection_route", &CollectionRoute::from(collection));
    context.insert("photo", &photo);

    let args = RenderArgs {
        route: "_ajax/one_photo",
        route_to_record: None,
        kind: TemplateKind::Html,
        ctx: &mut context,
        data: &data,
        user_agent: ua.get(),
    };
    let content = render_content(args)?;

    Ok(HttpResponse::Ok().body(content))
}

#[get("/photography/{name}/{id}")]
pub async fn collection_photo(
    path: web::Path<(String, String)>,
    data: web::Data<AppState>,
    req: HttpRequest,
) -> Result<impl Responder> {
    let (name, id) = path.into_inner();
    if data.prefetched.is_retired(&name) {
        return photo_redirect(&data.prefetched, id);
    }
    let collection = get_collection(&name, &data.prefetched)?;

    let Some(photo) = photo_for_view(&collection.photos, &id) else {
        return photo_redirect(&data.prefetched, id);
    };

    let ua = get_user_agent(&req);
    let mut context = Context::new();
    insert_collection_menu(&mut context, collection, &data.prefetched);
    context.insert("photo", &photo);

    let args = RenderArgs {
        route: "photo",
        route_to_record: None,
        kind: TemplateKind::Html,
        ctx: &mut context,
        data: &data,
        user_agent: ua.get(),
    };
    let content = render_content(args)?;

    Ok(HttpResponse::Ok().body(content))
}

fn permanent_landing_redirect() -> HttpResponse {
    HttpResponse::MovedPermanently()
        .insert_header((LOCATION, "/photography"))
        .finish()
}

fn photo_redirect(prefetched: &PrefetchedCollections, id: String) -> Result<HttpResponse> {
    let destination = match prefetched.fallback_for(&id) {
        PhotoFallback::Collection(slug) => {
            let name = utf8_percent_encode(slug, PATH_SEGMENT_ESCAPE);
            let id = utf8_percent_encode(&id, PATH_SEGMENT_ESCAPE);
            format!("/photography/{name}/{id}")
        }
        PhotoFallback::Uncategorized => "/photography".to_string(),
        PhotoFallback::Deleted => return Ok(permanent_landing_redirect()),
        PhotoFallback::Unknown => return Err(Error::UnknownPhoto { id }.into()),
    };
    Ok(HttpResponse::Found()
        .insert_header((LOCATION, destination))
        .finish())
}

fn get_collection<'a>(
    name: &str,
    prefetched: &'a PrefetchedCollections,
) -> Result<&'a Collection, Error> {
    prefetched
        .by_slug(name)
        .context(UnknownCollectionSnafu { name })
}

fn photo_for_view<'a>(photos: &'a [Photo], id: &str) -> Option<PortfolioPhoto<'a>> {
    let (index, photo) = photos
        .iter()
        .enumerate()
        .find(|(_, photo)| photo.id == id)?;
    let len = photos.len();

    Some(PortfolioPhoto {
        photo,
        next_id: &photos[(index + 1) % len].id,
        prev_id: &photos[(index + len - 1) % len].id,
        index,
        len,
    })
}

fn insert_collection_menu(
    context: &mut Context,
    active: &Collection,
    prefetched: &PrefetchedCollections,
) {
    let menu: Vec<_> = prefetched
        .all()
        .iter()
        .map(|collection| CollectionMenuItem {
            route: CollectionRoute::from(collection),
            title: &collection.title,
        })
        .collect();
    context.insert("collection_route", &CollectionRoute::from(active));
    context.insert("available_collections", &menu);
}

const PATH_SEGMENT_ESCAPE: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'.')
    .remove(b'_')
    .remove(b'~');

impl From<&Collection> for CollectionRoute {
    fn from(value: &Collection) -> Self {
        let name = utf8_percent_encode(&value.slug, PATH_SEGMENT_ESCAPE).to_string();
        let ajax_path = format!("/collection/{name}");

        let path = if value.is_landing {
            "/photography".to_string()
        } else {
            format!("/photography/{name}")
        };

        Self {
            name,
            path,
            ajax_path,
        }
    }
}

#[derive(Debug, Snafu)]
pub enum Error {
    UnknownCollection { name: String },
    UnknownPhoto { id: String },
}

impl ResponseError for Error {
    fn error_response(&self) -> HttpResponse {
        match self {
            Error::UnknownCollection { name } => {
                HttpResponse::BadRequest().body(format!("Unknown Collection: {}", name))
            }
            Error::UnknownPhoto { id } => {
                HttpResponse::NotFound().body(format!("Unknown Photo: {}", id))
            }
        }
    }
}
