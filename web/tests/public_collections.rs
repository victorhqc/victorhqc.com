#[path = "public_collections/site.rs"]
mod site;

use reqwest::StatusCode;
use serde_json::{Value, json};
use site::{LEGACY_SLUGS, Site};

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
