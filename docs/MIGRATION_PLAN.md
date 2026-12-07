# Migration plan: Rust backend + Leptos UI

Status: implemented, 2026-12-07. Phases 0–2 are on `feat/rust-backend`; Phase 3's code removal is on
`chore/remove-django-angular`, to land one release after the cutover. What still needs a person is in
`docs/USER_TESTING.md`. The sections below are the plan as decided; the release notes and `AGENTS.md` describe what
shipped where the two differ.

Revision 4: the open decisions are made (§8), and connection limits become a roles system (§3.9).

Revision 3: the UI moves to Leptos with full SSR from the same Rust binary, instead of SolidJS. The only
TypeScript left is the small bridge to the Tabby app in the terminal iframe, built with Bun. The backend now ships
first, serving the existing Angular build. Revision 2 added the web admin zone alongside the CLI, replaced RxJS
with plain WebSocket emitters, dropped Bootstrap for hand-written CSS that keeps the TUI feel, listed the bug fixes
(§3.6, §4.6) and set out the duplicate-account strategy (§3.4).

Goal: replace the Django backend and the Angular 12 frontend with one Rust project: an axum server that also
server-renders a Leptos UI, keeping the **TUI look and feel** (the CSS itself is free to change) and **no breaking change for existing deployments**: same
URLs, same JSON shapes, same environment variables, same database rows, same OAuth callback URLs, and sync tokens
the desktop Tabby app already holds keep working.

This is a fork-only change. It cannot be offered upstream as-is, and it retires the pinned toolchain section of
`AGENTS.md` (Node 12 / Python 3.7), which must be rewritten in the same PR that lands the cutover.

---

## 1. What exists today

### 1.1 Backend surface (everything the Rust service must reproduce)

| Route | Method | Auth | Behaviour |
| --- | --- | --- | --- |
| `/`, `/login`, `/app`, `/about`, `/about/features` | GET | – | Redirect to `FRONTEND_URL` if set, else serve `index.html` from the static root |
| `/terminal` | GET | – | `terminal.html` + `Content-Security-Policy: frame-ancestors 'self' https://tabby.sh;` + `X-Frame-Options: SAMEORIGIN` |
| `/demo` | GET | – | `demo.html` + same CSP + `X-Frame-Options: ALLOW-FROM https://tabby.sh` |
| `/static/*` | GET | – | Built frontend (WhiteNoise) |
| `/app-dist/<version>/<path>` | GET | – | Local storage: stream the file (404 if missing). Remote storage: 302 to the object URL |
| `/api/1/auth/providers` | GET | – | `[{id, name, icon, cls}]` for every configured provider (rules in `auth.py`) |
| `/api/1/auth/logout` | POST | session | Flush session, `null` body |
| `/api/1/auth/social/login/<backend>/` | GET | – | Start OAuth (social_django). Frontend links omit the trailing slash, Django's `APPEND_SLASH` redirects |
| `/api/1/auth/social/complete/<backend>/` | GET/POST | – | OAuth callback; **these URLs are registered at every provider and must not change** |
| `/api/1/user` | GET, PUT | session/token | `{id, username, active_config, custom_connection_gateway, custom_connection_gateway_token, config_sync_token, is_pro, is_sponsor, github_username}`; 403 `{"detail": …}` when anonymous |
| `/api/1/configs` | GET, POST | session/token | Owner-scoped list / create. `name` optional, defaults to `Unnamed config (YYYY-MM-DD)` |
| `/api/1/configs/<id>` | GET, PUT, PATCH, DELETE | session/token | Owner-scoped. Fields: `id, user, name, content, last_used_with_version, created_at, modified_at` |
| `/api/1/versions` | GET | – | `[{version, plugins}]` from `APP_DIST_STORAGE` directories, excluding `tabby-web-container`/`tabby-web-demo`; cached 60 s |
| `/api/1/gateways/choose` | POST | – | Shuffle enabled gateways, open mTLS websocket to `wss://host:admin_port`, send `{"_":"authorize-client","token":<hex32>}`, return gateway fields + `url` + `auth_token`; 503 `no_gateways` when none answer |
| `/admin/` | – | staff | Django admin: users (incl. custom gateway fields, `force_pro`), configs, gateways |
| `/go/<key>` | GET | – | Only in the Node SSR server: three hard-coded wiki redirects |

Cross-cutting behaviour:

- **TokenMiddleware**: `Authorization: Bearer <config_sync_token>` or `?auth_token=` logs the request in as that
  user without persisting a session, without setting cookies, and with CSRF disabled. This is how the desktop app
  syncs; it is the one contract that must survive bit-for-bit.
- **CSRF**: cookie `XSRF-TOKEN` (not HttpOnly), header `X-XSRF-TOKEN`; DRF only enforces it for session-
  authenticated unsafe requests (anonymous `POST /gateways/choose` passes without it).
- **CORS / split deployment**: when `FRONTEND_URL` or `CORS_EXTRA_URL` is set: allowed origins
  `[that URL, https://tabby.sh]` with credentials, a fixed header allow-list, cookie domain from the URL,
  `SameSite=None`, `Secure` when https, CSRF trusted origins incl. `BACKEND_URL`.
- **Sponsors**: GitHub GraphQL `viewer.sponsorshipsAsSponsor` paged one node at a time with the user's stored
  GitHub access token; result cached 30 s per user. `is_pro = force_pro || no GITHUB_ELIGIBLE_SPONSORSHIPS || sponsor`.
- **GAMiddleware**: server-side Universal Analytics pageviews via `pyga` for `/` and `/app` when `GA_ID` is set.
- **`add_version` command**: downloads ten `tabby-*` packages for a version from `NPM_REGISTRY`, extracts each
  tarball's `package/` dir, replaces `APP_DIST_STORAGE/<version>` wholesale.
- **Storage**: `fsspec`, so `file://` plus anything fsspec supports; the published image is built with `gcsfs`
  (`EXTRA_DEPS=gcsfs`), so `gs://` is in real use.
- **Databases**: `dj_database_url` — MySQL/MariaDB (default), SQLite (dev), Postgres (`psycopg2-binary` is
  installed in the image).

Dead code to drop rather than port: `GatewayConnection` in `gateway.py` (unused), the `GatewayConnection`-style
`localhost:9000` URL, the Django `ModelBackend`/password validators (no password login exists).

### 1.2 Database schema (owned by Django today)

| Table | Columns that matter |
| --- | --- |
| `app_user` | Django `AbstractUser` columns (`password`, `last_login`, `is_superuser`, `username` unique, `first_name`, `last_name`, `email`, `is_staff`, `is_active`, `date_joined`) + `active_config_id` (FK, SET NULL), `active_version`, `custom_connection_gateway`, `custom_connection_gateway_token`, `config_sync_token`, `force_pro`, `created_at`, `modified_at` |
| `app_config` | `id`, `user_id` (FK, CASCADE), `name`, `content` (text, default `{}`), `last_used_with_version` (32), `created_at`, `modified_at` |
| `app_gateway` | `id`, `host`, `port` (1234), `admin_port` (1235), `enabled`, `secure` |
| `social_auth_usersocialauth` | `id`, `provider`, `uid`, `user_id`, `extra_data` (JSON; native JSON on MySQL/Postgres, text on SQLite), `created`, `modified` |
| `django_session` | Replaced (see §3.3) |
| `app_user_groups`, `app_user_user_permissions`, `auth_*`, `django_admin_log`, `django_content_type`, `django_migrations`, `social_auth_*` (other) | Left in place, unused by Rust |

### 1.3 Frontend

Angular 12 + webpack + Pug templates, three entry points:

- `index` — the Angular app. Routes: `''` → `MainComponent` (lazy `app` chunk), `app` → redirect `/`, `login` →
  `LoginComponent` (lazy `login` chunk).
  - `MainComponent`: 64 px sidebar (logo, config/settings/login/logout buttons), terminal `<iframe>` and four
    warning alerts. Owns the iframe connector handshake.
  - `ConfigModalComponent`, `SettingsModalComponent`, `UpgradeModalComponent`, `ConnectionListComponent`.
  - Services: `LoginService` (GET `/api/1/user`), `ConfigService` (configs, versions sorted by semver, active
    config/version, anonymous temporary configs), `CommonService` (backend URL from the
    `x-tabby-web-backend-url` meta tag), `AppConnectorService` + `SocketProxy` (the object handed to the Tabby app).
  - HTTP interceptors: prefix `/…` URLs with the backend URL + `withCredentials`, attach `X-XSRF-TOKEN`.
- `terminal` — framework-free loader running inside the iframe: asks the parent for `__connector__`, loads
  `tabby-web-container` and plugins from `app-dist`, bootstraps Tabby.
- `demo` — framework-free demo connector pointed at `api.tabby.sh` (upstream-specific).

Plus a Node/Express Angular Universal SSR server (`build:server`, `src/server.ts`) shipped as the `frontend`
Docker stage; it renders `index`, serves `/static`, `/terminal`, `/demo`, `/go/*`.

Styling: Bootstrap 5 SCSS with a custom dark theme (`theme/vars.scss`, `theme/index.scss`), Source Sans Pro /
Source Code Pro, FontAwesome 5 via `angular-fontawesome`, ng-bootstrap modal + dropdown. Component SCSS uses
Angular's emulated encapsulation and `:host`.

Unused dependencies (no imports in `src`): `three`, `vanta`, `ngx-toastr`, `js-yaml`, `deepmerge`,
`@fontsource/fira-code`, `ngx-image-zoom` (imported, never used in a template), `NgbTooltipModule`, `NgbNavModule`.

---

## 2. Target architecture

One Cargo workspace builds one server binary that holds the REST API, the OAuth flow, the CLI and the server-
rendered Leptos UI, plus one WebAssembly bundle that hydrates the UI in the browser. The only JavaScript left is the
bridge between the page and the Tabby app inside the terminal iframe (§4.4), built with Bun.

```
tabby-web/
├── Cargo.toml              # workspace; [profile.wasm-release] for the client bundle
├── crates/
│   ├── core/               # domain: config, db entities, services (users, configs, gateways, versions, admin),
│   │                       # auth (sessions, tokens, CSRF, OAuth pipeline), storage, sponsors, gateway client
│   ├── migration/          # sea-orm-migration
│   ├── app/                # Leptos UI: components, routes, server functions; features `ssr` / `hydrate`
│   │   └── src/  lib.rs  shell.rs  main_view.rs  dialogs/  login.rs  admin/  ui/ (Dialog, Menu, Icon)  bridge.rs
│   └── server/             # bin `tabby-web`: axum router (REST /api/1, OAuth, static, /terminal, /demo, /go,
│                           # leptos_axum routes, server-function handler), clap CLI
├── bridge/                 # TypeScript, Bun: terminal.ts, demo.ts, connector.ts, emitter.ts (§4.4)
│   └── package.json, bun.lock, tsconfig.json, eslint.config.js
├── style/                  # tokens.css, app.css, admin.css (§4.1)
├── public/                 # favicon, logo.svg, fonts (woff2), terminal.html, demo.html
└── backend/, frontend/     # Django + Angular, deleted one release after cutover
```

`core` has no web or UI dependencies, so the REST handlers, the server functions and the CLI all call the same
service functions and can't drift.

### 2.1 Rust crates

| Concern | Choice | Why |
| --- | --- | --- |
| HTTP | `axum` + `tokio` + `tower-http` (`ServeDir`, `CorsLayer`, `SetResponseHeader`, compression, tracing) | De-facto standard; tower layers map 1:1 onto the Django middleware stack |
| DB | `sea-orm` (+ `sea-orm-migration`) over sqlx | One entity layer for MySQL, SQLite **and** Postgres, which `sqlx::Any` handles poorly; migrations work on all three |
| Sessions | `tower-sessions` with a small custom `SessionStore` on the SeaORM connection (one `tabby_session` table) | Avoids a second pool per backend; ~100 lines |
| OAuth | `oauth2` for GitHub / GitLab / Microsoft Graph; `openidconnect` for Google, Azure AD tenant, Auth0, generic OIDC | Discovery + ID-token validation for the OIDC ones |
| Outbound HTTP | `reqwest` (rustls) | npm registry, GitHub GraphQL, provider userinfo |
| Gateway WS | `tokio-tungstenite` + `rustls` client-cert config | mTLS to the gateway admin port |
| Storage | `object_store` (local, GCS, S3) | Replaces fsspec; signed URLs for the remote redirect |
| Archive | `flate2` + `tar` | Replaces shelling out to `tar` |
| Cache | `moka` | 60 s versions cache, 30 s sponsor cache |
| Semver | `semver` | Validates `add-version` input and sorts versions server-side (newest first) for the UI |
| CLI / env | `clap`, `dotenvy` | `.env` at repo root, same as `python-dotenv` |
| Logging | `tracing`, `tracing-subscriber` | Never log tokens or config content (AGENTS.md) |
| Tests | `axum-test` or `tower::ServiceExt::oneshot`, `wiremock` for providers/npm/GitHub, `insta` for JSON snapshots | |

Pin exact versions in the workspace `Cargo.toml` at the start of Phase 1 and commit `Cargo.lock`.

### 2.2 UI stack

| Concern | Choice | Replaces |
| --- | --- | --- |
| Framework | `leptos` 0.8 with `ssr` (server) and `hydrate` (client) features, `leptos_axum`, `leptos_router`, `leptos_meta` | Angular 12 + Universal |
| Build | `cargo-leptos` (server binary + WASM + CSS in one command, `watch` for dev); `wasm-release` profile with `opt-level = "z"`, `lto`, `codegen-units = 1`; `wasm-opt` | webpack + `@ngtools/webpack` |
| Data | Server functions (`#[server]`) for everything the UI does, under their own prefix `/_sf/` so they never collide with `/api/1/`; `Resource` + `<Suspense>` for loading | `HttpClient` + interceptors |
| Shared types | `serde` structs in `core` used by the REST API, server functions and components | `api.ts` duplicated by hand |
| Styles | Plain CSS from `style/` bundled by cargo-leptos; tokens from today's theme (§4.1); component classes prefixed per view (`main-`, `dlg-`, `adm-`) | Bootstrap 5 SCSS, Sass |
| Dialogs / menus | Native `<dialog>` (`HtmlDialogElement::show_modal` via `web-sys`) and the `popover` attribute | ng-bootstrap modal and dropdown |
| Icons | `Icon` component drawing FontAwesome Free path data (the ~20 icons used, copied into `icons.rs` with the CC BY 4.0 attribution) as inline `<svg>` | `angular-fontawesome` |
| Browser APIs | `web-sys` / `wasm-bindgen` / `gloo-timers` (clipboard, storage, timers, `postMessage`) | Angular CDK |
| Fonts | Source Sans 3 and Source Code Pro woff2 files in `public/` | npm font packages |
| Bridge | TypeScript built with `bun build` into `public/bridge/*.js` (§4.4) | `terminal.ts`/`demo.ts` webpack entries |
| Package manager | Bun, only for `bridge/` and the Playwright tests (`bun.lock` committed) | Yarn 1 |
| Lint | `cargo clippy` on `app` with `--features ssr` and `--features hydrate` separately; ESLint 9 + `tsc --noEmit` for `bridge/` | ESLint 7 |
| Dropped | Angular, zone.js, core-js, rxjs, `buffer`, `semver` (sorting moves server-side, `semver` crate), Bootstrap, Sass, Universal/Express/throng/domino, pug, all webpack loaders, the unused deps in §1.3 | |

Leptos rules that shape the port: code touching `window`, `localStorage`, the iframe or `postMessage` runs only in
the browser (`Effect::new`, which never runs during SSR, or `#[cfg(feature = "hydrate")]`); anything the server
renders must render identically on the client or hydration fails, so nothing reads browser state while rendering;
server functions read the session through `leptos_axum::extract`. Leptos has broken APIs between minor releases,
so the version is pinned and upgrades are their own `deps/` change.

---

## 3. Backend design decisions

### 3.1 Keep the Django schema, take over ownership

The Rust service reads and writes the **existing tables** under their existing names, so an upgrade is: stop the
Django container, start the Rust one against the same `DATABASE_URL`.

- Migration `m0001_adopt_django_schema` is idempotent: if `django_migrations` shows `app.0006_config_name`
  applied, it only records itself; on an empty database it creates `app_user`, `app_config`, `app_gateway`,
  `social_auth_usersocialauth` with Django-identical columns, types and constraints (so a future rollback to Django
  remains possible during the transition window).
- `m0002_sessions` creates `tabby_session` (id, data, expiry).
- Later migrations (e.g. a unique index on `config_sync_token`, see §3.6) are new files; never edit an applied one.
- New users get `password = "!" + 40 random chars` (Django's unusable-password form), `is_staff = is_superuser = false`,
  `is_active = true`, `date_joined = now`, `config_sync_token = 128 hex chars` (`secrets.token_hex(64)` parity).
- Timestamps: write UTC; serialize like DRF (`2026-12-07T10:11:12.123456Z`).
- `extra_data` read as JSON whether stored as native JSON or text.

`DATABASE_URL` parsing must accept `dj_database_url` forms: `mysql://`, `mariadb://`… (map to `mysql://`),
`postgres://`/`postgresql://`/`pgsql://`, and `sqlite:///relative` / `sqlite:////absolute` (translate to SeaORM's
`sqlite://` form with `?mode=rwc`). Unit-test every form.

### 3.2 Configuration

Read the same variables (`DATABASE_URL`, `PORT`, `DEBUG`, `FRONTEND_URL`, `BACKEND_URL`, `CORS_EXTRA_URL`,
`SESSION_COOKIE_DOMAIN`, all `SOCIAL_AUTH_*`, `CONNECTION_GATEWAY_AUTH_*`, `GITHUB_ELIGIBLE_SPONSORSHIPS`,
`GITHUB_SPONSORS_MIN_PAYMENT`, `APP_DIST_STORAGE`, `NPM_REGISTRY`, `FRONTEND_BUILD_DIR` during Phase 1). Changes:

- `SECRET_KEY` new name; `DJANGO_SECRET_KEY` still accepted. Refuse to start with the `django-insecure` default
  unless `DEBUG` is set.
- `DEBUG` parsed properly — today `bool(os.getenv("DEBUG"))` makes `DEBUG=False` **true** (the shipped
  `docker-compose.yml` sets exactly that). Decide explicitly: parse `1/true/yes`; document the behaviour change.
- `GA_ID`, `GA_DOMAIN`: Universal Analytics was shut down in 2023, so the middleware is a no-op today. Drop it;
  log a warning if the variables are set.
- `DOCKERIZE_ARGS`: drop `dockerize`; the server retries the DB connection with backoff for up to 60 s.
- Config files for `CONNECTION_GATEWAY_AUTH_*` must exist at startup (same check as today).

### 3.3 Sessions and authentication

- Session cookie `sessionid`, `HttpOnly`, **`SameSite=Lax`** (tower-sessions defaults to `Strict`, which would drop
  the cookie on the provider → callback redirect and break OAuth state checks), `Secure`/`Domain`/`SameSite=None`
  following the same `FRONTEND_URL` rules as `settings.py`. Two-week expiry like Django.
- Existing Django sessions are **not** migrated (decoding them needs Django's signing scheme and pickling rules).
  Cutover logs every browser out once; sync tokens are unaffected. Call this out in release notes.
- `AuthUser` extractor: Bearer token → `?auth_token=` → session, in that order of precedence matching the
  middleware (header wins over query). Token-authenticated requests never create or touch a session and never set
  cookies (wrap the response layer to strip `Set-Cookie`).
- CSRF: double-submit. Set `XSRF-TOKEN` (readable) on any GET that lacks it; on POST/PUT/PATCH/DELETE with a
  session-authenticated user require header `X-XSRF-TOKEN` == cookie and, for cross-origin requests, an `Origin`
  in the trusted list. Token-authenticated and anonymous requests are exempt (DRF parity).

### 3.4 OAuth / social login

Port the `social_core` pipeline that `settings.py` configures, per provider:

1. `GET /api/1/auth/social/login/{backend}` and `…/{backend}/` — store `state` (+ PKCE verifier, OIDC nonce, and
   the `next` param if its host is allowed) in the session; 302 to the provider.
2. `GET|POST /api/1/auth/social/complete/{backend}/` — verify state, exchange code, fetch user details.
3. Pipeline, in social_core order: `social_uid` → find `(provider, uid)` row → if none and a user is **already
   logged in**, link to them (this is how Settings → "Connect a GitHub account" works) → else `associate_by_email`
   (exactly one user with that email; more than one is an error) → else create user with social_core's username
   rules (cleaned, max 150, uniquified with a hash suffix) → save/refresh `extra_data` (`access_token`, `login` for
   GitHub, `id_token` for Auth0, `expires`, `token_type`, `auth_time`) → update `first_name`/`last_name` (social_core
   protects `email`, so a changed provider email never reaches `app_user`). Full rules, per provider, are in
   `crates/server/tests/fixtures/oauth/social-core-rules.md`.
4. Log in (cycle session id), redirect to `next` or `LOGIN_REDIRECT_URL` (`FRONTEND_URL` or `/`).

#### Preventing duplicate accounts

Today the `uid` each backend stores comes from social_core's per-backend rule. If Rust derives it any other way,
every existing user who logs in gets a second, empty account. Matching the old rule alone isn't enough, because
some of the old rules are poor keys: Google stores the **email** unless `USE_UNIQUE_USER_ID` is set, and an email
can change. The fix has five parts:

1. **Canonical id going forward.** Each provider stores its immutable subject id: GitHub/GitLab numeric `id`,
   Google `sub`, Microsoft Graph `id`, Azure AD tenant `sub`, Auth0 and generic OIDC `sub`. Azure AD keeps `sub`
   rather than moving to `oid`: `sub` is what existing rows hold, and nothing maps one to the other. Generic OIDC has
   no legacy rows at all, because it has never worked on the locked dependencies (B14).
2. **Legacy lookup with rewrite.** Phase 0 records social_core's rule per backend from the version in
   `backend/poetry.lock`. At the callback, look up `(provider, canonical_uid)`. If that misses, look up
   `(provider, legacy_uid)` (for Google, the email). On a hit, rewrite that row's `uid` to the canonical id in the
   same transaction. Each user migrates silently on their first login after cutover, and nobody gets duplicated.
3. **Verified-email association only.** social_core's `associate_by_email` trusts whatever email the provider
   returns. That causes duplicates when it misses, and allows account takeover when an attacker controls an
   unverified address at a provider that hands it back. Associate only when the provider asserts the email is
   verified: GitHub's `/user/emails` `verified` + `primary`, the OIDC `email_verified` claim, GitLab's confirmed
   email. Compare case-insensitively after trimming. More than one match → refuse and show "contact your
   administrator" instead of guessing.
4. **Hard constraint.** Keep `UNIQUE(provider, uid)` (social_django already declares it; the adopt migration
   asserts it exists and creates it if not), and add a unique index on `lower(email)` for non-empty emails only
   after the merge below has cleaned up existing collisions.
5. **Clean up what already exists.** `tabby-web user duplicates` lists candidate pairs (same verified email, or
   same name on the same provider). The admin zone's Merge action moves configs and social links to the survivor,
   points `active_config` at a surviving config, keeps the survivor's sync token (the loser's token is listed so the
   admin can tell that user), deletes the loser and writes an audit entry. A `--dry-run` report runs in the
   Phase 3 upgrade test against the real database before cutover.

Tests: a fixture user per provider created by Django, logged in through Rust against a mocked provider → same
`app_user.id`, row rewritten to the canonical uid, no new rows.

Provider table (`PROVIDER_CONFIG`, `is_provider_configured`, display-name override via `SOCIAL_AUTH_OIDC_NAME`) is
ported as a static Rust table with the same extra-key checks for Auth0, OIDC and Azure tenant. `GITHUB_SCOPE`
(`read:user user:email`) and Auth0 scopes stay. The AGENTS.md "Adding an auth provider" checklist is rewritten
for the Rust layout.

`SOCIAL_AUTH_ALLOWED_REDIRECT_HOSTS = ["*"]` today allows any `next` — an open redirect. Restrict to
`FRONTEND_URL`/`BACKEND_URL` hosts and relative paths, and say so in the commit body.

### 3.5 Endpoints

- **configs**: every query filters `user_id = current user` (AGENTS.md). `POST` ignores `id`, `user`,
  `created_at`, `modified_at` in the body (the frontend's duplicate sends all of them). `PUT` requires `content`
  as DRF does; `PATCH` is partial. Validation errors return DRF's shape `{"field": ["message"]}` with 400.
- **user**: `PUT` accepts the full object the frontend sends and only writes `active_config`,
  `custom_connection_gateway`, `custom_connection_gateway_token` (`config_sync_token`: see §3.6). Reject an
  `active_config` the user doesn't own (DRF currently accepts any config id).
- **versions**: list storage prefixes, 60 s cache, response order = storage listing order (the frontend sorts).
- **gateways/choose**: same shuffle-and-try algorithm, with a 5 s connect timeout per gateway (Python has none,
  so one dead gateway hangs the request). TLS: see bug B4 in §3.6.
- **sponsors**: query each sponsorship's own tier price instead of the account-wide total (bug B7), page 100 at a
  time, cache true and false for 30 s.
- **app-dist**: reject `..`, absolute paths and backslashes in `version` and `path` before touching storage; for
  local storage stream with correct `Content-Type` (JS must be `text/javascript` — the terminal loads it as a
  `<script>`); for remote storage 302 to a signed URL. Add long cache headers (versions are immutable).
- **add-version** CLI: validate the version string against semver before using it in a path; download the ten
  packages concurrently; extract into a temp dir with entry-path checks (no absolute/`..` entries); upload; then
  swap. Keep the package list in one constant shared with the versions endpoint's exclusion list.

### 3.6 Bugs fixed during the port

Found by reading the current code and confirmed in Phase 0: each row has a fixture in
`crates/server/tests/fixtures/bugs/` holding what Django does (`observed`) and what Rust must do (`expected`). B3
and B12 turned out not to be bugs as described; B14 and B15 were found by the capture. Each fix is its own commit
with the reason in the body. Frontend bugs are in §4.6.

| # | Bug today | Fix |
| --- | --- | --- |
| B1 | `/app-dist/<version>/<path>` joins raw URL segments onto local storage, so `..` segments sent by a client that doesn't normalise paths (`curl --path-as-is`) can likely read files outside `APP_DIST_STORAGE`. Phase 0 confirms | Reject `..`, absolute paths, backslashes and NUL in both segments; canonicalise and check the prefix before opening |
| B2 | `DEBUG = bool(os.getenv("DEBUG"))`: the shipped compose file's `DEBUG=False` turns debug **on** | Parse `1/true/yes/on`; release note |
| ~~B3~~ | **Not a bug** (Phase 0): social_core compares hosts literally, so `["*"]` allows no extra host and an outside `next` falls back to `/` | Stricter than social_core, whose check lets `/\evil`, `\evil` and `https:evil` through (Django's redirect encoding is what saves them): a path starting with one `/` and no backslash, or an http(s) URL on this host, `FRONTEND_URL` or `BACKEND_URL`; else the default. The fixture lists each payload |
| B4 | Gateway admin TLS uses `Purpose.CLIENT_AUTH`, so the gateway certificate isn't verified unless `CONNECTION_GATEWAY_AUTH_CA` is set, and the hostname is never checked. Anyone on the path can impersonate a gateway and collect auth tokens | Verify against the CA file if given, otherwise system roots, with hostname checks. `CONNECTION_GATEWAY_TLS_INSECURE=1` keeps old setups running, with a startup warning. Release note |
| B5 | `config_sync_token` is writable through `PUT /api/1/user`, isn't unique, and is compared with `filter().first()` | Read-only in the user API; "Regenerate" in Settings and admin; unique index (the migration regenerates any collisions first); constant-time compare |
| B6 | `PUT /api/1/user` accepts any config id as `active_config`, including other users' | Ownership check (AGENTS.md: every queryset scoped to the owner) |
| B7 | Sponsor check compares `totalRecurringMonthlyPriceInDollars`, the user's total across **all** sponsorships, so $1 to an eligible account plus $10 elsewhere counts as pro | Use each eligible sponsorship's own `tier.monthlyPriceInDollars` |
| B8 | The sponsor cache stores `False` but `if not cache.get(...)` treats it as a miss, so every `/api/1/user` call by a non-sponsor hits GitHub. An unset `GITHUB_SPONSORS_MIN_PAYMENT` with an eligible list set makes `>= None` raise, a 500 on `/api/1/user` | Cache both outcomes; default the minimum to 0 |
| B9 | `GAMiddleware` calls `logging.exception()` with no message, which itself raises inside the `except` | GA (Universal Analytics, shut down 2023) removed |
| B10 | `associate_by_email` trusts unverified provider emails: duplicates when it misses, takeover when it matches the wrong person | §3.4, verified emails only |
| B11 | `?auth_token=` puts the sync token in access logs and `Referer` headers | Still accepted for desktop compatibility, but redacted from request logs; `Referrer-Policy: same-origin` everywhere |
| ~~B12~~ | **Not as described** (Phase 0): `SESSION_COOKIE_SAMESITE = None` makes Django omit the attribute, so browsers apply `Lax`. Cookies get `Domain=<frontend host>`, which only works same-site, where `Lax` is enough | `SameSite=Lax` everywhere, `Secure` on https; startup warning when the backend isn't under the cookie domain |
| B13 | A gateway that accepts TLS and never answers costs about 20 s (the websockets open timeout), then a 500, because `TimeoutError` isn't the `ConnectionError` the loop catches, so the other gateways are never tried. Errors are `print`ed | 5 s timeout per gateway, any failure moves on to the next, 503 when none answer, `tracing` warning without secrets |
| B14 | Generic OIDC (`oidc`) is listed as a login button but 404s: `OpenIdConnectAuth` has no backend name in the locked social-core 4.1.0 | Working OIDC login (§3.4); no legacy rows to match |
| B15 | Connecting a second GitHub account (Settings allows it, and B10 can do it too) makes every `/api/1/user` a 500: `social_auth.get(provider="github")` raises `MultipleObjectsReturned` | Sponsor check across all GitHub links; `github_username` from the oldest; Settings shows each link with a Disconnect button |

### 3.7 Admin: web admin zone and CLI on one service layer

Both replace Django admin and call the same `core::admin` service module, so they can't drift. Every
mutating action writes an audit row.

**Access.** Users with `is_staff` reach the admin zone. Changing anyone's staff flag needs `is_superuser`. Django's
existing flags carry over. Admin server functions accept **session auth only**: a leaked sync token must never grant
admin. They also require the same-origin check (§4.3), and `GET /api/1/user` gains `is_staff` (additive, old clients ignore it). The first
admin is made with `tabby-web user set-staff <name> --superuser`.

**Operations**, exposed as server functions under `/_sf/admin/` for the UI and as CLI subcommands. There is no
public REST admin API. Lists are paginated, and non-staff get 403. The table uses REST-like names for readability:

| Resource | Operations |
| --- | --- |
| Users | `GET users?q=&page=`, `GET users/<id>`, `PATCH users/<id>` (`is_active`, `is_staff`, `force_pro`, custom gateway fields), `POST users/<id>/regenerate-token`, `DELETE users/<id>` |
| Social links | `GET users/<id>/social`, `DELETE users/<id>/social/<sid>` (refused if it's the user's last way to log in) |
| Configs | `GET users/<id>/configs` (name, size, version, dates; **never content**), `DELETE configs/<id>` |
| Duplicates | `GET duplicates`, `POST users/<id>/merge-into/<survivor>` (§3.4 step 5) |
| Gateways | `GET/POST gateways`, `PATCH/DELETE gateways/<id>`, `POST gateways/<id>/probe` (TLS + websocket connect only; no token issued) |
| Versions | `GET versions` (with size and install date), `POST versions` `{version}` → background job, `GET jobs/<id>`, `DELETE versions/<v>` |
| Audit | `GET audit?actor=&action=&page=` |

**Storage.** New table `tabby_admin_audit(id, at, actor_id NULL, actor_kind 'web'|'cli', action, target_type,
target_id, detail JSON)`. `detail` holds field names and old/new booleans, **never** tokens, gateway tokens or
config content.

**UI.** `/admin/*` is a set of Leptos routes backed by server functions that call the same admin service,
lazy-loaded where Leptos supports it. A rail button shows only for staff. It uses the same TUI styling as the
app: a left rail of sections (Users, Duplicates, Gateways, Versions, Audit), dense monospace tables, a detail pane,
and confirm dialogs that require typing the username for destructive actions. Version installs show job progress
by polling the job.

**CLI**, run with `docker compose exec tabby tabby-web …`, unchanged from before plus the new actions:

```
tabby-web user list [--q <text>] | show <name> | set-pro <name> <true|false> | set-staff <name> <true|false> [--superuser]
               | set-gateway <name> <url> [<token>] | regenerate-token <name> | duplicates [--dry-run] | merge <loser> <survivor> | delete <name>
tabby-web gateway list | add <host> [--port 1234 --admin-port 1235 --insecure] | enable <id> | disable <id> | probe <id> | rm <id>
tabby-web add-version <version> | remove-version <version>
tabby-web audit [--since 7d]
tabby-web migrate
```

### 3.8 Web serving

- Phase 1: `/static/*` from `FRONTEND_BUILD_DIR` (the Angular build). Phase 2: `/pkg/*` (WASM, JS glue, CSS from
  cargo-leptos) and `/bridge/*`. Both get `immutable` caching for hashed assets and Brotli.
- In Phase 1, `index.html` of the Angular build for the SPA routes, with `{{backendURL}}` replaced by `BACKEND_URL`
  (or empty) at startup. In Phase 2, those routes are server-rendered by Leptos (§4.5).
- `/go/<key>` redirects moved here from the Node SSR server.
- Security headers on every response: `X-Content-Type-Options: nosniff`, `Referrer-Policy: same-origin`,
  `X-Frame-Options: DENY` (Django default) except `/terminal` and `/demo` as in §1.1.
- `https://tabby.sh` (upstream's hosted site) leaves the CORS allow-list and `frame-ancestors` unless
  `ALLOW_TABBY_SH_EMBED=1`. **Default off**, which is a behaviour change for the release notes. `X-Frame-Options:
  ALLOW-FROM` on `/demo` is obsolete in every current browser, so `/demo` relies on the CSP alone.

### 3.9 Roles and connection limits

Upstream has one hard-coded rule: non-sponsors get 3 simultaneous connections, sponsors and `force_pro` users get
unlimited, and a dialog asks for $3/month. The fork replaces it with configurable roles. GitHub Sponsors becomes
one way to get a role, and OIDC groups (which covers LDAP, below) is another.

**Model** (new tables, added by a Phase 1 migration):

| Table | Columns |
| --- | --- |
| `tabby_role` | `id`, `name` (unique), `description`, `max_connections` (NULL = unlimited), `upgrade_text`, `upgrade_url`, `is_default` (exactly one row is the default; it applies to everyone) |
| `tabby_role_rule` | `id`, `role_id`, `kind`, `params` (JSON). Kinds: `github_sponsor` `{accounts: [...], min_monthly_usd}`; `oidc_group` `{provider, group}`; `staff`; `logged_in` |
| `tabby_user_role` | `user_id`, `role_id`, `granted_by`, `granted_at`: manual grants from the admin zone or CLI |

**Resolution.** A user's roles are the default role, plus every role with a matching rule, plus manual grants.
The effective connection limit is the **most generous** of them (any unlimited role wins). Anonymous visitors get
the default role. Resolution runs in `core::roles` and is cached per user for 30 s, alongside the sponsor check
(B7/B8 fixes apply there).

**Group sources.**
- *GitHub Sponsors*: the existing GraphQL check, now evaluated per rule. Each rule names its own eligible
  accounts and minimum, and checks each sponsorship's own tier price.
- *OIDC groups*: read at login from a configurable claim. `SOCIAL_AUTH_OIDC_GROUPS_CLAIM` (default `groups`) for
  the generic provider; Azure AD's `groups` claim; Auth0 through a namespaced custom claim
  (`SOCIAL_AUTH_AUTH0_GROUPS_CLAIM`). Groups are stored in the user's `extra_data.groups` and refreshed at each
  login, so a group change in the IdP takes effect at the user's next login. The admin zone shows when each user's
  groups were last refreshed.
- *LDAP*: not spoken directly. LDAP directories reach Tabby Web through an OIDC bridge (Keycloak, Authentik, Dex,
  Authelia) that maps LDAP groups into the token's groups claim. That keeps password handling and LDAP code out of
  this project. `DEPLOYMENT.md` gets a short Keycloak/Authentik recipe.
- *Staff* and *logged in* are built-in rule kinds for convenience.

**Compatibility and migration.**
- At first start, if no roles exist, the server seeds them from the environment, so an existing upstream-style
  deployment behaves exactly as before:
  - `GITHUB_ELIGIBLE_SPONSORSHIPS` set: a default role "Everyone" (3 connections, upstream's text and link) and
    "Sponsor" (unlimited, a `github_sponsor` rule with those accounts and `GITHUB_SPONSORS_MIN_PAYMENT`).
  - Otherwise: one default role "Everyone", unlimited.
- After seeding, the environment variables are ignored (a startup log says so) and roles are managed in the admin
  zone or CLI.
- `force_pro = true` users get a manual grant of a seeded "Unlimited" role. The column stays for rollback and is
  ignored afterwards.
- `GET /api/1/user` keeps `is_pro` (true when the effective limit is unlimited) and `is_sponsor`, so the Angular UI
  works unchanged in Phase 1. It gains `roles` and `connection_limit` (additive).

**Enforcement.** As today, the limit is enforced in the browser: the bridge counts open sockets and asks the UI
before opening one past the limit. Server-side enforcement would need the gateway to report when sessions end,
and the `tabby-connection-gateway` protocol only has `authorize-client`. That's recorded as a possible follow-up
in the gateway project, not part of this migration.

**Upgrade dialog.** Shows the user's current limit and, for each role that would raise it, the role's
`upgrade_text` and `upgrade_url` (e.g. "Sponsor on GitHub" or "Ask IT to add you to tabby-power-users"). When
nothing would raise it, the dialog only offers closing a connection.

**Admin and CLI.** A Roles section in the admin zone: create and edit roles, add rules, preview who matches a rule
before saving, and grant or revoke manually. A user's detail page lists their effective roles and which rule
granted each. CLI: `tabby-web role list | add <name> [--max-connections N] [--default] | rm <name> |
rule add <role> github-sponsor --accounts a,b --min 3 | rule add <role> oidc-group --provider oidc --group g |
rule rm <id> | grant <user> <role> | revoke <user> <role> | explain <user>`. Every change is audited.

---

## 4. UI design decisions

### 4.1 Keep the TUI look and feel, not the old CSS

The goal is that it still feels like the same tool: a dark terminal-first screen, a narrow icon rail, compact
type, square-ish controls, and the terminal taking every spare pixel. Pixel-identical output isn't required, so
Bootstrap, Sass and the ng-bootstrap DOM are dropped instead of cloned.

1. **Tokens from the current theme.** `style/tokens.css` carries the values that make today's look, from
   `theme/vars.scss`: ground `#0c131b`, ink `#ccc`, headings `#ced9e2` (light weight), inputs on `#000` with a 2 px
   edge, list rows on `rgba(255,255,255,.05)` with `.1` hover, modal edge `#ffffff24`, footer tint `#00000030`, the
   primary/secondary/warning/danger colours, `14px` base size, `1.6` line height, `.35rem` radius, Source Sans for
   UI and Source Code Pro for anything machine-like (tokens, hosts, versions, ids).
2. **Lean further into TUI where it helps.** Monospace for data cells, the token field and the connection list;
   focus rings as solid 1 px outlines; no drop shadows except on dialogs; 150 ms transitions at most. Keep the
   64 px rail and its icon sizes.
3. **Only what's used.** About 300 lines of CSS replace the Bootstrap subset: buttons (primary, secondary, semi,
   link, sizes), form field with floating label, switch, list rows, alert, dialog, menu, a handful of spacing and
   flex helpers. Classes are prefixed per view so the old `:host` scoping still holds without a CSS-in-Rust crate.
4. **Look-and-feel gate:** Playwright (run with Bun) captures the Angular build and the Leptos build side by side
   at 1440, 900 and 390 px for `/` (anonymous, logged in, no versions), `/login` (0 and 3 providers), every
   dialog, the version menu and the admin zone, into one HTML review page. The maintainer signs off on it; there's
   no pixel threshold. A token check asserts that the computed ground, ink and font families match.

### 4.2 Component mapping

| Angular | Leptos (`crates/app`) | Notes |
| --- | --- | --- |
| `index.html`, `AppModule`, router | `shell.rs` (`<!DOCTYPE>`, `leptos_meta` title and the same meta/OG tags, `HydrationScripts`), `lib.rs` `<Router>` with `/`, `/app` → redirect, `/login`, `/admin/*` | One crate; admin views use Leptos's lazy routes for code-splitting if they are stable at the pinned version; otherwise they ship in the main bundle (they are small) |
| `MainComponent` | `main_view.rs` | Rail and alerts render on the server with the user already known (no logged-out flash). The iframe `src` and the bridge wiring happen in an `Effect` |
| `ConfigModalComponent` | `dialogs/config.rs` | Delete confirmation in-app (F3) |
| `SettingsModalComponent` | `dialogs/settings.rs` | Local `RwSignal` copy of the user; Apply calls `update_user`. Fake login inputs kept so password managers don't autofill the gateway token. Token shown read-only with Copy and Regenerate (B5) |
| `UpgradeModalComponent` | `dialogs/upgrade.rs` | Current limit plus the roles that would raise it (§3.9, F13) |
| `ConnectionListComponent` | `dialogs/connections.rs` | Reads the sockets signal fed by the bridge |
| `LoginComponent` | `login.rs` | Providers come from a server function during SSR, so the buttons are in the first HTML. Logged-in users get redirected (F15) |
| Services | Server functions in `app::api` + context signals (`UserCtx`, `ConfigCtx`) provided in `App` | |
| – | `admin/` | Users, Duplicates, Gateways, Versions, Audit (§3.7) |

### 4.3 State and data

- **Server functions are the UI's API.** `get_session_state()` returns user, configs, versions (already sorted with
  the `semver` crate, newest first), the user's roles and connection limit, and the provider list in one round trip during SSR.
  `select_config`, `create_config`, `duplicate_config`, `delete_config`, `update_user`, `regenerate_token` and the
  admin functions each call one `core` service. They take the session only, never a bearer token, so a leaked sync
  token can't drive the UI or the admin zone.
- **CSRF for server functions** comes from the session cookie being `SameSite=Lax` plus a required `Origin`
  (or `Sec-Fetch-Site: same-origin`) check on every `/_sf/` request, because the generated client can't add our
  `X-XSRF-TOKEN` header.
- **The REST API stays** exactly as in §1.1 for the desktop app and any third-party client; it's thin handlers over
  the same services.
- **Client state** keeps the old semantics: anonymous users get in-memory "Temporary config" entries (they never
  reach the server); `select_config` picks the config's own version or the newest and records the missing one for
  the warning (F1).
- **Config content never passes through Leptos.** Only the bridge reads and writes it (§4.4), which keeps large
  configs out of signals and hydration state.

### 4.4 The Tabby bridge: plain WebSockets, no RxJS, in TypeScript

The Tabby app in the iframe calls into `iframe.contentWindow.__connector__`: `loadConfig()`,
`saveConfig(content)`, `getAppVersion()`, `getDistURL()`, `getPluginsToLoad()`, `createSocket()`. Checked against
Tabby's `web/polyfills.ts`: its `SocketProxy` (a Node `Duplex`) only calls `connect$.subscribe`, `data$.subscribe`
(wrapping each chunk in its own `Buffer.from`) and `error$.subscribe`, plus `connect(options)`, `write(chunk)` and
`close(error)`. It never touches `close$`, and it never uses an RxJS operator.

So RxJS isn't needed: the transport already is a plain `WebSocket`, and RxJS was only the shape of the hand-off.
This object is called by Tabby's JavaScript, returns promises and holds callbacks, which is awkward to build from
WebAssembly. So it stays TypeScript, in `bridge/connector.ts`, about 200 lines with no runtime dependencies:

```ts
export class Emitter<T> {
  private subs = new Set<(v: T) => void>()
  private done = false
  subscribe (fn: (v: T) => void) { this.subs.add(fn); return { unsubscribe: () => this.subs.delete(fn) } }
  next (v: T) { if (!this.done) for (const fn of this.subs) fn(v) }
  complete () { this.done = true; this.subs.clear() }
}
```

- The socket wraps `WebSocket` with `binaryType = 'arraybuffer'` (F6), buffers writes until the gateway says
  `connected` (F5), closes once (F8), and emits `error$` when the gateway closes without being asked (F7, because
  Tabby ignores `close$`). `data$` emits `Uint8Array`; Tabby wraps it in `Buffer`, so the `buffer` polyfill goes.
- `saveConfig` debounces 1 s per config id and PATCHes `/api/1/configs/<id>` itself, flushing before a config
  switch (F12).
- The gateway protocol (`hello` → `hello{version:1, auth_token}`, `ready` → `connect{host,port}`, `connected`,
  `error`) and the `request-connector`/`connector-ready` handshake are copied verbatim.
- **Leptos ↔ bridge contract**, a typed `wasm_bindgen` extern block in `app/src/bridge.rs` over
  `window.tabbyBridge`:
  - Leptos → bridge: `load(configId, version, plugins, distUrl, gateway)`, `unload()`, `flush()`,
    `closeSocket(id)`.
  - Bridge → Leptos: callbacks Leptos registers on hydrate: `onSockets(list)` (feeds `ConnectionList`),
    `onLimitReached() -> Promise<bool>` (opens the upgrade dialog and resolves with "skip once"), `onSaved(configId,
    modifiedAt)`.
  - A `bridge.d.ts` and the Rust extern block are checked against each other in CI with a small Playwright test
    that calls every method.
- `terminal.ts` (the loader inside the iframe) and `demo.ts` stay framework-free, served as static files from
  `/terminal` and `/demo`, so the iframe never downloads the WASM bundle. `demo.ts` still points at `api.tabby.sh`;
  leave that (upstream's demo).

### 4.5 SSR and hydration

- Full SSR for `/`, `/login` and `/admin/*` through `leptos_axum`; the shell carries the same title and OG/Twitter
  meta tags as today's `index.html`. Hydration then attaches the handlers. `/terminal` and `/demo` stay static.
- **What SSR buys here:** the first HTML already shows the correct rail (logged in or not), the warnings and the
  login buttons, with no blank page while the bundle loads. The separate Node SSR server and its Docker stage go.
- **What can't render on the server:** the iframe `src`, anything from `localStorage`/`sessionStorage`, clipboard,
  `confirm`-style prompts. They live in `Effect`s or event handlers, never in the render path, to avoid hydration
  mismatches. The upgrade dialog's "skip once" flag is read only when the dialog opens.
- **Split deployments:** the UI is now always served by the binary, so the old "frontend on another host" mode
  only applies to API clients. `FRONTEND_URL` keeps its old meaning for compatibility (redirect `/` there), and
  `CORS_EXTRA_URL` keeps CORS for third-party callers of `/api/1/`.
- **Bundle size:** expect a few hundred KB of compressed WASM with the size profile. Serve it with Brotli and
  immutable caching; the SSR HTML is usable before it arrives except for the terminal, which needs the bridge
  (tiny) and Tabby itself (megabytes) anyway.

### 4.6 Frontend bugs fixed during the port

| # | Bug today | Fix |
| --- | --- | --- |
| F1 | `reloadApp` sets `missingVersion`, falls back to the newest version and then clears `missingVersion` again, so the "no longer available on this server" warning never shows | Clear it only when the config's own version was found |
| F2 | The "you haven't added any Tabby versions" warning checks `configs.length === 0` instead of `versions.length === 0` | Check versions |
| F3 | Delete config: pressing Cancel in the confirm still re-selects the default config, reloads the terminal and closes the dialog | Do nothing on Cancel; confirm with the in-app dialog, not `window.confirm` |
| F4 | `selectDefaultConfig` with no configs calls `selectConfig(undefined)` and throws (logged-in user with no versions, or after deleting the last config) | Guard; deleting the last config creates a fresh one when versions exist |
| F5 | `write()` sends raw bytes as soon as the WebSocket is open, before the gateway says `connected`, so early keystrokes land in the middle of the JSON handshake | Buffer until `connected` |
| F6 | Every binary frame waits on `await blob.arrayBuffer()`, adding latency and leaving ordering to promise scheduling | `binaryType = 'arraybuffer'` |
| F7 | Tabby never subscribes to `close$`, so a clean close from the gateway leaves the tab looking connected | Emit `error$` on an unrequested close (§4.4) |
| F8 | `close()` runs twice (from `onerror`, then `onclose`) | Idempotent close |
| F9 | Turning off "Use a custom connection gateway" in Settings keeps the address and token, so Apply keeps routing through the custom gateway | Clear both fields when the switch is off |
| F10 | Duplicating a config while logged out gives the copy `id: undefined` and the same name, so selecting or deleting it breaks | Temporary id and a "(copy)" name |
| F11 | `ConfigService.updateUser` PUTs `this.user`, which is never assigned | Removed (dead) |
| F12 | The 1 s debounced save PATCHes whichever config is active **when the timer fires**, so switching configs within a second writes one config's content into another | Bind the config id to each pending save; flush the pending save before switching |
| F13 | The upgrade dialog hard-codes "$3/month", upstream's sponsor link and a 3-connection limit | Roles (§3.9): the limit comes from `connection_limit` on `/api/1/user` and the dialog lists each role's own upgrade text and link |
| F14 | Leftovers: the app.tabby.sh shutdown banner, `console.log(backendURL)` | Removed |
| F15 | `/login` shows the provider buttons to a user who is already logged in | Redirect to `/` |

---

## 5. Build, CI, Docker

- **Dev:** `cargo leptos watch` (server + WASM + CSS with live reload) and `bun run --cwd bridge watch` side by
  side; SQLite via `.env`.
- **Bridge scripts** (`bridge/package.json`): `build` (`bun build` → `public/bridge/`), `lint`
  (`eslint . && tsc --noEmit`), `test:look` and `test:e2e` (Playwright). `bun install --frozen-lockfile` in CI and
  Docker.
- **Rust checks:** `cargo fmt --check`; `cargo clippy --workspace --all-targets -- -D warnings`, run separately for
  `app` with `ssr` and with `hydrate`; `cargo test` on SQLite plus MariaDB and Postgres service-container jobs (all three are fully supported).
- **CI** (`.github/workflows/lint.yml` → `ci.yml`): the Rust checks, the bridge lint and build,
  `cargo leptos build --release`, then Playwright end-to-end (login against a mock OIDC provider, config switch,
  admin actions, bridge contract) and the look-and-feel capture as an artifact. CodeQL: `rust` + `javascript`
  (the bridge); `python` dropped.
- **Dockerfile:**
  1. `oven/bun` stage builds `bridge/`.
  2. Rust stage with `cargo-chef` for layer caching, the `wasm32-unknown-unknown` target, `cargo-leptos` and
     `wasm-opt`; `cargo leptos build --release` produces the binary and `target/site/`. Build args select
     storage features (`gcs`, `s3`) instead of `EXTRA_DEPS`.
  3. Bundle step runs `tabby-web add-version ${BUNDLED_TABBY}` into `/app-dist`.
  4. Runtime: `debian:*-slim` with CA certificates, the binary, `site/`, `/app-dist`. `CMD ["tabby-web", "serve"]`;
     `serve` runs pending migrations first unless `--no-migrate` (replaces `start.sh`). amd64 + arm64 as today.
- **Compose:** same service names, ports (`9090:80`) and environment; `DOCKERIZE_ARGS` dropped.
- **Versioning:** `.bumpversion.cfg` targets the workspace `Cargo.toml` and `bridge/package.json`.
- **Docs:** README, `docs/DEPLOYMENT.md` (upgrade section) and `AGENTS.md` (layout, commands, toolchain, provider
  checklist, CI) are rewritten in the PR that lands each phase.

---

## 6. Phases

The order keeps each phase shippable and reversible. The backend moves first **with the existing Angular build
served as static files**, since the REST API is identical; then the Leptos UI replaces Angular on a backend
that's already proven in production.

### Phase 0 — Contract capture (done)

Branch `test/contract-fixtures`. The harness is `crates/server/tests/contract/` (Docker only; see its README).

- The shipped Docker image runs in eleven configurations on an internal network. A GitHub stand-in serves OAuth,
  `/user` and the sponsors query, and two gateway stand-ins cover the admin port. There's no Dex: generic OIDC
  can't log in on this version (B14), so GitHub carries every session flow.
- 104 request/response fixtures across same-origin, split-https and split-http, under
  `crates/server/tests/fixtures/contract/`. They cover anonymous, session, bearer and query-token requests, CSRF,
  CORS preflight, logins (new, returning, email match, connect, conflict), plus 400, 403, 404, 500 and 503.
- Fifteen bug fixtures for §3.6: thirteen reproduce (including the new B14 and B15); B3 and B12 were corrected.
- `social-core-rules.md` and `social-rows.json` record the uid and `extra_data` rules (§3.4).
- Twelve screenshots of the Angular UI (desktop and mobile) in `crates/app/tests/fixtures/baseline/`.

### Phase 1 — Rust backend serving the Angular UI (done)

1. Workspace, `core` config loading (+ `DATABASE_URL` translation tests), logging, `server` skeleton: static
   files, `index.html` with `{{backendURL}}` filled in, `/terminal`, `/demo`, `/go/*`, security headers.
2. Entities + adopt-schema migration, tested against databases Django migrated (MariaDB and SQLite).
3. Sessions, CSRF, auth extractor with token auth.
4. Providers, logout, user, configs, versions, app-dist, each passing its fixtures, with B1–B13 changed on purpose.
5. OAuth: generic OIDC end to end first, then the rest; the duplicate-account rules from §3.4 with per-provider
   tests.
6. Sponsors (wiremock), gateways/choose (an mTLS test gateway).
7. Admin service layer + audit table, roles (§3.9) with env seeding and `force_pro` migration, the CLI. OIDC
   groups claim tests against the local Keycloak/Dex with an LDAP-backed group. (The web admin zone comes with the
   new UI.)
8. Dockerfile: Angular built in the old Node stage and copied in as static files; the Node SSR stage removed.
   CI, docs, the `AGENTS.md` rewrite. Branch `feat/rust-backend`.

Exit: all fixtures pass on both database dialects. OAuth is exercised for both plain OAuth2 and OIDC. The desktop
app syncs with an existing token against a database upgraded from Django. The Angular UI works unchanged.

### Phase 2 — Leptos UI and admin zone (done)

1. `crates/app` skeleton with `cargo-leptos`, `shell.rs`, router, `style/` tokens and base CSS (§4.1), `ui/`
   (Dialog, Menu, Icon).
2. Server functions over `core` services; the `/_sf/` prefix and its Origin check.
3. Login, then the main view and connection list, then the three dialogs, fixing F1–F15 along the way.
4. `bridge/`: `connector.ts`, `emitter.ts`, `terminal.ts`, `demo.ts`; the Rust extern block; end-to-end tests
   against a real `add-version` install, a real gateway and a real Tabby build (typing before `connected`, the
   gateway closing, switching configs mid-save).
5. Admin zone: Users, Roles (rules, preview, grants), Duplicates (merge), Gateways (probe), Versions (install
   job), Audit.
6. Look-and-feel review page signed off; manual pass on Chrome, Firefox and Safari; WASM size checked.
7. Swap: the server renders Leptos for `/`, `/login`, `/admin`; the Angular stage and `frontend/` are deleted.
   Branch `feat/leptos-ui`.

Exit: the same TUI feel in the review page, F1–F15 covered by end-to-end tests, the admin zone usable by a staff
account and refused for others, including with a valid sync token.

### Phase 3 — Cleanup (done apart from the steps in `docs/USER_TESTING.md`)

- Release notes for each phase:
  - Phase 1: everyone is logged out once; `DEBUG` parsing changes.
  - Phase 1: Django admin is replaced by the CLI now, and the admin zone follows in Phase 2.
  - Phase 1: gateway TLS is now verified (`CONNECTION_GATEWAY_TLS_INSECURE=1` keeps old setups working).
  - Phase 1: sync tokens are no longer editable; GA and `DOCKERIZE_ARGS` are removed.
  - Phase 1: `https://tabby.sh` is no longer allowed to embed or call the instance unless `ALLOW_TABBY_SH_EMBED=1`.
  - Phase 1: connection limits are now roles, seeded from the old sponsor variables, which are ignored afterwards.
  - Phase 2: new UI and the admin zone.
- Run `tabby-web user duplicates --dry-run` on the real database and merge what it finds before announcing Phase 1.
- Rollback: Phase 1 migrations only **add** (`tabby_session`, `tabby_admin_audit`, unique indexes), so the tagged
  Django image still runs on the same database for one release. Phase 2 needs no migration, so rolling back is just
  the previous image.
- Delete `backend/`, stray files included, one release after Phase 1.

---

## 7. Risks

| Risk | Mitigation |
| --- | --- |
| Roles misconfigured after seeding lock users out of connections | The seed reproduces today's behaviour exactly; `role explain <user>`; preview before saving a rule |
| Social `uid` mismatch duplicates users | Canonical id + legacy lookup with rewrite, verified-email association, duplicate report and merge (§3.4), upgrade test on real data |
| OAuth regressions on providers nobody can test locally (Azure tenant, Microsoft, Auth0) | One discovery-based OIDC code path; ask fork users to test before release |
| Leptos API churn between minor releases | Pin the version, upgrade only on `deps/` branches, keep components small and logic in `core` |
| Hydration mismatches from browser-only state | Browser access only in `Effect`s and handlers; an end-to-end test fails on any hydration warning in the console |
| WASM bundle size and slow Rust/WASM builds | Size profile, `wasm-opt`, Brotli, lazy admin routes; `cargo-chef` and the CI cache for build time |
| The Leptos ↔ bridge contract drifts | One `.d.ts` and one extern block, checked by a Playwright test that calls every method |
| The restyle drifts from the TUI feel | Tokens from today's theme, side-by-side review page signed off before the swap |
| `<dialog>`/popover quirks on older browsers | Both are baseline in current Chrome, Firefox and Safari, which Tabby itself already requires |
| Admin zone widens the attack surface | Session-only + Origin/CSRF + staff check on every server function, superuser for role changes, audit log |
| Stricter gateway TLS breaks self-signed gateways | CA file or `CONNECTION_GATEWAY_TLS_INSECURE=1`, release note, `gateway probe` to test before upgrading |
| Fewer contributors know Rust/Leptos than TypeScript | Accepted. `core` holds the logic in plain Rust and the UI crate stays thin |
| The fork can no longer merge upstream changes | Accepted; port upstream fixes by hand |

## 8. Decisions

Made on 2026-12-07:

1. **`https://tabby.sh`** leaves CORS and `frame-ancestors` by default; `ALLOW_TABBY_SH_EMBED=1` restores it (§3.8).
2. **Postgres is fully supported** alongside MariaDB/MySQL and SQLite, with its own CI job (§5).
3. **Connection limits become a roles system** with configurable limits, sourced from GitHub Sponsors, OIDC groups
   and manual grants (§3.9). **LDAP groups come through an OIDC bridge**, not a direct LDAP integration.
4. **Google logins move to `sub`** through the legacy-lookup rewrite (§3.4).
5. **Backend first**: Rust ships under the Angular UI, then Leptos replaces Angular (§6).
6. **Web admin zone and CLI**, both on one service layer (§3.7).
7. **Leptos** for the UI with full SSR; the Tabby bridge stays TypeScript built with Bun (§4).

No open decisions remain. New ones get added here as Phase 0 turns them up.
