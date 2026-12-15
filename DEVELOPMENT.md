# Development

## Requirements

- Rust >= 1.78.0
- sqlx-cli:

  ```sh
  # The DB CLI
  cargo install sqlx-cli
  # For recompilation on code update while developing
  cargo install --locked bacon
  ```

## Setup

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

## S3 credentials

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

**Production.** Keep the production key in the [deployment vault](DEPLOYMENT.md#secrets), not in a local development profile.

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

Run the CLI from the repository root. Put `dev` (default) or `prod` and
`--release` before the command. The target selects the same catalog and AWS
profile as Desktop; `--release` only changes the build. The `--` separator
before the command is optional.

```sh
./scripts/unix/run.cli.sh --help
./scripts/unix/run.cli.sh create --source "My photo.jpg"
./scripts/unix/run.cli.sh dev --release -- collection list
./scripts/unix/run.cli.sh prod inspect --id PHOTO_ID
```

`create` without `--title` and `--tags` reads the title and tags from stdin.
You can answer the prompts in the terminal or pipe one answer per line.
An unknown Fujifilm recipe may prompt for a third line.

### Manage local collections

Set `DATABASE_URL` to the local SQLite catalog, or set it in `.env`. Apply the
catalog migrations to that database before the first use.

```sh
cargo build -p cli-victorhqc-com
./target/debug/cli-victorhqc-com collection list
./target/debug/cli-victorhqc-com collection create \
  --title "Travel Photos" --slug travel-photos --source-tag travel --position 1
./target/debug/cli-victorhqc-com collection edit --slug travel-photos --title "Journeys"
./target/debug/cli-victorhqc-com collection edit --slug travel-photos --source-tag postcards
./target/debug/cli-victorhqc-com collection reorder --slug travel-photos --position 0
./target/debug/cli-victorhqc-com collection set-landing --slug travel-photos
```

`collection list` writes a JSON array in navigation order. The source tag for
`collection create` must exist and be active. Position `0` inserts first, and
the current collection count inserts last. An occupied position shifts the
collection at that position and all later collections one place. The landing
collection does not change.

`collection edit` takes `--title`, `--source-tag`, or both. `--slug` identifies
the collection and cannot change its URL. A title-only edit preserves even a
missing or deleted source. A replacement source must be active; it selects
photos without retagging them. If the change would remove the last homepage
landscape, the command fails without saving either field. Pass
`--allow-empty-homepage` to acknowledge that change. The command never prompts.

`collection reorder` moves an existing collection to its final position. Use
`0` for the first position and the collection count minus `1` for the last.
The command does not prompt or change the landing collection.

`collection set-landing` changes the homepage collection without moving any
rows. Assigning an empty collection or losing the last homepage landscape
requires `--allow-empty-homepage`. The CLI fails without prompting if that
flag is missing. Collection commands do not use S3 or publish changes.

### Retire a collection

```sh
./target/debug/cli-victorhqc-com collection delete --slug travel-photos --confirm
```

The command never prompts. It fails without `--confirm` or if the collection
is the landing collection. In that case, use `collection set-landing` to
designate another collection first.

Retirement removes the collection from navigation and **permanently reserves
its slug** in both Desktop and the CLI. Photos, tags and stored images stay
intact. Photos with no remaining collection are still active but uncategorized.

After the usual deployment, the retired collection page redirects permanently
(301) to `/photography`. Old photo links redirect temporarily (302) to the
photo in the landing collection if it belongs there, otherwise to the first
matching collection in navigation order, or to `/photography` if uncategorized.
Deleted photos still redirect permanently to `/photography`; unknown IDs
return 404.

### Edit local photos

After applying the catalog migrations, set `DATABASE_URL` to the local SQLite
catalog. `edit` never prompts, transfers images, or publishes changes. It does
not need storage credentials.

```sh
cargo run -p cli-victorhqc-com -- edit --id PHOTO_ID --title "Night walk" --description "Berlin at dusk" --tags "street,film"
cargo run -p cli-victorhqc-com -- edit --id PHOTO_ID --description ""
cargo run -p cli-victorhqc-com -- edit --id PHOTO_ID --tags ""
```

Supply at least one field. Omitted fields stay unchanged. An empty description
clears it. `--tags` replaces the entire set, trimming spaces, lowercasing names
and dropping duplicates. An empty list removes all tags, not the photo.
Collection membership follows the saved tags.

If retagging would remove the last homepage landscape, the whole edit fails.
Repeat the command with `--allow-empty-homepage` to confirm. A failed write
also leaves all fields and tag links unchanged.

### Delete a local photo

Set `DATABASE_URL` to the local SQLite catalog and check the photo ID before
confirming. `delete` never prompts. It requires `--confirm` and, if the photo
is the landing collection's last landscape, `--allow-empty-homepage` as well.

```sh
cargo run -p cli-victorhqc-com -- delete --id PHOTO_ID --confirm
```

This hides the photo from the active catalog but retains its ID, metadata,
tag links, variant measurements and S3 files. The command needs no storage
credentials and does not deploy. To remove a photo from a collection without
disabling its direct image URL, edit its tags instead.

After the usual deployment, old photo pages redirect permanently (301) to
`/photography`. Image requests that reach the API return 404, even with an
old ETag. Deletion cannot recall copies already downloaded or cached by visitors.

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

If a replacement would turn the last homepage landscape into a portrait,
`re-upload` stops before transferring any variants. Add `--allow-empty-homepage`
to confirm that change. `--non-interactive` alone does not confirm it.

Both upload commands print the dimensions and byte count of each variant
before transfer. The CLI prints the photo ID on success. `inspect` reads only
the SQLite catalog and shows `not recorded` for missing measurements. It
does not verify S3 objects. A failed transfer leaves the catalog unchanged,
but it does not undo objects that S3 already accepted.

## Desktop app (macOS)

### Build victorhqc.com for Finder

From the repository root, apply the [catalog migrations](#database) for your
target and build the app with Rust and Xcode 26 or later. The build uses
Xcode's asset compiler for the Icon Composer file in `desktop/macos`.

```sh
./scripts/unix/bundle.desktop.sh
open "target/release/victorhqc.com.app"
```

The default app uses the development catalog and bucket. To keep the app
after `cargo clean`, drag it into your Applications folder. Quit it and
replace that copy after rebuilding.

For the **live bucket** and local production catalog, run
`./scripts/unix/bundle.desktop.sh prod`. This builds a separate
`victorhqc.com (Prod).app` with its own bundle identifier.

Both builds use the release profile and an ad hoc signature for local use.
Finder and `open` supply the checkout path, database URL, AWS profile name,
region and bucket from the app's metadata. The database, credentials and
ExifTool stay outside the app. Keep this checkout in place, run
`./scripts/unix/exiftool.sh` if you need to install ExifTool for imports,
and rebuild if you move the checkout. See [S3 credentials](#s3-credentials)
for AWS setup.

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
live bucket. For a custom target, run
`SQLX_OFFLINE=true cargo run --locked -p desktop-victorhqc-com` directly with
your own environment or `.env`.

1. Click **Add collection** at the end of the list.
2. Enter a title and a URL slug. Search for an active source tag and select it.
3. Click **Create collection**. The new collection appears last in the list.
4. Drag a row onto another row to move it to that position.
5. Right-click a row and choose **Set as landing collection** to change which
   collection supplies the homepage photos. Cancel the warning to keep the
   current collection, or continue to allow a homepage without landscapes.
6. Right-click a row and choose **Edit** to rename it or search for a new
   source tag. Check the photo count, then click **Save** or press Cmd+S.
   **Cancel** discards the draft.
7. Run `collection list` with the CLI to read the same catalog.

To remove a collection, right-click its row or open its **…** menu and choose
**Delete**. Choose another landing collection first if necessary. Removing a
collection reserves its URL permanently and keeps all photos and tags. Photos
with no remaining collection appear under **Uncategorized**.

Collection edits do not use S3. The app does not publish the catalog.

The app uses the first supported macOS language preference: English or Spanish
(Mexico). If neither language is in the list, the app uses English. Both
translations are in `desktop/locales/collections.yml`.

Run the macOS collection tests from the repository root. The integration tests
use a temporary SQLite catalog and the separately built CLI binary.

The create, rename, drag and deletion tests run the app with a temporary home directory
and no AWS environment variables. They use `/usr/bin/cc` to build a guard that
blocks IP sockets and subprocess launches. The tests fail on an attempt even
if both clients show the expected order.

```sh
SQLX_OFFLINE=true cargo build --locked -p cli-victorhqc-com
SQLX_OFFLINE=true cargo test --locked -p desktop-victorhqc-com --test collections -- --include-ignored
```

### Inspect and upload photos on macOS

Select **Photos** in the sidebar to browse the local catalog. Use **Cmd+B** or
the sidebar toggle next to the macOS window controls to hide or reopen the sidebar without leaving your view.
The default window fits three photos per row with the sidebar open. The grid
adjusts as you resize the window or toggle the sidebar.
Each card shows its catalog tags and a preview. Long filenames keep their
beginning and end; hover over the filename for the full name.

Press **Cmd+F** or click the search icon to filter the current grid. Search
matches letters in order, even when they aren't adjacent, in titles, filenames,
IDs, descriptions, tags and collection names. It works offline. Switch layouts
or open a photo and go Back without losing the query. Press **Escape** to
clear and close search.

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

Select a photo to see its uncropped preview, tags, matching collection titles,
and expected JPEG and WebP variants. Hover over the short ID to see the full
UUID or click it to copy the full value. **Not in any collection** appears on
the card and detail when none of the photo's active tags matches a collection's
source tag, even if the photo has other tags.

To archive a photo, open its details and choose **… → Archive**.
Confirm the photo title and, if prompted, the loss of the last landscape photo
on the homepage. The app returns to the same layout and search. Archiving removes
the photo from all collections but keeps the stored images intact. After
publication, old photo links open Photography.

For either menu, press **Tab** to focus **…**, **Enter** to open it,
then use the arrow keys and **Enter** to choose an action.

**Not recorded** means the catalog
has no measurements for that variant. To record them, choose **Replace photo**
and upload the original JPEG again. The ID stays the same. Measurements come
from SQLite even when the preview is unavailable. Use the Back arrow next to
the sidebar toggle to return to Photos, even if reading the detail failed.

For uploads, use the ExifTool installation and development S3 settings
described above. Run the app from the repository root so it can find ExifTool.
If you set `DATABASE_URL` explicitly, set the S3 settings in the environment
too: the app reads `.env` only when `DATABASE_URL` is unset.

1. From the Photos list, click **New photo** or press **Cmd+N**. The Back
   arrow or **Cancel** discards the new draft and returns to the list.
   To replace an image instead, open a photo and click **Replace photo**.
2. Enter a title and optional tags for a new photo. Type to find a tag, then
   click a suggestion or press Down and Enter. Press Enter without a selection
   to add a new tag, or paste a comma-separated list. Click × to remove a tag,
   or press Backspace in the empty field to remove the last one.
   If the JPEG uses a new Fujifilm recipe, enter a name for it.
3. Drag one JPEG from Finder onto **Drop a JPEG here**, or click **Choose JPEG…**.
   Review each output's width, height, and encoded
   byte count. No variants are uploaded until you click **Upload to S3**.
4. After upload, the catalog has the same measurements as CLI `inspect`.
   Replacement keeps the photo's ID, title, description, and tags.

To exercise both upload paths on macOS without a bucket or credentials:

```sh
SQLX_OFFLINE=true cargo build --locked -p cli-victorhqc-com
SQLX_OFFLINE=true cargo test --locked -p desktop-victorhqc-com --test photos -- --include-ignored
```

The tests use temporary SQLite catalogs and a loopback S3 test target. They
reopen the catalog without a storage target and compare the app with the CLI.

## API Development

The API and Desktop use the same catalog, AWS profile and bucket for each
target. Both default to `dev`. Only `prod` selects production data; `--release`
changes the build profile, not the target.

```sh
./scripts/unix/run.api.sh                 # dev, port 7878
./scripts/unix/run.api.sh dev --release   # dev, port 9999
./scripts/unix/run.api.sh prod --release  # production catalog and bucket, port 9999

# With hot reload
bacon
```

Debug builds migrate the selected catalog at startup. Before running a release
build, apply pending migrations with `./scripts/unix/run.migrations.sh` for
the same target. Set `ROCKET_CACHED_PHOTO_TAGS` if you want to warm the image cache.

To check a description locally, edit a development photo, start the API, then
start or restart the website. The website prefetches collections at startup.
Open the photo directly and from its gallery, then use Next and Prev.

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

Start the API first, then run the website in another terminal with the same
build profile. The launcher builds the website before starting it.

```sh
./scripts/unix/run.web.sh            # web 7879, API 7878
./scripts/unix/run.web.sh --release  # web 9998, API 9999
```

`run.web.sh` reuses `web/regexes.yaml` unless it is missing or empty. Set
`WEB_REUSE_REGEXES=false` to download a fresh copy. With Cargo or Bacon,
set `WEB_REUSE_REGEXES=true` to reuse the file.

```sh
# With hot reload
WEB_REUSE_REGEXES=true bacon web
```

### Public collection tests

Run these commands from the repository root. The tests start the API and website
on loopback with temporary SQLite catalogs. The tests require the API binary, so
the default Cargo test command does not run them. The catalog publication test
reads `deploy/playbooks/deploy.yml`, replaces a temporary catalog and restarts
the local processes in handler order. It does not run Ansible or systemd.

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

## Stress Testing API

To make sure the API runs smoothly, running stress tests is encouraged.

### Stress test requirements

- [Drill](https://github.com/fcsonline/drill)

```sh
cargo install drill
```

Copy the benchmark files and replace their example values.

```sh
cp stress-tests/benchmark.example.yml stress-tests/benchmark.yml
cp stress-tests/benchmark.web.example.yml stress-tests/benchmark.web.yml
```

### How to run

Start the API and website in separate terminals. Use `--release` for both
to match the benchmark URLs (API 9999, web 9998).

```sh
./scripts/unix/run.api.sh --release

./scripts/unix/run.web.sh --release
```

Then run the stress tests

```sh
drill --benchmark stress-tests/benchmark.yml --stats
drill --benchmark stress-tests/benchmark.web.yml --stats
```
