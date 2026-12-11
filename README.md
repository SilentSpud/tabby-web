# Tabby Web

![](docs/screenshot.png)

This is the [Tabby terminal](https://github.com/SilentSpud/tabby), served as a web app. It also provides the config
sync service the Tabby desktop app talks to.

This fork replaces upstream's Django backend and Angular frontend with a single Rust server: an
[axum](https://github.com/tokio-rs/axum) API and a server-rendered [Leptos](https://leptos.dev) UI, plus a small
TypeScript bridge between the page and the Tabby app in the terminal iframe. Existing deployments upgrade in place:
same URLs, environment variables, database rows, OAuth callback URLs and sync tokens. See
[the release notes](docs/RELEASE_NOTES.md) for what changes and [the upgrade guide](docs/DEPLOYMENT.md#upgrading-from-the-django-version)
before switching an existing instance.

# How it works

Tabby Web serves the Tabby app as a web application while managing config files and logins, and provides TCP
connections through a [separate gateway service](https://github.com/Eugeny/tabby-connection-gateway).

One binary, `tabby`, holds the REST API (`/api/1/`), the OAuth flow, the UI, the admin zone (`/admin`) and the
command-line admin tools. It migrates the database at startup.

# Documentation

- **[Deployment guide](docs/DEPLOYMENT.md)**: Compose, prebuilt images and tarballs and how to verify them, reverse
  proxies, OAuth setup, roles, upgrading, troubleshooting
- **[Release notes](docs/RELEASE_NOTES.md)**: behaviour changes from the Django version
- **[Migration plan](docs/MIGRATION_PLAN.md)**: the design of the Rust rewrite
- **[Connection gateway](https://github.com/Eugeny/tabby-connection-gateway)**: for SSH and Telnet

# Quickstart (Docker Compose)

You'll need:

* OAuth credentials from at least one [provider](#authentication-providers).
* For SSH and Telnet: a [`tabby-connection-gateway`](https://github.com/Eugeny/tabby-connection-gateway).

```bash
printf 'SECRET_KEY=%s\nDB_PASSWORD=%s\n' "$(openssl rand -hex 32)" "$(openssl rand -hex 16)" > .env
docker compose up -d                                       # build from source
docker compose -f docker-compose.prebuilt.yml up -d        # or pull the published image
```

Both start Tabby Web on port 9090 with MariaDB. The image carries the Tabby app it was built with (see
[Building the Tabby app](#building-the-tabby-app)); there are no versions to install.

Make yourself an administrator once you've logged in:

```bash
docker compose exec tabby tabby user set-staff <your username> true --superuser
```

For SSH and Telnet, enter your connection gateway address and auth token in Settings once logged in.

## Environment variables

Read from the environment, or from `.env` in the working directory.

| Variable | Default | Purpose |
| --- | --- | --- |
| `DATABASE_URL` | required | `mysql://`/`mariadb://`, `postgres://`/`postgresql://`, or `sqlite:///relative.db` / `sqlite:////absolute.db` |
| `SECRET_KEY` | required unless `DEBUG` | Signs sessions and CSRF tokens. `DJANGO_SECRET_KEY` is still read |
| `PORT` | `80`; `8080` in the image | Listening port |
| `DEBUG` | off | `1`, `true`, `yes` or `on` (any case); anything else is off |
| `FRONTEND_URL`, `BACKEND_URL` | unset | Split deployments: where `/` redirects and logins land, and the hosts a login's `next` may point at |
| `CORS_EXTRA_URL` | `FRONTEND_URL` | Origin allowed to call `/api/1/` with credentials |
| `SESSION_COOKIE_DOMAIN` | the CORS host | Session cookie domain in split deployments |
| `APP_ORIGIN`, `SITE_ORIGIN` | unset | Serve the Tabby app from its own origin, framed only by the site's; [deployment](docs/DEPLOYMENT.md#the-tabby-app-on-its-own-origin) |
| `HTTP_HEADER_TIMEOUT`, `HTTP_BODY_TIMEOUT` | `30` | Seconds to send a request's headers (also the idle keep-alive limit) and between body chunks; `0` is off |
| `HSTS_MAX_AGE` | `31536000` | `Strict-Transport-Security` age on HTTPS requests (`X-Forwarded-Proto: https`); `0` sends none |
| `HSTS_INCLUDE_SUBDOMAINS` | off | Adds `includeSubDomains` |
| `CSP_GATEWAY_SOURCES` | `ws: wss:` | Where the page may open gateway WebSockets ([CSP](docs/DEPLOYMENT.md#content-security-policy)) |
| `SOCIAL_AUTH_*` | unset | [Login providers](#authentication-providers) |
| `CONNECTION_GATEWAY_AUTH_CA`, `_CERTIFICATE`, `_KEY` | unset | PEM files for gateway admin connections; must exist at startup |
| `CONNECTION_GATEWAY_TLS_INSECURE` | off | Skip gateway certificate and hostname checks (the Django behaviour) |
| `CONNECTION_GATEWAY_REQUIRE_LOGIN` | on | Only signed-in users can connect through the shared gateways; `0`/`false`/`off` lets anonymous visitors connect, limited per IP ([details](docs/DEPLOYMENT.md#gateway-access-and-limits)) |
| `GITHUB_ELIGIBLE_SPONSORSHIPS`, `GITHUB_SPONSORS_MIN_PAYMENT` | unset | Seed the roles on first start only; see [roles](docs/DEPLOYMENT.md#roles-and-connection-limits) |
| `RUST_LOG` | `info,sqlx=warn` | Log filter |
| `LEPTOS_SITE_ROOT` and other `LEPTOS_*` | set in the image | Where the UI's compiled assets are |

`GA_ID`, `GA_DOMAIN`, `DOCKERIZE_ARGS`, `ALLOW_TABBY_SH_EMBED`, `APP_DIST_STORAGE`, `NPM_REGISTRY` and `FRONTEND_BUILD_DIR` are no longer used; the server logs a warning if they're set.

### Authentication providers

Only providers with all their variables set appear as login buttons. Register each callback URL with the provider
exactly as shown, trailing slash included.

| Provider | Variables | Callback URL |
| --- | --- | --- |
| GitHub | `SOCIAL_AUTH_GITHUB_KEY`, `SOCIAL_AUTH_GITHUB_SECRET` | `/api/1/auth/social/complete/github/` |
| GitLab | `SOCIAL_AUTH_GITLAB_KEY`, `SOCIAL_AUTH_GITLAB_SECRET`, optional `SOCIAL_AUTH_GITLAB_API_URL` for self-hosted | `/api/1/auth/social/complete/gitlab/` |
| Google | `SOCIAL_AUTH_GOOGLE_OAUTH2_KEY`, `SOCIAL_AUTH_GOOGLE_OAUTH2_SECRET` | `/api/1/auth/social/complete/google-oauth2/` |
| Microsoft (any account) | `SOCIAL_AUTH_MICROSOFT_GRAPH_KEY`, `SOCIAL_AUTH_MICROSOFT_GRAPH_SECRET` | `/api/1/auth/social/complete/microsoft-graph/` |
| Azure AD (one tenant) | `SOCIAL_AUTH_AZUREAD_TENANT_OAUTH2_KEY`, `_SECRET`, `_TENANT_ID` | `/api/1/auth/social/complete/azuread-tenant-oauth2/` |
| Auth0 | `SOCIAL_AUTH_AUTH0_DOMAIN`, `SOCIAL_AUTH_AUTH0_KEY`, `SOCIAL_AUTH_AUTH0_SECRET`, optional `SOCIAL_AUTH_AUTH0_GROUPS_CLAIM` | `/api/1/auth/social/complete/auth0/` |
| Generic OIDC | `SOCIAL_AUTH_OIDC_OIDC_ENDPOINT`, `SOCIAL_AUTH_OIDC_KEY`, `SOCIAL_AUTH_OIDC_SECRET`, optional `SOCIAL_AUTH_OIDC_NAME`, `SOCIAL_AUTH_OIDC_GROUPS_CLAIM` | `/api/1/auth/social/complete/oidc/` |

Prefix each callback with your public origin, e.g. `https://tabby.example.com/api/1/auth/social/complete/github/`.
Behind a reverse proxy the server builds that origin from `X-Forwarded-Proto` and `X-Forwarded-Host` (or `Host`),
so the proxy must pass them. Provider-specific setup is in the
[deployment guide](docs/DEPLOYMENT.md#oauth-provider-setup).

Generic OIDC works with any OpenID Connect provider (Keycloak, Authentik, Authelia, Dex, Okta…).
`SOCIAL_AUTH_OIDC_OIDC_ENDPOINT` is the issuer URL, the part before `/.well-known/openid-configuration`, and
`SOCIAL_AUTH_OIDC_NAME` sets the button text (default `SSO`). Multi-factor authentication is up to the provider.

# Administration

Staff users get an admin zone at `/admin` (users, roles, duplicate accounts, gateways, audit log). The
same actions are available from the command line:

```
tabby serve [--no-migrate]          run the server
tabby migrate                       bring the schema up to date
tabby user list | show | enable | disable | set-staff | set-pro | set-gateway | regenerate-token
           | unlink | delete-config | delete | duplicates [--dry-run] | merge | email-index
tabby gateway list | add | edit | enable | disable | rm
tabby role list | add | edit | rm | rule add|rm | grant | revoke | explain
tabby audit [--since 7d]
```

`tabby <command> --help` lists the options. In Docker: `docker compose exec tabby tabby <command>`.

# Development setup

Requirements: Rust (stable, edition 2024) with the `wasm32-unknown-unknown` target,
[cargo-leptos](https://github.com/leptos-rs/cargo-leptos) 0.3, and [Bun](https://bun.sh).

```shell
rustup target add wasm32-unknown-unknown
cargo install --locked cargo-leptos@0.3.13
```

Put `DATABASE_URL=sqlite:///tabby.sqlite3` and `DEBUG=1` (or a `SECRET_KEY`) in `.env` at the repo root, then:

```shell
git submodule update --init         # vendor/tabby: the Tabby app's sources
bun run --cwd webapp build          # the app, into public/tabby-app/ (or `dev` to rebuild on change)
bun install --cwd bridge
bun run --cwd bridge build          # or `watch`, in its own terminal
cargo leptos watch                  # server, WASM and CSS with live reload
```

## Building the Tabby app

The terminal at `/terminal` is the [Tabby desktop app's](https://github.com/SilentSpud/tabby) Solid UI with a web
platform (`webapp/src/platform/`) in place of Tauri: config comes from the server through the page's bridge, and
connections go through the connection gateway. `webapp/` builds it from the `vendor/tabby` submodule with Tabby's own
Vite config into `public/tabby-app/` (served at `/tabby-app/`), and writes `public/tabby-app/version.json`, the version
`/api/1/versions` reports. The submodule's commit is the app version this server ships; to update it:

```shell
git -C vendor/tabby fetch && git -C vendor/tabby checkout <commit>
bun run --cwd webapp build && bun run --cwd webapp test
git add vendor/tabby
```

`TABBY_SRC=<path>` builds from another checkout instead (e.g. `../tabby` while working on both).

SSH runs in the browser: the build compiles the desktop app's Rust SSH client (`crates/tabby-ssh-web` in the Tabby
sources) to WebAssembly with `webapp/scripts/ssh-wasm.mjs`, which `build` and `dev` run first. It needs the
`wasm32-unknown-unknown` Rust target, clang (ring's C code is compiled for wasm32), `wasm-bindgen-cli` at the version
that crate pins (`cargo install wasm-bindgen-cli --version <x> --locked`; the script says which) and, optionally,
`wasm-opt` from binaryen. `TABBY_SSH_WASM=<dir>` uses a prebuilt one instead. `typecheck` and `test` don't need it.

Checks, as CI runs them:

```shell
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
bun run --cwd bridge typecheck && bun test --cwd bridge
```

# Translations

The UI's text lives in `crates/app/locales/`, one YAML file per locale, read at compile time by
[rust-i18n](https://github.com/longbridge/rust-i18n). `en.yml` is the English source; the other files use the
desktop app's codes (`de-DE.yml`, `pt-BR.yml`, ...) and hold only the keys they translate. A missing key falls back
to English.

* **Edit or add a translation**: copy the key from `en.yml` into the locale's file, under the same nesting, and keep
  every `%{placeholder}`. Add the file if the locale has none yet.
* **Add a UI string**: put it in `en.yml`, grouped by area, and render it with `tr!("area.key")` (or
  `tr!("area.key", name = value)`). `cargo test -p tabby-app` fails when a used key is missing from `en.yml`, or a
  translation has a key or placeholders English doesn't.
* **Add a language**: add its code and native name to `LANGUAGES` in `crates/app/src/i18n.rs`.
* **Seed from the desktop app**: `python3 scripts/seed_translations.py` copies a translation from the app's JSON
  catalogs (`vendor/tabby/locale/*.json`) wherever the English text is exactly one of their keys. Keys already in a locale file are
  kept, so it is safe to re-run.

The server picks the locale from the `tabby-lang` cookie (set by the language menu in Settings), else the browser's
`Accept-Language`, else `en-US`, and writes it into `<html lang>`, which the browser side reads back so hydration
renders the same text.

# Security

* SSH connections are end to end: the SSH client runs in your browser, so keys, passwords and the session's
  plaintext never reach Tabby Web or the gateway, which only relays the encrypted stream. Host keys are verified
  against the known hosts in your config. Agent authentication, agent and X11 forwarding, port forwarding and proxy
  commands need the desktop app.
* SSH and Telnet traffic passes through a connection gateway. It's encrypted in transit, and Tabby Web verifies the
  gateway's certificate and hostname before handing it a token. A compromised gateway can still read Telnet
  traffic, and see which hosts you connect to.
* You can reduce that risk by [hosting your own gateway](https://github.com/Eugeny/tabby-connection-gateway), or
  your own copy of Tabby Web altogether.
