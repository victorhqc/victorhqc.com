use std::path::PathBuf;
fn main() {
    let crate_dir = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    println!("cargo:rerun-if-changed=build.rs"); // Re-run build if build.rs changes
    #[cfg(debug_assertions)]
    let db_file = crate_dir
        .parent()
        .unwrap()
        .join("api")
        .join("development.db");
    #[cfg(not(debug_assertions))]
    let db_file = crate_dir
        .parent()
        .unwrap()
        .join("api")
        .join("api_victorhqc_com.db");

    let db_url = format!("sqlite:{}", db_file.display());

    if is_sqlx_offline() {
        println!("SQLX_OFFLINE is enabled, using prepared query metadata");
    }

    println!("cargo:rustc-env=DATABASE_URL={}", db_url);
}

fn is_sqlx_offline() -> bool {
    std::env::var("SQLX_OFFLINE")
        .map(|v| v == "true" || v == "1")
        .unwrap_or(false)
}
