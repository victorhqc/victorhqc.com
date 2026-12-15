#[path = "public_collections/publication.rs"]
mod publication;
#[path = "public_collections/site.rs"]
mod site;

use reqwest::StatusCode;
use serde_json::{Value, json};
use site::{LEGACY_SLUGS, Site};

const DESCRIBED_PHOTO: &str =
    "UPDATE photos SET description = 'Rain & light: <dusk>!' WHERE id = 'street-earlier';";
const MOBILE: &str = "Mozilla/5.0 (iPhone; CPU iPhone OS 17_0 like Mac OS X) Mobile/15E148";

const OLD_LINK: &str = "/photography/street/street-middle";
const UNCATEGORIZED: &str = "DELETE FROM photo_tags WHERE photo_id = 'street-middle';";
const DELETED: &str = "INSERT INTO photo_tags (id, tag_id, photo_id)
    VALUES ('shared', 'film', 'street-middle');
    UPDATE photos SET deleted = TRUE WHERE id = 'street-middle';";

#[actix_web::test]
#[ignore = "requires the API binary; see DEVELOPMENT.md"]
async fn serve_icons_on_home_and_photography_pages() {
    let site = Site::start("").await;
    for path in ["/", "/photography", "/photography/street/street-earlier"] {
        let page = site.page(path).await;
        let links = page.attributes("link", "href");
        for (file, mime) in [
            ("favicon.svg", "image/svg+xml"),
            ("favicon.png", "image/png"),
            ("apple-touch-icon.png", "image/png"),
        ] {
            let icon = format!("/public/icons/{file}");
            let href = links.iter().find(|url| url.starts_with(&icon)).unwrap();
            let response = site.get(href).await;
            assert_eq!(response.status(), StatusCode::OK, "{href}");
            assert_eq!(response.headers()["content-type"], mime);
        }
    }
}

#[actix_web::test]
#[ignore = "requires the API binary; see DEVELOPMENT.md"]
async fn remove_deleted_photos_from_active_results() {
    let site = Site::start(&format!(
        "{DELETED} UPDATE photos SET orientation = 'portrait' WHERE id = 'street-later';"
    ))
    .await;
    let assert_active = |photos: &Value, survivor: &str| {
        let photos = photos.as_array().unwrap();
        assert!(!photos.iter().any(|photo| photo["id"] == "street-middle"));
        assert!(photos.iter().any(|photo| photo["id"] == survivor));
    };
    for (path, survivor) in [
        ("photos", "street-earlier"),
        ("photos/street", "street-earlier"),
        ("photos/film", "film-earlier"),
    ] {
        let photos = site
            .client
            .get(format!("{}/v1/{path}", site.api_url))
            .header("Accept", "application/json")
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json::<Value>()
            .await
            .unwrap();
        assert_active(&photos, survivor);
    }
    let graphql = async |query: &str| {
        site.client
            .post(format!("{}/graphql", site.api_url))
            .json(&json!({ "query": query }))
            .send()
            .await
            .unwrap()
            .json::<Value>()
            .await
            .unwrap()
    };
    let result = graphql(
        r#"{
            photos(input: {}) { id }
            street: photos(input: {tag: "street"}) { id }
            landscapes: photos(input: {orientation: LANDSCAPE}) { id }
            streetLandscapes: photos(input: {tag: "street", orientation: LANDSCAPE}) { id }
            collections { slug photos { id } }
        }"#,
    )
    .await;
    assert!(result["errors"].is_null(), "{result}");
    let data = &result["data"];
    assert_active(&data["photos"], "street-earlier");
    assert_active(&data["street"], "street-earlier");
    assert_active(&data["landscapes"], "street-earlier");
    let landscapes = data["landscapes"].as_array().unwrap();
    assert!(!landscapes.iter().any(|photo| photo["id"] == "street-later"));
    assert_eq!(data["streetLandscapes"], json!([{"id": "street-earlier"}]));
    for slug in ["street", "film"] {
        let collection = data["collections"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["slug"] == slug)
            .unwrap();
        assert_active(&collection["photos"], &format!("{slug}-earlier"));
    }
    let lookup = graphql(r#"{ photo(id: "street-middle") { id } }"#).await;
    assert!(lookup["data"]["photo"].is_null(), "{lookup}");
    assert_eq!(lookup["errors"][0]["path"], json!(["photo"]), "{lookup}");
}

#[actix_web::test]
#[ignore = "requires the API binary; see DEVELOPMENT.md"]
async fn redirect_deleted_photo_pages_permanently() {
    let site = Site::start(DELETED).await;
    for slug in ["street", "film"] {
        let response = site
            .get(&format!("/photography/{slug}/street-middle"))
            .await;
        assert_eq!(response.status(), StatusCode::MOVED_PERMANENTLY);
        assert_eq!(response.headers()["location"], "/photography");

        let unknown = site
            .get(&format!("/photography/{slug}/never-existed"))
            .await;
        assert_eq!(unknown.status(), StatusCode::NOT_FOUND);
        assert!(!unknown.headers().contains_key("location"));
    }
}

async fn assert_redirect(site: &Site, destination: &str) {
    let response = site.get(OLD_LINK).await;
    assert_eq!(response.status(), StatusCode::FOUND);
    assert_eq!(response.headers()["location"], destination);
    let page = site.page(destination).await;
    assert_eq!(
        page.class_attributes("progressive-image", "alt"),
        ["street-middle"]
    );
}

#[actix_web::test]
#[ignore = "requires the API binary; see DEVELOPMENT.md"]
async fn honor_a_still_valid_collection_link() {
    let site = Site::try_start(
        "INSERT INTO photo_tags (id, tag_id, photo_id)
         SELECT 'shared', id, 'street-middle' FROM tags
         WHERE name = (SELECT source_tag FROM collections WHERE is_landing);",
        49,
        &[],
    )
    .await
    .unwrap();
    let response = site.get(OLD_LINK).await;
    assert_eq!(response.status(), StatusCode::OK);
    assert!(!response.headers().contains_key("location"));
    let page = site.page(OLD_LINK).await;
    assert_eq!(
        page.class_attributes("progressive-image", "alt"),
        ["street-middle"]
    );
    for (class, id) in [
        ("prev-photo-ref", "street-earlier"),
        ("next-photo-ref", "street-later"),
    ] {
        assert_eq!(
            page.class_attributes(class, "hx-push-url"),
            [format!("/photography/street/{id}")]
        );
    }
    let next = page.class_attributes("one-photo__right-arrow", "hx-get")[0];
    let fragment = site.page(next).await;
    assert_eq!(
        fragment.class_attributes("progressive-image", "alt"),
        ["street-later"]
    );
}

#[actix_web::test]
#[ignore = "requires the API binary; see DEVELOPMENT.md"]
async fn prefer_the_landing_collection_for_an_obsolete_link() {
    let site = Site::start(
        "UPDATE photo_tags SET tag_id = 'film' WHERE photo_id = 'street-middle';
         INSERT INTO photo_tags (id, tag_id, photo_id) VALUES ('shared', 'berlin', 'street-middle');
         UPDATE collections SET is_landing = FALSE WHERE is_landing;
         UPDATE collections SET is_landing = TRUE WHERE slug = 'berlin';",
    )
    .await;
    assert_redirect(&site, "/photography/berlin/street-middle").await;
}

#[actix_web::test]
#[ignore = "requires the API binary; see DEVELOPMENT.md"]
async fn use_another_surviving_collection() {
    let site =
        Site::start("UPDATE photo_tags SET tag_id = 'film' WHERE photo_id = 'street-middle';")
            .await;
    assert_redirect(&site, "/photography/film/street-middle").await;
}

#[actix_web::test]
#[ignore = "requires the API binary; see DEVELOPMENT.md"]
async fn break_ties_using_published_navigation_order() {
    let memberships = "UPDATE photo_tags SET tag_id = 'film' WHERE photo_id = 'street-middle';
        INSERT INTO photo_tags (id, tag_id, photo_id) VALUES ('shared', 'travel', 'street-middle');
        INSERT INTO collections (slug, title, source_tag, navigation_position)
        VALUES ('travel-photos', 'Travel', 'travel', 9);";
    let site = Site::start(memberships).await;
    assert_redirect(&site, "/photography/film/street-middle").await;
    drop(site);

    let reordered = Site::start(&format!(
        "{memberships}
         UPDATE collections SET navigation_position = 10 WHERE slug = 'film';
         UPDATE collections SET navigation_position = 3 WHERE slug = 'travel-photos';
         UPDATE collections SET navigation_position = 9 WHERE slug = 'film';"
    ))
    .await;
    assert_redirect(&reordered, "/photography/travel-photos/street-middle").await;
}

#[actix_web::test]
#[ignore = "requires the API binary; see DEVELOPMENT.md"]
async fn lose_and_regain_membership() {
    let site = Site::start(UNCATEGORIZED).await;
    let response = site.get(OLD_LINK).await;
    assert_eq!(response.status(), StatusCode::FOUND);
    assert_eq!(response.headers()["location"], "/photography");
    for path in ["/photography", "/photography/street"] {
        let gallery = site.page(path).await;
        assert!(
            !gallery
                .attributes("img", "hx-push-url")
                .iter()
                .any(|url| url.ends_with("/street-middle"))
        );
    }
    let result: Value = site
        .client
        .post(format!("{}/graphql", site.api_url))
        .json(&json!({
            "query": r#"{ photo(id: "street-middle") { id } collections { photos { id } } }"#,
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(result["data"]["photo"]["id"], "street-middle", "{result}");
    for collection in result["data"]["collections"].as_array().unwrap() {
        assert!(
            collection["photos"]
                .as_array()
                .unwrap()
                .iter()
                .all(|photo| photo["id"] != "street-middle")
        );
    }
    drop(site);

    let restored = Site::start("").await;
    let page = restored.page(OLD_LINK).await;
    assert_eq!(
        page.class_attributes("progressive-image", "alt"),
        ["street-middle"]
    );
}

const SM_IMAGE: &str = "small fixture image";
const MD_IMAGE: &str = "medium fixture image";

async fn site_with_uncategorized_image() -> (Site, actix_web::dev::ServerHandle) {
    use actix_web::{App, HttpServer, web};

    let storage = HttpServer::new(|| {
        App::new()
            .route(
                "/test-photos/street-middle_Webp_Sm",
                web::get().to(|| async { SM_IMAGE }),
            )
            .route(
                "/test-photos/street-middle_Webp_Md",
                web::get().to(|| async { MD_IMAGE }),
            )
    })
    .workers(1)
    .bind(("127.0.0.1", 0))
    .unwrap();
    let endpoint = format!("http://{}", storage.addrs()[0]);
    let server = storage.run();
    let handle = server.handle();
    actix_web::rt::spawn(server);
    let site = Site::try_start(
        UNCATEGORIZED,
        0,
        &[
            ("AWS_ENDPOINT_URL", &endpoint),
            ("AWS_ENDPOINT_URL_S3", &endpoint),
            ("AWS_ACCESS_KEY_ID", "fixture"),
            ("AWS_SECRET_ACCESS_KEY", "fixture"),
        ],
    )
    .await
    .unwrap();
    (site, handle)
}

#[actix_web::test]
#[ignore = "requires the API binary; see DEVELOPMENT.md"]
async fn lose_and_regain_membership_keeps_direct_image_access() {
    let (site, handle) = site_with_uncategorized_image().await;
    for (size, bytes) in [("Sm", SM_IMAGE), ("Md", MD_IMAGE)] {
        let response = site
            .client
            .get(format!("{}/v1/images/{size}/street-middle", site.api_url))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK, "{size}");
        assert_eq!(response.headers()["content-type"], "image/webp");
        assert_eq!(response.bytes().await.unwrap(), bytes);
    }
    handle.stop(false).await;
}

#[actix_web::test]
#[ignore = "requires the API binary; see DEVELOPMENT.md"]
async fn refuse_cached_and_uncached_image_requests() {
    let (site, handle) = site_with_uncategorized_image().await;
    let image = |path: &str| {
        site.client
            .get(format!("{}/v1/images/{path}", site.api_url))
    };
    let warm = "Sm/street-middle";
    let cold = "Md/street-middle";
    let response = image(warm).send().await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let etag = response.headers()["etag"].clone();
    assert_eq!(response.bytes().await.unwrap(), SM_IMAGE);
    let conditional = |path: &str| image(path).header("If-None-Match", &etag);
    assert_eq!(
        conditional(warm).send().await.unwrap().status(),
        StatusCode::NOT_MODIFIED
    );

    let pool = sqlx::SqlitePool::connect_with(
        sqlx::sqlite::SqliteConnectOptions::new().filename(site.catalog_path()),
    )
    .await
    .unwrap();
    sqlx::query("UPDATE photos SET deleted = TRUE WHERE id = 'street-middle'")
        .execute(&pool)
        .await
        .unwrap();
    for path in [warm, cold, "Sm/never-existed"] {
        for request in [conditional(path), image(path)] {
            let response = request.send().await.unwrap();
            assert_eq!(response.status(), StatusCode::NOT_FOUND, "{path}");
            assert!(!response.headers().contains_key("etag"));
            let body = response.bytes().await.unwrap();
            assert_ne!(body, SM_IMAGE);
            assert_ne!(body, MD_IMAGE);
        }
    }

    sqlx::query("ALTER TABLE photos RENAME TO unavailable")
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(
        conditional(warm).send().await.unwrap().status(),
        StatusCode::INTERNAL_SERVER_ERROR
    );
    handle.stop(false).await;
}

#[actix_web::test]
#[ignore = "requires the API binary; see DEVELOPMENT.md"]
async fn a_catalog_read_failure_is_not_missing_membership() {
    let Err(log) = Site::try_start("DROP TABLE photo_tags;", 0, &[]).await else {
        panic!("Web served a catalog without readable memberships");
    };
    assert!(log.contains("Prefetch"), "{log}");
}

#[actix_web::test]
#[ignore = "requires the API binary; see DEVELOPMENT.md"]
async fn do_not_redirect_unknown_photos() {
    let site = Site::start("").await;
    let response = site.get("/photography/street/never-existed").await;
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    assert!(!response.headers().contains_key("location"));
}

#[actix_web::test]
#[ignore = "requires the API binary; see DEVELOPMENT.md"]
async fn open_a_described_photo_through_graphql() {
    let site = Site::start(DESCRIBED_PHOTO).await;
    let response: Value = site
        .client
        .post(format!("{}/graphql", site.api_url))
        .json(&json!({
            "query": r#"{ photo(id: "street-earlier") { description } }"#,
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        response["data"]["photo"]["description"], "Rain & light: <dusk>!",
        "{response}"
    );
}

#[actix_web::test]
#[ignore = "requires the API binary; see DEVELOPMENT.md"]
async fn open_a_described_photo_as_text() {
    let site = Site::start(DESCRIBED_PHOTO).await;
    for agent in ["Mozilla/5.0", MOBILE] {
        let page = site
            .page_with_agent("/photography/street/street-earlier", agent)
            .await;
        assert_eq!(page.descriptions, ["Rain & light: <dusk>!"]);
        assert_eq!(
            page.html.matches("Rain &amp; light: &lt;dusk&gt;!").count(),
            1
        );
        assert!(!page.html.contains("<dusk>"));
        assert!(page.html.contains("<h1>street-earlier"));
        assert_eq!(
            page.class_attributes("progressive-image", "alt"),
            ["street-earlier"]
        );
        let size = if agent == MOBILE { "Sm" } else { "Md" };
        assert_eq!(
            page.class_attributes("progressive-image", "src"),
            [format!("{}/v1/images/{size}/street-earlier", site.api_url)]
        );
        assert_eq!(
            page.class_attributes("one-photo__right-arrow", "hx-get"),
            ["/one_photo/street/street-middle"]
        );
    }
}

#[actix_web::test]
#[ignore = "requires the API binary; see DEVELOPMENT.md"]
async fn show_mamiya_camera_and_lens_on_photo_details() {
    let site = Site::start(
        "UPDATE exif_metas SET camera_maker = 'MAMIYA', camera_name = 'RB67',
         lens_maker = 'MAMIYA', lens_name = 'Sekor' WHERE photo_id = 'street-middle';",
    )
    .await;
    for agent in ["Mozilla/5.0", MOBILE] {
        let page = site.page_with_agent(OLD_LINK, agent).await;
        let text = page.html.split_whitespace().collect::<Vec<_>>().join(" ");
        assert!(text.contains("MAMIYA RB67"));
        assert!(text.contains("MAMIYA Sekor"));
    }
}

#[actix_web::test]
#[ignore = "requires the API binary; see DEVELOPMENT.md"]
async fn omit_unknown_focal_lengths_without_hiding_camera_details() {
    let site = Site::start(
        "UPDATE exif_metas SET focal_length = 0, crop_factor = 1 WHERE photo_id != 'street-middle';",
    )
    .await;
    for agent in ["Mozilla/5.0", MOBILE] {
        for path in ["/", "/photography/street/street-earlier"] {
            let page = site.page_with_agent(path, agent).await;
            assert!(page.html.contains("FUJIFILM Test"), "{path}");
            assert!(!page.html.contains("0mm"), "{path}");
        }
        let known = site.page_with_agent(OLD_LINK, agent).await;
        assert!(known.html.contains("35mm (52.5mm eq)"));
    }
}

#[actix_web::test]
#[ignore = "requires the API binary; see DEVELOPMENT.md"]
async fn open_a_photo_on_desktop_with_title_and_optional_description() {
    let site = Site::start(DESCRIBED_PHOTO).await;
    for route in ["photography", "one_photo"] {
        for (id, expected) in [
            (
                "street-earlier",
                r#"<strong>street-earlier</strong> · <span class="one-photo__description">Rain &amp; light: &lt;dusk&gt;!</span>"#,
            ),
            ("street-middle", "<strong>street-middle</strong>"),
        ] {
            let path = format!("/{route}/street/{id}");
            let page = site.page(&path).await;
            let caption = page.desktop_caption();
            assert_eq!(
                caption.split_whitespace().collect::<Vec<_>>().join(" "),
                expected,
                "{path}"
            );
        }
    }
}

#[actix_web::test]
#[ignore = "requires the API binary; see DEVELOPMENT.md"]
async fn open_a_described_photo_on_mobile_between_title_and_metadata() {
    let site = Site::start(DESCRIBED_PHOTO).await;
    for route in ["photography", "one_photo"] {
        let path = format!("/{route}/street/street-earlier");
        let page = site.page_with_agent(&path, MOBILE).await;
        assert_eq!(page.descriptions, ["Rain & light: <dusk>!"]);
        let slot = page.mobile_description_slot();
        assert!(slot.contains("one-photo__description"), "{path}");
    }
}

#[actix_web::test]
#[ignore = "requires the API binary; see DEVELOPMENT.md"]
async fn navigate_between_photos() {
    let site = Site::start(
        "UPDATE photos SET description = 'Morning fog' WHERE id = 'street-earlier';
         UPDATE photos SET description = 'Noon sun' WHERE id = 'street-middle';",
    )
    .await;
    for agent in ["Mozilla/5.0", MOBILE] {
        let gallery = site.page_with_agent("/photography/street", agent).await;
        let open = gallery.attributes("img", "hx-get")[0];
        let first = site.page_with_agent(open, agent).await;
        assert_eq!(first.html.contains("photo-info__wrapper"), agent == MOBILE);
        assert_eq!(first.descriptions, ["Morning fog"]);
        assert!(!first.html.contains("Noon sun"));

        let next = first.class_attributes("one-photo__right-arrow", "hx-get")[0];
        let second = site.page_with_agent(next, agent).await;
        assert_eq!(second.descriptions, ["Noon sun"]);
        assert!(!second.html.contains("Morning fog"));

        let prev = second.class_attributes("one-photo__left-arrow", "hx-get")[0];
        let back = site.page_with_agent(prev, agent).await;
        assert_eq!(back.descriptions, ["Morning fog"]);
        assert!(!back.html.contains("Noon sun"));
    }
}

#[actix_web::test]
#[ignore = "requires the API binary; see DEVELOPMENT.md"]
async fn omit_absent_descriptions() {
    let site = Site::start(
        "UPDATE photos SET description = 'Removed' WHERE id = 'street-middle';
         UPDATE photos SET description = NULL WHERE id = 'street-middle';",
    )
    .await;
    for id in ["street-earlier", "street-middle"] {
        for route in ["photography", "one_photo"] {
            let path = format!("/{route}/street/{id}");
            for agent in ["Mozilla/5.0", MOBILE] {
                let page = site.page_with_agent(&path, agent).await;
                assert!(page.attributes("img", "alt").contains(&id));
                assert!(
                    page.class_attributes("one-photo__description", "class")
                        .is_empty(),
                    "{path} ({agent})"
                );
                if agent == MOBILE {
                    assert_eq!(page.mobile_description_slot(), "", "{path}");
                } else {
                    assert_eq!(
                        page.desktop_caption(),
                        format!("<strong>{id}</strong>"),
                        "{path}"
                    );
                }
            }
        }
    }
}

#[actix_web::test]
#[ignore = "requires the API binary; see README"]
async fn a_data_change_adds_a_public_collection() {
    let original = Site::start("").await;
    let page = original.page("/photography").await;
    assert_eq!(page.attributes("li", "data-collection"), LEGACY_SLUGS);
    assert_eq!(
        original.get("/photography/travel-photos").await.status(),
        StatusCode::BAD_REQUEST
    );
    drop(original);

    let updated = Site::start(
        "UPDATE collections SET navigation_position = navigation_position + 100
         WHERE navigation_position >= 1;
         UPDATE collections SET navigation_position = navigation_position - 99
         WHERE navigation_position >= 101;
         INSERT INTO collections (slug, title, source_tag, navigation_position)
         VALUES ('travel-photos', 'Travel & Photos', 'travel', 1);",
    )
    .await;
    let page = updated.page("/photography").await;
    let mut expected = LEGACY_SLUGS.to_vec();
    expected.insert(1, "travel-photos");
    assert_eq!(page.attributes("li", "data-collection"), expected);
    assert!(page.html.contains("Travel &amp; Photos"));

    for path in ["/photography/travel-photos", "/collection/travel-photos"] {
        let page = updated.page(path).await;
        assert_eq!(
            page.attributes("img", "hx-push-url"),
            ["/photography/travel-photos/travel-member"]
        );
    }
    let response: Value = updated
        .client
        .post(format!("{}/graphql", updated.api_url))
        .json(&json!({
            "query": "{ collections { slug title navigationPosition sourceTag isLanding photos { id } } }",
        }))
        .send().await.unwrap().error_for_status().unwrap().json().await.unwrap();
    assert_eq!(
        response["data"]["collections"][1],
        json!({
            "slug": "travel-photos", "title": "Travel & Photos", "navigationPosition": 1,
            "sourceTag": "travel", "isLanding": false, "photos": [{"id": "travel-member"}],
        }),
        "{response}"
    );
}

#[actix_web::test]
#[ignore = "requires the API binary; see README"]
async fn existing_public_navigation_survives_migration() {
    let site = Site::start(
        "UPDATE collections SET navigation_position = 9 WHERE slug = 'portfolio';
         UPDATE collections SET navigation_position = 0 WHERE slug = 'street';
         UPDATE collections SET navigation_position = 1 WHERE slug = 'portfolio';",
    )
    .await;

    let home = site.page("/").await;
    let mut alts = home.attributes("img", "alt");
    alts.sort_unstable();
    assert_eq!(
        alts,
        ["Profile Picture", "portfolio-earlier", "portfolio-later"]
    );

    let landing = site.page("/photography").await;
    assert_eq!(
        landing.attributes("img", "hx-push-url"),
        [
            "/photography/portfolio/portfolio-earlier",
            "/photography/portfolio/portfolio-portrait",
            "/photography/portfolio/portfolio-later",
        ]
    );
    assert_eq!(
        &landing.attributes("li", "hx-push-url")[..2],
        ["/photography/street", "/photography",]
    );

    let collection = site.page("/photography/street").await;
    let links = [
        "/photography/street/street-earlier",
        "/photography/street/street-middle",
        "/photography/street/street-later",
    ];
    assert_eq!(collection.attributes("img", "hx-push-url"), links);

    let photo = site.page(links[0]).await;
    assert!(photo.attributes("img", "alt").contains(&"street-earlier"));
    let mut expected = LEGACY_SLUGS;
    expected.swap(0, 1);
    assert_eq!(photo.attributes("li", "data-collection"), expected);
    assert_eq!(
        photo.class_attributes("next-photo-ref", "hx-push-url"),
        [links[1]]
    );
    assert_eq!(
        photo.class_attributes("prev-photo-ref", "hx-push-url"),
        [links[2]]
    );

    let next = photo.class_attributes("one-photo__right-arrow", "hx-get");
    let middle_photo = site.page(next[0]).await;
    assert!(
        middle_photo
            .attributes("img", "alt")
            .contains(&"street-middle")
    );
    assert_eq!(
        middle_photo.class_attributes("prev-photo-ref", "hx-push-url"),
        [links[0]]
    );
    assert_eq!(
        middle_photo.class_attributes("next-photo-ref", "hx-push-url"),
        [links[2]]
    );

    let prev = middle_photo.class_attributes("one-photo__left-arrow", "hx-get");
    let [path] = prev.as_slice() else {
        panic!("Expected one Prev request, got {prev:?}");
    };
    let previous_photo = site.page(path).await;
    assert_eq!(previous_photo.attributes("img", "alt"), ["street-earlier"]);
}

#[actix_web::test]
#[ignore = "requires the API binary; see README"]
async fn existing_public_navigation_survives_migration_without_an_active_source_tag() {
    let site = Site::start(
        "UPDATE tags SET deleted = TRUE WHERE name = 'street';
         DELETE FROM photo_tags WHERE tag_id = 'berlin';
         DELETE FROM tags WHERE name = 'berlin';",
    )
    .await;

    for slug in ["street", "berlin"] {
        let page = site.page(&format!("/photography/{slug}")).await;
        assert!(page.attributes("li", "data-collection").contains(&slug));
        assert!(
            !page.attributes("meta", "property").contains(&"og:image"),
            "{slug}"
        );
        assert!(page.attributes("img", "hx-push-url").is_empty(), "{slug}");
        let fragment = site.page(&format!("/collection/{slug}")).await;
        assert!(
            fragment.attributes("img", "hx-push-url").is_empty(),
            "{slug}"
        );
    }
}

#[actix_web::test]
#[ignore = "requires the API binary; see README"]
async fn a_data_change_adds_a_public_collection_analytics_accepts_its_slug() {
    let site = Site::start(
        "INSERT INTO collections (slug, title, source_tag, navigation_position)
         VALUES ('travel-photos', 'Travel Photos', 'travel', 9);",
    )
    .await;

    let page = site.page("/collection/travel-photos").await;
    let hx_get = page.attributes("div", "hx-get");
    let [path] = hx_get.as_slice() else {
        panic!("Expected one analytics request, got {hx_get:?}");
    };
    let response = site
        .client
        .get(site.web_url(path))
        .header("x-visitor-id", "12345678-1234-1234-1234-123456789012")
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);
}

#[actix_web::test]
#[ignore = "requires the API binary; see README"]
async fn existing_public_navigation_survives_migration_highlights_the_resolved_collection() {
    let site = Site::start("").await;
    for (path, slug) in [
        ("/photography", "portfolio"),
        ("/photography/close-ups", "close-ups"),
        ("/photography/close-ups/close-ups-earlier", "close-ups"),
    ] {
        let page = site.page(path).await;
        assert_eq!(
            page.class_attributes("portfolio-menu__item--active", "data-collection"),
            [slug],
            "{path}"
        );
    }
}
