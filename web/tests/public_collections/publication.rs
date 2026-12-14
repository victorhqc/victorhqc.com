use super::{LEGACY_SLUGS, OLD_LINK, Site, UNCATEGORIZED, assert_redirect, site::CATALOG_NAME};
use core_victorhqc_com::models::collection::Collection;
use reqwest::StatusCode;
use serde_yaml::Value;
use sqlx::{Connection, SqliteConnection, sqlite::SqliteConnectOptions};
use std::{fs, path::Path};

#[actix_web::test]
#[ignore = "requires the API binary; see DEVELOPMENT.md"]
async fn resolve_links_beneath_a_retired_collection_after_catalog_publication() {
    let mut site = Site::start(
        "INSERT INTO photo_tags (id, tag_id, photo_id)
         VALUES ('shared', 'film', 'street-middle'), ('landing', 'berlin', 'street-middle'),
                ('other', 'street', 'film-earlier');",
    )
    .await;
    assert_eq!(
        site.get("/photography/street").await.status(),
        StatusCode::OK
    );
    let source = tempfile::tempdir().unwrap();
    let catalog = source.path().join(CATALOG_NAME);
    fs::copy(site.catalog_path(), &catalog).unwrap();
    let options = SqliteConnectOptions::new().filename(&catalog);
    let mut conn = SqliteConnection::connect_with(&options).await.unwrap();
    Collection::set_landing(&mut conn, "berlin", false)
        .await
        .unwrap();
    Collection::retire(&mut conn, "street").await.unwrap();
    conn.close().await.unwrap();

    publish(
        &mut site,
        &catalog,
        "UPDATE photos SET deleted = TRUE WHERE id = 'street-later'",
    )
    .await;
    let mut expected = LEGACY_SLUGS.to_vec();
    expected.retain(|slug| *slug != "street");
    let landing = site.page("/photography").await;
    assert_eq!(landing.attributes("li", "data-collection"), expected);
    let retired = site.get("/photography/street").await;
    assert_eq!(retired.status(), StatusCode::MOVED_PERMANENTLY);
    assert_eq!(retired.headers()["location"], "/photography");

    assert_redirect(&site, "/photography/berlin/street-middle").await;
    for (id, status, location) in [
        (
            "film-earlier",
            StatusCode::FOUND,
            "/photography/film/film-earlier",
        ),
        ("street-earlier", StatusCode::FOUND, "/photography"),
        (
            "street-later",
            StatusCode::MOVED_PERMANENTLY,
            "/photography",
        ),
    ] {
        let response = site.get(&format!("/photography/street/{id}")).await;
        assert_eq!(response.status(), status, "{id}");
        assert_eq!(response.headers()["location"], location, "{id}");
    }
    let unknown = site.get("/photography/street/never-existed").await;
    assert_eq!(unknown.status(), StatusCode::NOT_FOUND);
    assert!(!unknown.headers().contains_key("location"));
    assert_eq!(
        site.get("/photography/unknown/street-middle")
            .await
            .status(),
        StatusCode::BAD_REQUEST
    );
}

#[actix_web::test]
#[ignore = "requires the API binary; see DEVELOPMENT.md"]
async fn lose_and_regain_membership_through_catalog_publication() {
    let mut site = Site::start("").await;
    assert_eq!(site.get(OLD_LINK).await.status(), StatusCode::OK);

    let source = tempfile::tempdir().unwrap();
    fs::create_dir(source.path().join("api")).unwrap();
    let catalog = source.path().join("api").join(CATALOG_NAME);
    fs::copy(site.catalog_path(), &catalog).unwrap();

    publish(&mut site, &catalog, UNCATEGORIZED).await;
    let response = site.get(OLD_LINK).await;
    assert_eq!(response.status(), StatusCode::FOUND);
    assert_eq!(response.headers()["location"], "/photography");

    publish(
        &mut site,
        &catalog,
        "INSERT INTO photo_tags (id, tag_id, photo_id)
         VALUES ('restored', 'street', 'street-middle')",
    )
    .await;
    let page = site.page(OLD_LINK).await;
    assert_eq!(
        page.class_attributes("progressive-image", "alt"),
        ["street-middle"]
    );
}

async fn publish(site: &mut Site, catalog: &Path, change: &str) {
    let options = SqliteConnectOptions::new().filename(catalog);
    let mut conn = SqliteConnection::connect_with(&options).await.unwrap();
    sqlx::query(change).execute(&mut conn).await.unwrap();
    conn.close().await.unwrap();

    let plays: Vec<Value> =
        serde_yaml::from_str(include_str!("../../../deploy/playbooks/deploy.yml")).unwrap();
    let release = plays
        .iter()
        .find(|play| play["tasks"].is_sequence())
        .unwrap();
    let src = ["{{ project_root }}/api/", CATALOG_NAME].concat();
    let dest = ["{{ api_deploy_dir }}/", CATALOG_NAME].concat();
    let task = release["tasks"]
        .as_sequence()
        .unwrap()
        .iter()
        .find(|task| task["ansible.builtin.copy"]["src"] == src)
        .expect("Release must upload the local photo catalog");
    assert_eq!(task["ansible.builtin.copy"]["dest"], dest);

    let destination = site.catalog_path();
    let staged = destination.with_extension("tmp");
    fs::copy(catalog, &staged).unwrap();
    fs::rename(staged, destination).unwrap();

    // Ansible runs notified handlers in declaration order, not notification order.
    let notified = match &task["notify"] {
        Value::Sequence(names) => names.as_slice(),
        name => std::slice::from_ref(name),
    };
    for handler in release["handlers"].as_sequence().unwrap() {
        if notified.contains(&handler["name"]) {
            let service = &handler["ansible.builtin.systemd"];
            assert_eq!(service["state"], "restarted");
            site.restart(service["name"].as_str().unwrap()).await;
        }
    }
}
