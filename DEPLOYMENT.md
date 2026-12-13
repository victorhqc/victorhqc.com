# Deployment

Deployment uses [Ansible](https://docs.ansible.com/). It handles both fresh machine setup and
routine releases. All playbooks live in `deploy/`.

## Requirements

- [Ansible](https://docs.ansible.com/ansible/latest/installation_guide/intro_installation.html): `brew install ansible`
- For the tunnel server only: [cloudflared](https://developers.cloudflare.com/cloudflare-one/connections/connect-networks/downloads/) and the `lattepanda` SSH alias in `~/.ssh/config`.

## Build for Linux from macOS

Install the Rust target and cross-linker for Linux:

```sh
rustup target add x86_64-unknown-linux-musl
brew install FiloSottile/musl-cross/musl-cross
```

Install the [web dependencies](DEVELOPMENT.md#web-frontend-development).
The playbooks build the binaries locally by default. To build them yourself, run:

```sh
cargo build --release --target x86_64-unknown-linux-musl
```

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
   Follow the [Linux build instructions](#build-for-linux-from-macos) to set up the cross-compiler and web dependencies.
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
