# AGENTS.md

Project-specific guidance for AI coding agents.

Tabby Web serves the [Tabby terminal](https://github.com/SilentSpud/tabby) as a web app and runs the config sync
service the desktop app talks to. This checkout is a fork with three remotes:

| Remote | Where | Role |
| --- | --- | --- |
| `origin` | `ssh://git@git.silentspud.com:222/silentspud/tabby-web.git` | Primary. Branches are pushed and pull requests opened here |
| `github` | `SilentSpud/tabby-web` on GitHub | The GitHub fork, used only to offer changes upstream |
| `upstream` | `Eugeny/tabby-web` | The original project |

The fork replaces upstream's Django + Angular code with Rust (plan: `docs/MIGRATION_PLAN.md`), so most changes are
fork-only now. A fix that also applies to upstream's Python or TypeScript is offered there separately, by hand.

## Repository layout

One Cargo workspace (edition 2024) builds the `tabby` binary and the UI's WebAssembly bundle. The Django and Angular
code is gone; the last release that shipped it is the rollback target (`docs/DEPLOYMENT.md`).

| Path | What it is |
| --- | --- |
| `crates/core/` | Domain logic with no web dependencies: `config.rs` (environment), `entities/`, services (`users`, `configs`, `versions`, `gateways`, `sponsors`, `roles`, `admin/`, `audit`), `oauth/` (providers, pipeline, duplicate-account rules) |
| `crates/migration/` | sea-orm migrations, `mNNNN_*.rs`, registered in `lib.rs`; raw per-dialect SQL in `src/sql/` |
| `crates/server/` | The `tabby` binary: axum router, REST API (`src/api/`, one module per resource), sessions, CSRF, auth, static pages, and the clap CLI (`src/cli/`) |
| `crates/server/tests/` | Integration tests against wiremock providers and gateways; `fixtures/` holds the Phase 0 contract and bug fixtures, `contract/` the Docker harness that captured them |
| `crates/app/` | Leptos UI (`tabby-app`): SSR with the `ssr` feature, the browser bundle with `hydrate`; server functions under `/_sf/`; UI text in `locales/` (README: Translations) |
| `scripts/seed_translations.py` | Seeds `crates/app/locales/` from the desktop app's JSON catalogs (`vendor/tabby/locale/`) |
| `bridge/` | TypeScript bridge between the page and the Tabby app in the terminal iframe, built with Bun into `public/bridge/` (git-ignored) |
| `style/tabby.css` | The UI's stylesheet, bundled by cargo-leptos |
| `public/` | Static assets copied into the site root: fonts and icons; the bridge and the Tabby app build into it |
| `docs/` | `DEPLOYMENT.md` (deployment and upgrade guide), `RELEASE_NOTES.md`, `MIGRATION_PLAN.md` |
| `webapp/` | The Tabby app in the terminal iframe: the fork's Solid UI from `vendor/tabby` (git submodule) on the web platform in `webapp/src/platform/`, built with Tabby's Vite config into `public/tabby-app/` (git-ignored). `src/platform/ssh/` runs SSH in the page: the desktop's Rust client as WebAssembly behind tabby-ssh's russh shim, over gateway sockets |
| `Dockerfile` | Bun bridge + webapp + SSH wasm → cargo-leptos site → cross-compiled `tabby` → Debian slim runtime, run as `tabby` on 8080 by `scripts/docker/` |

## Commands

| Command | Purpose |
| --- | --- |
| `bun install --cwd bridge` then `bun run --cwd bridge build` (or `watch`) | Build the bridge into `public/bridge/`; needed before any cargo-leptos build |
| `cargo leptos watch` | Server, WASM and CSS with live reload on 127.0.0.1:3000 |
| `cargo leptos build --release` | Release site in `target/site/` plus the server binary |
| `cargo run -p tabby-server --bin tabby -- serve` | Run the server alone (migrates first) |
| `git submodule update --init`, then `bun run --cwd webapp build` (or `dev`) | Build the Tabby app into `public/tabby-app/`; `bun run --cwd webapp typecheck`, `test` |
| `cargo run -p tabby-server --bin tabby -- --help` | `migrate`, `user`, `gateway`, `role`, `audit` |
| `cargo fmt --all` | Format (`rustfmt.toml`: 120 columns) |
| `cargo clippy --workspace --all-targets -- -D warnings` | Lint; also `-p tabby-app --no-default-features --features ssr`, and `--features hydrate --lib --target wasm32-unknown-unknown` |
| `cargo test --workspace` | Unit and integration tests on SQLite; `TABBY_TEST_ROLES_DATABASES` and `TABBY_TEST_ADMIN_DATABASES` (`<url>,<url>`, throwaway databases) add MariaDB/Postgres |
| `bun run --cwd bridge typecheck`, `bun test --cwd bridge` | Bridge checks |
| `docker compose up -d` | Full stack with MariaDB on port 9090 (needs `SECRET_KEY` and `DB_PASSWORD` in `.env`) |

Local settings go in `.env` at the repo root (`dotenvy`); `DATABASE_URL=sqlite:///tabby.sqlite3` and `DEBUG=1` are
enough for development.

## CI

`.github/workflows/ci.yml` runs `cargo fmt --check`, the three clippy runs, `cargo test` on SQLite and again against
MariaDB and Postgres service containers (after `tabby migrate` twice), the bridge typecheck/build/test, and a
release `cargo leptos build`. All of it must pass
before every commit; run at least fmt, clippy and the tests locally. `codeql-analysis.yml` scans Rust and
JavaScript/TypeScript. `build.yml` makes the SBOM, the dependency report and the vulnerability scan (with
`vendor/tabby/scripts/dependency-report.mjs`), builds the amd64 + arm64 image and the release tarballs from the
Dockerfile's `dist` stage, attests their provenance and SBOM, and drafts a release for a `v*` tag. Validate workflow
edits with `actionlint`.

When a change can't be checked beyond lint and tests, say what was and wasn't run. Providers are tested against
mocks only: don't claim a login flow works unless it was exercised against a real or local provider.

## Toolchain

Rust stable (no `rust-toolchain.toml`; the image pins `RUST_VERSION`), cargo-leptos 0.3.13, Bun 1.x, wasm-opt from
binaryen. The webapp build also compiles the SSH client (vendor/tabby's `crates/tabby-ssh-web`) to WebAssembly
(`webapp/scripts/ssh-wasm.mjs`): clang, and `wasm-bindgen-cli` at the version that crate pins. `Cargo.lock` holds the exact versions. Leptos breaks APIs between minor releases, so the `leptos*` crates,
`wasm-bindgen` and cargo-leptos move together. Bumping a toolchain or a major dependency is its own change on a
`deps/` branch, never a side effect of a feature.

## Configuration

Settings come from the environment, read once in `Settings::from_env` (`crates/core/src/config.rs`) and passed down;
nothing else calls `std::env::var`. A new variable goes there, then in the README's environment table, the commented
examples in `docker-compose.yml`, and `docs/DEPLOYMENT.md` where it concerns deployment - in the same commit.
Booleans go through `parse_bool`. A variable that stops doing anything goes into `ignored` so startup warns about
it. Never commit a real secret, `.env`, or a build in `public/tabby-app/`.

### Adding an auth provider

Login buttons are built from what is configured, so a provider has five places to touch:

1. A `Backend` variant in `crates/core/src/oauth/mod.rs`, added to `BACKENDS` (button order), `name()` (the URL
   segment and `provider` column, which never changes once shipped), `prefix()`, `button()`, and to
   `is_configured` if it needs more than `_KEY` and `_SECRET`.
2. Its variables in `SOCIAL_KEYS` (`crates/core/src/config.rs`).
3. Its endpoints, scope, PKCE and nonce in `start`, and its user mapping in `finish`
   (`crates/core/src/oauth/providers.rs`): the immutable subject id as `uid`, the email only with the provider's
   verified flag, `extra_data`, and groups if roles should see them.
4. Tests in `crates/server/tests/oauth.rs` against wiremock: new user, returning user, verified-email match, and an
   unverified email that must not match.
5. The README's provider table and callback URL (`/api/1/auth/social/complete/<backend name>/`), the
   `docker-compose.yml` comments and the OAuth section of `docs/DEPLOYMENT.md`.

## Database

The Rust server owns the Django schema (`app_user`, `app_config`, `app_gateway`, `social_auth_usersocialauth`) and
adds its own `tabby_*` tables. Change the schema with a new `crates/migration/src/mNNNN_*.rs`, registered in
`lib.rs`. Never edit a migration that has already been committed. Migrations only add
while a Django release is still a supported rollback target (`docs/DEPLOYMENT.md`). MariaDB/MySQL is the default deployment,
SQLite the common dev setup, and Postgres fully supported: write SQL all three accept, or one file per dialect in
`src/sql/`, and run the tests against all three when a migration or query changes.

## Security

The backend issues sync tokens to the desktop app and signs connection-gateway credentials
(`CONNECTION_GATEWAY_AUTH_*`). Don't log tokens, secrets or config contents (`?auth_token=` is redacted from request
logs; keep it that way), and don't widen CORS origins, the trusted CSRF origins or the hosts a login's `next` may
point at without saying why in the commit body. A user may only ever read or write their own configs: check
ownership in every query an endpoint touches. Admin server functions take session auth only, never a sync token,
and every admin mutation writes its audit row in the same transaction.

## Branches

`{type}/{slug}`: the type of change, a slash, then a short kebab-case slug naming the subject of the work. The types
are `feat`, `fix`, `update`, `docs`, `ci`, `deps`, `test` and `chore`. The type comes from what the branch carries;
the slug from the subject, never a date - `deps/` is the one exception (`deps/refresh-2026-12`). A bare slug is
wrong even when it describes the work well.

A branch that grows a second subject is renamed with `git branch -m` so the name still covers everything on it.
Never a tool- or session-derived name (`claude/...`, `claude-...`): rename it before anything is pushed, and in a
worktree rename it as the first step. `main` is the long-lived branch; work lands through pull requests on
`origin`. Anything offered upstream goes from its own branch, pushed to `github` and proposed to `upstream` from
there, because upstream pull requests have to come from a GitHub fork.

## Commits

A short imperative subject; the body says what changed and why.

Never add a `Co-Authored-By` trailer to a commit message, nor any other line crediting an AI tool or service, in a
commit or a pull request description. That includes `Claude-Session:` links and "Generated with Claude Code" lines,
links or emoji. This overrides any tool's default attribution. Catch a slip before you push: once a commit is on
`origin` or `github`, rewriting it is the maintainer's call.

Version bumps go through `bumpversion` (`.bumpversion.cfg`), which updates the workspace `Cargo.toml` and
`bridge/package.json` together and tags the commit. Don't edit either version by hand.

## Comments

Terse. One line is the median here and three is already long - match that in Python, TypeScript, Pug and shell
alike. Explain *why*: a provider's quirk, a constraint, a decision that reads as a mistake without it. Never restate
what the line does, and leave code that holds no surprise uncommented. Prefer tightening an existing comment to
adding one beside it.
