# victorhqc.com

## How it works

<img src="screenshots/architecture.png" height="400" />

This website hosts my basic information as well as my photography portfolio. It
started as a simple idea and it evolved into a fairly complex application that
is in the over-engineered side. However, it was very satisfying to build, I
learned a few new things and I'm happy to see that is 90% Rust, although I had
to move the [photo stack js](https://github.com/victorhqc/victorhqc.com.libs)
code into a different repository to keep it JS from taking over :)

<img src="screenshots/index.png" height="400" />

# Development

### Requirements

- Rust >= 1.78.0
- sqlx-cli:

  ```sh
  # The DB CLI
  cargo install sqlx-cli
  # For recompilation on code update while developing
  cargo install --locked bacon
  ```

### Setup

Run the setup script after cloning. It configures git hooks that prevent
committing unencrypted vault files.

```sh
./scripts/unix/setup-dev.sh
```

For a new checkout, copy the settings that do not contain secrets:

```sh
cp .env.example .env
cp .cargo/config.toml.example .cargo/config.toml
```

### S3 credentials

The API, CLI, and desktop app use the AWS SDK at runtime. A release build does
not select production credentials. Builds, catalog inspection, and collection
edits do not need S3 credentials.

**Development.** Use a profile with access only to the development bucket.
If your AWS account uses IAM Identity Center, run these AWS CLI commands in your own terminal:

```sh
aws configure sso --profile victorhqc-dev
aws sso login --profile victorhqc-dev
```

If you need an access key instead, enter it at the prompts from `aws configure --profile victorhqc-dev` in your own terminal.
This stores the key in `~/.aws/credentials`, outside the checkout. Restrict access to your user.
Keep only `AWS_PROFILE`, `AWS_REGION`, and `AWS_BUCKET_NAME` for S3 in the local `.env`.
Set the region and bucket to the development values.

**Agent sessions.** Keep `~/.aws` (including the SSO cache) and the vault password inaccessible to the agent.
Do not export credentials in the shell that starts the agent. Git ignore rules do not restrict file access.
Run commands that need real credentials in your own terminal.

**Existing checkouts.** Remove the `DEVELOPMENT_AWS_*` and `PRODUCTION_AWS_*` entries from `.cargo/config.toml` before the next Cargo command.
Remove raw credentials, including session tokens, from local `.env` files, launcher scripts, and shell exports.
Do this privately in each checkout. Do not print or diff old values in a shared session.
If a key was exposed, revoke it and review access logs. Older Cargo build output can contain the old keys.
Remove those artifacts and build caches before you share a build.

**Production.** Keep the production key in the [deployment vault](#secrets), not in a local development profile.

## CLI Backoffice

Since this Site won't have a UI or any kind of management outside my computer,
all the CRUD operations will happen locally, and I'll just ship the DB on every
release, I have to have someway of managing it, so a simple CLI will do.

This CLI reads the EXIF information using [exiftool](https://exiftool.org/),
then stores it in the DB and uploads the file to an S3 Bucket.

For this, make sure to run the exiftool installation

```sh
./scripts/unix/exiftool.sh
```

For Windows

```bat
scripts\windows\exiftool.bat
```

And to run the CLI

```sh
cargo run -p cli-victorhqc-com
cargo run -p cli-victorhqc-com -- --help
```

### Manage local collections

Set `DATABASE_URL` to the local SQLite catalog, or set it in `.env`. Apply the
catalog migrations to that database before the first use.

```sh
cargo build -p cli-victorhqc-com
./target/debug/cli-victorhqc-com collection list
./target/debug/cli-victorhqc-com collection create \
  --title "Travel Photos" --slug travel-photos --source-tag travel --position 1
./target/debug/cli-victorhqc-com collection reorder --slug travel-photos --position 0
```

`collection list` writes a JSON array in navigation order. The source tag for
`collection create` must exist and be active. Position `0` inserts first, and
the current collection count inserts last. An occupied position shifts the
collection at that position and all later collections one place. The landing
collection does not change.

`collection reorder` moves an existing collection to its final position. Use
`0` for the first position and the collection count minus `1` for the last.
The command does not prompt or change the landing collection. These commands
do not use S3 or publish changes.

### Upload and inspect local photos

Apply the catalog migrations before using these commands. For uploads, configure
ExifTool and the development S3 target as described above.

```sh
cargo run -p cli-victorhqc-com -- create --source photo.jpg --title "New photo" --tags "travel,film"
cargo run -p cli-victorhqc-com -- re-upload --id PHOTO_ID --source replacement.jpg --non-interactive
cargo run -p cli-victorhqc-com -- inspect --id PHOTO_ID
```

Pass `--tags ""` to create without tags. When the EXIF data contains a new
Fujifilm recipe, pass `--recipe-name NAME` with the other non-interactive
arguments. The existing `create --source` and `re-upload --id --source` forms
still prompt when they need input.

Both upload commands print the dimensions and byte count of each variant
before transfer. The CLI prints the photo ID on success. `inspect` reads only
the SQLite catalog and shows `not recorded` for missing measurements. It
does not verify S3 objects. A failed transfer leaves the catalog unchanged,
but it does not undo objects that S3 already accepted.

### Manage local collections on macOS

From the repository root, choose the catalog and S3 target together. Apply the
[catalog migrations](#database) before the first launch.

```sh
./scripts/unix/run.desktop.sh                 # api/development.db, development bucket
./scripts/unix/run.desktop.sh --release       # same target, optimized build
./scripts/unix/run.desktop.sh prod --release  # api/api_victorhqc_com.db, production bucket
```

Use `--release` with either `dev` (the default) or `prod` for faster image
processing. Without it, the launcher runs a debug build.

The launcher selects `victorhqc-dev` or `victorhqc-prod` for AWS access.
Production mode edits the local production catalog; photo uploads go to the
live bucket. For a custom target, run `SQLX_OFFLINE=true cargo run --locked -p desktop`
directly with your own environment or `.env`.

1. Click **Add collection** at the end of the list.
2. Enter a title and a URL slug. Search for an active source tag and select it.
3. Click **Create collection**. The new collection appears last in the list.
4. Drag a row onto another row to move it to that position.
5. Run `collection list` with the CLI to read the same catalog.

Collection edits do not use S3. The app does not publish the catalog.

The app uses the first supported macOS language preference: English or Spanish
(Mexico). If neither language is in the list, the app uses English. Both
translations are in `desktop/locales/collections.yml`.

Run the macOS collection tests from the repository root. The integration tests
use a temporary SQLite catalog and the separately built CLI binary.

The create and drag tests run the app with no AWS environment variables and a
temporary home directory. The tests use `/usr/bin/cc` to build a guard that
blocks IP sockets and subprocess launches. The tests fail on an attempt even
if both clients show the expected order.

```sh
SQLX_OFFLINE=true cargo build --locked -p cli-victorhqc-com
SQLX_OFFLINE=true cargo test --locked -p desktop --test collections -- --include-ignored
```

### Inspect and upload photos on macOS

Select **Photos** in the sidebar to browse the local catalog. Use **Cmd+B** or
the sidebar toggle next to the macOS window controls to hide or reopen the sidebar without leaving your view.
The default window fits three photos per row with the sidebar open. The grid
adjusts as you resize the window or toggle the sidebar.
Each card shows its catalog tags and a preview. Long filenames keep their
beginning and end; hover over the filename for the full name.

Cards and photo details share the same small image. While it downloads, you
see a blurred preview if the catalog has one. If the download fails, choose
**Reload** to try just that photo again. You can still open the photo and read
its details offline.

Desktop keeps up to 128 MiB of successfully decoded SM JPEGs in
`~/Library/Caches/com.victorhqc.desktop/previews-v1`. It evicts the least
recently used files first. Restart with the same bucket and endpoint configured
to see cached photos offline. Clearing this directory affects neither the
catalog nor the originals.

Apply the catalog migrations before updating Desktop and the CLI. Both record
the SHA-256 of the uploaded SM JPEG with its measurements. Title, description
and tag edits leave it unchanged. Replacing the image reuses the preview only
if the SM bytes are identical. Older photos need no backfill: their cached
previews are separate from digest-verified previews after the first replacement.

Select a photo to see its uncropped preview and the expected JPEG and WebP variants.
Hover over the short ID to see the full UUID. **Not recorded** means the catalog
has no measurements for that variant. To record them, choose **Replace photo**
and upload the original JPEG again. The ID stays the same. Measurements come
from SQLite even when the preview is unavailable. Use the Back arrow next to
the sidebar toggle to return to Photos, even if reading the detail failed.

For uploads, use the ExifTool installation and development S3 settings
described above. Run the app from the repository root so it can find ExifTool.
If you set `DATABASE_URL` explicitly, set the S3 settings in the environment
too: the app reads `.env` only when `DATABASE_URL` is unset.

1. Click **New photo**, or open a photo and click **Replace photo**.
2. Enter a title and optional comma-separated tags for a new photo. If the
   JPEG uses a new Fujifilm recipe, enter a name for it.
3. Drag one JPEG from Finder onto **Drop a JPEG here**, or click **Choose JPEG…**.
   Review each output's width, height, and encoded
   byte count. No variants are uploaded until you click **Upload to S3**.
4. After upload, the catalog has the same measurements as CLI `inspect`.
   Replacement keeps the photo's ID, title, and tags.

To exercise both upload paths on macOS without a bucket or credentials:

```sh
SQLX_OFFLINE=true cargo build --locked -p cli-victorhqc-com
SQLX_OFFLINE=true cargo test --locked -p desktop --test photos -- --include-ignored
```

The tests use temporary SQLite catalogs and a loopback S3 test target. They
reopen the catalog without a storage target and compare the app with the CLI.

## API Development

Run the project

```sh
cargo run -p api-victorhqc-com

# With hot reload
bacon
```

## Web Frontend Development

First, install the dependencies the website needs using the `web-dependencies.sh`
script, just make sure `wget` is installed, for Mac OSX do it with

```sh
brew install wget
```

And then run the script. It will download a copy of `tailwindcss` and `htmx`.
We could use a CDN, but time has proven that CDNs go down sometimes, and we want
to avoid problems caused by 3rd parties as much as possible.

```sh
./scripts/unix/web-dependencies.sh
```

For local development, set this variable in the shell that runs Cargo:

```sh
export WEB_REUSE_REGEXES=true
```

The web build then reuses `web/regexes.yaml` without a network request. If the
file is missing or empty, the build downloads it. Unset the variable to fetch
a fresh copy the next time the web build script runs.

Make sure the API is running and then run the following

```sh
# With hot reload
bacon web
```

### Public collection tests

Run these commands from the repository root. The tests start the API and website
on loopback with temporary SQLite catalogs. The tests require the API binary, so
the default Cargo test command does not run them. The tests do not deploy the site.

```sh
SQLX_OFFLINE=true cargo build --locked -p api-victorhqc-com
SQLX_OFFLINE=true cargo test --locked -p web-victorhqc-com --test public_collections -- --ignored
```

## Database

From the repository root, apply pending migrations to the same local SQLite
catalog used by `run.desktop.sh`. SQLx creates the catalog if it doesn't exist.

```sh
./scripts/unix/run.migrations.sh       # api/development.db (same as dev)
./scripts/unix/run.migrations.sh prod  # api/api_victorhqc_com.db
```

Add a new migration:

```sh
cd ./core
sqlx migrate add -r <name>
```

Note that when adding a new query, the following needs to run

```sh
cargo sqlx prepare --workspace
```

# Compilation

The service will run in a Linux machine, so targeting that platform is imperative.

## From Mac OSX

**Requirements**

1. Musl Target

```sh
rustup target add x86_64-unknown-linux-musl
```

2. Musl Linker

```sh
brew install FiloSottile/musl-cross/musl-cross
```

**Compilation**

```sh
cargo build --release --target x86_64-unknown-linux-musl
```

# Stress Testing API

To make sure the API runs smoothly, running stress tests is encouraged.

## Requirements

- [Drill](https://github.com/fcsonline/drill)

```sh
cargo install drill
```

Copy the script and benchmark file

```sh
cp scripts/unix/run.api.example.sh scripts/unix/run.api.sh
cp stress-tests/benchmark.example.yml stress-tests/benchmark.yml
cp stress-tests/benchmark.web.example.yml stress-tests/benchmark.web.yml
```

And replace the values in the script and benchmark file

## How to run

Make sure the API is running

```sh
cargo build --release
./scripts/unix/run.api.sh
./scripts/unix/run.web.sh
```

Then run the stress tests

```sh
drill --benchmark stress-tests/benchmark.yml --stats
drill --benchmark stress-tests/benchmark.web.yml --stats
```

# Deployment

Deployment uses [Ansible](https://docs.ansible.com/). It handles both fresh machine setup and
routine releases. All playbooks live in `deploy/`.

## Requirements

- [Ansible](https://docs.ansible.com/ansible/latest/installation_guide/intro_installation.html): `brew install ansible`
- For the tunnel server only: [cloudflared](https://developers.cloudflare.com/cloudflare-one/connections/connect-networks/downloads/) and the `lattepanda` SSH alias in `~/.ssh/config`.

## Secrets

Secrets are stored in `deploy/vault.yml`, encrypted with
[Ansible Vault](https://docs.ansible.com/ansible/latest/vault_guide/index.html).

To edit secrets, use the vault prompt:

```sh
cd deploy

ansible-vault edit vault.yml
```

For an S3 key rotation, update `vault_aws_access_key_id` and `vault_aws_secret_access_key` together.
From the repository root, apply the new environment to the provisioned droplet:

```sh
./deploy/droplet.sh setup --tags api-env --ask-vault-pass
```

For the tunnel server, run `ansible-playbook playbooks/setup.yml --tags api-env --ask-vault-pass --ask-become-pass` from `deploy/`.
The task writes the root-only service environment and restarts the API if the file changes.
The routine `deploy` playbook does not update this file.

## Temporary DigitalOcean droplet

The droplet inventory uses `root@134.209.175.151` and `~/.ssh/victorhqc`. Verify the SSH host key before the first deployment.
The droplet uses separate services and Nginx sites for this application. It shares Nginx with `bugambilias.party`.

1. Use the local production catalog at `api/api_victorhqc_com.db` and the production S3 credentials in the vault.
   The build also needs the Linux cross-compiler and the web dependencies described above.
2. From the repository root, provision the application and test the HTTP origin:

   ```sh
   ./deploy/droplet.sh setup --ask-vault-pass
   sh deploy/test-origin.sh 134.209.175.151
   ```

3. Keep the Cloudflare nameservers. Save the current DNS records for rollback.
   Replace the tunnel records for `@`, `www`, and `api` with DNS-only `A` records for `134.209.175.151`.
   Remove conflicting `AAAA` records for these names if they still point elsewhere. Leave unrelated records unchanged.
4. Once all three names resolve to the droplet, issue the certificate with the droplet's existing Certbot account:

   ```sh
   ./deploy/droplet.sh https
   sh deploy/test-origin.sh 134.209.175.151 https
   curl -fsS https://victorhqc.com/ -o /dev/null
   ```

5. To use the Cloudflare proxy, enable **Full (strict)** for these hosts before you enable the proxy.
   Keep port 80 reachable for certificate renewal. Do not select **Flexible**.

For later releases, run:

```sh
./deploy/droplet.sh deploy
```

The release replaces the photo catalog with the local production copy. It does not replace the droplet's analytics database.
The first setup creates an empty analytics database. It does not recover visits from the offline server.
To return to the tunnel, verify the old origin first. Then restore the saved DNS records and their proxy settings.

## Provision the tunnel server

This installs packages, creates users, sets up nginx, deploys systemd services,
and runs the first deploy.

```sh
cd deploy
ansible-playbook playbooks/setup.yml --ask-vault-pass --ask-become-pass
```

Pass `-e install_web_deps=true` to also install web dependencies (tailwindcss,
htmx, etc.) before building.

### Run a Single Role

The setup playbook supports tags to run individual roles: `common`, `nginx`,
`api`, `web`. For example, to only update the nginx configuration:

```sh
cd deploy
ansible-playbook playbooks/setup.yml --ask-vault-pass --ask-become-pass --tags nginx --skip-tags build
```

The `--skip-tags build` skips the local compilation step when you only need to
update server configuration.

## Deploy a Release

This builds the project locally, uploads binaries and assets, backs up the
database, and restarts the services.

```sh
cd deploy
ansible-playbook playbooks/deploy.yml --ask-vault-pass --ask-become-pass
```

If you already ran `cargo build --release --target x86_64-unknown-linux-musl`
and want to skip the build, add `--skip-tags build`:

```sh
cd deploy
ansible-playbook playbooks/deploy.yml --ask-vault-pass --ask-become-pass --skip-tags build
```

## Service Management

Both services run under `systemd`. Check their status with:

```sh
systemctl status victorhqc-api
systemctl status victorhqc-web
```
