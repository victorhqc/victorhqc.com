use core_victorhqc_com::db::migrate;
use html5ever::tokenizer::{
    BufferQueue, CharacterTokens, StartTag, Tag, TagToken, Token, TokenSink, TokenSinkResult,
    Tokenizer,
    states::RawKind::{Rawtext, Rcdata, ScriptData},
};
use reqwest::{Client, Response};
use sqlx::{SqlitePool, sqlite::SqliteConnectOptions};
use std::{
    cell::RefCell,
    env::consts::EXE_SUFFIX,
    fs::{self, File},
    net::{Ipv4Addr, TcpListener},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};
use tempfile::TempDir;

pub const LEGACY_SLUGS: [&str; 9] = [
    "portfolio",
    "street",
    "postcards",
    "film",
    "mexico",
    "berlin",
    "japan",
    "bikes",
    "close-ups",
];

const WEB_BINARY: &str = env!("CARGO_BIN_EXE_web-victorhqc-com");
const WEB_DIR: &str = env!("CARGO_MANIFEST_DIR");
pub const CATALOG_NAME: &str = "api_victorhqc_com.db";

pub struct Site {
    pub client: Client,
    pub api_url: String,
    web: Server,
    api: Server,
    dir: TempDir,
}

impl Site {
    pub async fn start(change: &str) -> Self {
        Self::try_start(change, 0, &[]).await.unwrap()
    }

    pub async fn try_start(
        change: &str,
        extra_street_photos: usize,
        api_env: &[(&str, &str)],
    ) -> Result<Self, String> {
        let api_binary =
            Path::new(WEB_BINARY).with_file_name(format!("api-victorhqc-com{EXE_SUFFIX}"));

        assert!(
            api_binary.is_file(),
            "Missing {}. Build the API first as shown in the README.",
            api_binary.display()
        );

        let dir = tempfile::tempdir().unwrap();
        let catalog = catalog(dir.path(), change, extra_street_photos).await;
        let analytics = database(dir.path().join("analytics.db")).await;

        sqlx::migrate!("./migrations")
            .run(&analytics)
            .await
            .unwrap();

        analytics.close().await;

        fs::create_dir(dir.path().join("api")).unwrap();

        let client = Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(5))
            .build()
            .unwrap();

        let mut settings = vec![
            ("ROCKET_ADDRESS", "127.0.0.1"),
            ("ROCKET_DATABASE_URL", catalog.as_str()),
            ("AWS_BUCKET_NAME", "test-photos"),
            ("AWS_REGION", "us-east-1"),
            ("AWS_EC2_METADATA_DISABLED", "true"),
        ];
        settings.extend_from_slice(api_env);
        let mut api = Server::start(&api_binary, dir.path(), "ROCKET_PORT", &settings);
        api.wait_until_ready(&client).await?;

        let mut web = Server::start(
            Path::new(WEB_BINARY),
            dir.path(),
            "WEB_PORT",
            &[
                ("WEB_ROOT", &format!("{WEB_DIR}/")),
                ("WEB_EMAIL", "test@example.com"),
                ("WEB_API_HOST", &api.url),
                ("WEB_INTERNAL_API_HOST", &api.url),
                (
                    "DATABASE_URL",
                    &sqlite_url(&dir.path().join("analytics.db")),
                ),
            ],
        );
        web.wait_until_ready(&client).await?;

        Ok(Self {
            client,
            api_url: api.url.clone(),
            web,
            api,
            dir,
        })
    }

    pub fn catalog_path(&self) -> PathBuf {
        self.dir.path().join(CATALOG_NAME)
    }

    pub async fn restart(&mut self, request: &str) {
        let server = match request {
            "{{ api_service_name }}" => &mut self.api,
            "{{ web_service_name }}" => &mut self.web,
            _ => panic!("Unexpected service request: {request}"),
        };
        server.process.kill().unwrap();
        server.process.wait().unwrap();
        server.process = server.command.spawn().unwrap();
        server.wait_until_ready(&self.client).await.unwrap();
    }

    pub fn web_url(&self, path: &str) -> String {
        format!("{}{path}", self.web.url)
    }

    pub async fn get(&self, path: &str) -> Response {
        self.client.get(self.web_url(path)).send().await.unwrap()
    }

    pub async fn page(&self, path: &str) -> Page {
        self.page_with_agent(path, "Mozilla/5.0").await
    }

    pub async fn page_with_agent(&self, path: &str, agent: &str) -> Page {
        let response = self
            .client
            .get(self.web_url(path))
            .header("User-Agent", agent)
            .send()
            .await
            .unwrap();
        let status = response.status();
        let html = response.text().await.unwrap();

        assert!(status.is_success(), "{path} returned {status}: {html}");
        Page::parse(html)
    }
}

struct Server {
    url: String,
    log: PathBuf,
    command: Command,
    process: Child,
}

impl Server {
    fn start(binary: &Path, dir: &Path, port_var: &str, settings: &[(&str, &str)]) -> Self {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let log = dir.join(binary.file_name().unwrap()).with_extension("log");
        let file = File::create(&log).unwrap();

        let mut command = Command::new(binary);
        command
            .current_dir(dir)
            .env_clear()
            .env(port_var, port.to_string())
            .envs(settings.iter().copied())
            .stdin(Stdio::null())
            .stdout(file.try_clone().unwrap())
            .stderr(file);

        drop(listener);

        let process = command.spawn().unwrap();

        Self {
            url: format!("http://127.0.0.1:{port}"),
            log,
            command,
            process,
        }
    }

    async fn wait_until_ready(&mut self, client: &Client) -> Result<(), String> {
        let deadline = Instant::now() + Duration::from_secs(15);

        while Instant::now() < deadline && self.process.try_wait().unwrap().is_none() {
            if let Ok(response) = client
                .get(&self.url)
                .timeout(Duration::from_secs(1))
                .send()
                .await
            {
                let status = response.status();

                assert!(
                    status.is_success(),
                    "{} returned {status}: {}",
                    self.url,
                    response.text().await.unwrap()
                );
                return Ok(());
            }

            tokio::time::sleep(Duration::from_millis(50)).await;
        }

        Err(format!(
            "{} did not start:\n{}",
            self.log.display(),
            fs::read_to_string(&self.log).unwrap()
        ))
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

fn sqlite_url(path: &Path) -> String {
    format!("sqlite:{}", path.display())
}

async fn database(path: PathBuf) -> SqlitePool {
    SqlitePool::connect_with(
        SqliteConnectOptions::new()
            .filename(path)
            .create_if_missing(true),
    )
    .await
    .unwrap()
}

async fn catalog(dir: &Path, change: &str, extra_street_photos: usize) -> String {
    let path = dir.join(CATALOG_NAME);
    let pool = database(path.clone()).await;
    migrate(&pool).await.unwrap();

    for tag in LEGACY_SLUGS.into_iter().chain(["travel", "travel-photos"]) {
        sqlx::query("INSERT INTO tags (id, name, created_at, updated_at) VALUES (?, ?, 0, 0)")
            .bind(tag)
            .bind(tag)
            .execute(&pool)
            .await
            .unwrap();
    }

    for tag in LEGACY_SLUGS {
        insert_photo(
            &pool,
            tag,
            &format!("{tag}-later"),
            2000,
            "landscape",
            false,
        )
        .await;

        insert_photo(
            &pool,
            tag,
            &format!("{tag}-earlier"),
            1000,
            "landscape",
            false,
        )
        .await;
    }
    insert_photo(&pool, "street", "street-middle", 1500, "landscape", false).await;

    for i in 0..extra_street_photos {
        insert_photo(
            &pool,
            "street",
            &format!("extra-{i}"),
            i as i64,
            "landscape",
            false,
        )
        .await;
    }

    insert_photo(
        &pool,
        "portfolio",
        "portfolio-portrait",
        1500,
        "portrait",
        false,
    )
    .await;

    insert_photo(&pool, "travel", "travel-member", 1000, "landscape", false).await;
    insert_photo(&pool, "travel", "travel-hidden", 500, "landscape", true).await;
    insert_photo(
        &pool,
        "travel-photos",
        "wrong-tag-member",
        1000,
        "landscape",
        false,
    )
    .await;

    sqlx::raw_sql(change).execute(&pool).await.unwrap();
    pool.close().await;

    sqlite_url(&path)
}

async fn insert_photo(
    pool: &SqlitePool,
    tag: &str,
    id: &str,
    created: i64,
    orientation: &str,
    deleted: bool,
) {
    sqlx::query(
        "INSERT INTO photos (id, title, filename, filetype, created_at, updated_at, orientation, deleted)
         VALUES (?, ?, ?, 'JPEG', ?, 0, ?, ?)",
    )
    .bind(id).bind(id).bind(format!("{id}.jpg")).bind(created).bind(orientation).bind(deleted)
    .execute(pool).await.unwrap();
    sqlx::query("INSERT INTO photo_tags (id, tag_id, photo_id) VALUES (?, ?, ?)")
        .bind(id)
        .bind(tag)
        .bind(id)
        .execute(pool)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO exif_metas
         (id, rating, iso, aperture, shutter_speed, focal_length, exposure_compensation,
          camera_maker, lens_maker, crop_factor, camera_name, photo_id)
         VALUES (?, 0, 100, 4, '1/125', 35, 0, 'fujifilm', 'unknown', 1.5, 'Test', ?)",
    )
    .bind(id)
    .bind(id)
    .execute(pool)
    .await
    .unwrap();
}

pub struct Page {
    pub html: String,
    pub descriptions: Vec<String>,
    tags: Vec<Tag>,
}

impl Page {
    fn parse(html: String) -> Self {
        let input = BufferQueue::default();
        input.push_back(html.as_str().into());
        let tokenizer = Tokenizer::new(Tags::default(), Default::default());
        let _ = tokenizer.feed(&input);
        tokenizer.end();
        Self {
            html,
            descriptions: tokenizer.sink.descriptions.into_inner(),
            tags: tokenizer.sink.tags.into_inner(),
        }
    }

    pub fn desktop_caption(&self) -> &str {
        let (_, caption) = self
            .html
            .split_once(r#"<p class="one-photo__caption">"#)
            .expect("missing desktop caption");
        let (caption, _) = caption.split_once("</p>").unwrap();
        caption.trim()
    }

    pub fn mobile_description_slot(&self) -> &str {
        let (_, panel) = self
            .html
            .split_once(r#"class="photo-info__data-container""#)
            .expect("missing mobile photo info panel");
        let (_, after_title) = panel.split_once("</h1>").unwrap();
        let (before_metadata, _) = after_title.split_once("<h3>").unwrap();
        before_metadata.trim()
    }

    pub fn attributes(&self, tag_name: &str, attribute: &str) -> Vec<&str> {
        self.tags
            .iter()
            .filter(|tag| tag.name.as_ref() == tag_name)
            .filter_map(|tag| attr(tag, attribute))
            .collect()
    }

    pub fn class_attributes(&self, class_name: &str, attribute: &str) -> Vec<&str> {
        self.tags
            .iter()
            .filter(|tag| has_class(tag, class_name))
            .filter_map(|tag| attr(tag, attribute))
            .collect()
    }
}

fn attr<'a>(tag: &'a Tag, name: &str) -> Option<&'a str> {
    tag.attrs
        .iter()
        .find(|attr| attr.name.local.as_ref() == name)
        .map(|attr| attr.value.as_ref())
}

fn has_class(tag: &Tag, class_name: &str) -> bool {
    attr(tag, "class").is_some_and(|classes| classes.split_whitespace().any(|c| c == class_name))
}

#[derive(Default)]
struct Tags {
    tags: RefCell<Vec<Tag>>,
    descriptions: RefCell<Vec<String>>,
    current_description: RefCell<Option<String>>,
}

impl TokenSink for Tags {
    type Handle = ();

    fn process_token(&self, token: Token, _line: u64) -> TokenSinkResult<Self::Handle> {
        if let CharacterTokens(text) = token {
            if let Some(description) = self.current_description.borrow_mut().as_mut() {
                description.push_str(&text);
            }
        } else if let TagToken(tag) = token {
            let description = self.current_description.take();
            if tag.kind != StartTag {
                if matches!(tag.name.as_ref(), "p" | "span")
                    && let Some(text) = description
                {
                    self.descriptions.borrow_mut().push(text);
                }
                return TokenSinkResult::Continue;
            }
            if has_class(&tag, "one-photo__description") {
                self.current_description.replace(Some(String::new()));
            }
            let mode = match tag.name.as_ref() {
                "script" => TokenSinkResult::RawData(ScriptData),
                "style" => TokenSinkResult::RawData(Rawtext),
                "title" => TokenSinkResult::RawData(Rcdata),
                _ => TokenSinkResult::Continue,
            };
            self.tags.borrow_mut().push(tag);
            return mode;
        }
        TokenSinkResult::Continue
    }
}
