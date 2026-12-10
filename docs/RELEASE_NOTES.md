# Release notes

## Unreleased: the Rust rewrite

Django and Angular are replaced by one Rust binary, `tabby`, which serves the REST API, the OAuth flow, a
server-rendered Leptos UI, an admin zone and the admin CLI. URLs, JSON shapes, environment variables, database rows,
OAuth callback URLs and existing sync tokens stay the same. Read the
[upgrade guide](DEPLOYMENT.md#upgrading-from-the-django-version) before switching an existing instance.

### Read before upgrading

- **Everyone is logged out once.** Django sessions can't be carried over. Sync tokens are unaffected, so desktop
  apps keep syncing.
- **`SECRET_KEY`** is the new name for `DJANGO_SECRET_KEY` (still read). The server refuses to start with the
  insecure default unless `DEBUG` is on.
- **`DEBUG` is parsed properly.** Only `1`, `true`, `yes` or `on` (any case) turn it on. The old compose file's
  `DEBUG=False` used to turn debug **on** (B2).
- **Gateway TLS is verified.** The admin connection to a connection gateway now checks the certificate against
  `CONNECTION_GATEWAY_AUTH_CA`, or the system roots, and checks the hostname (B4). Self-signed gateways need the CA
  file, or `CONNECTION_GATEWAY_TLS_INSECURE=1` to keep the old behaviour with a startup warning.
- **`https://tabby.sh` is no longer trusted.** It leaves the CORS allow-list and `frame-ancestors`, and
  `ALLOW_TABBY_SH_EMBED` is ignored with a startup warning: this fork is a separate app.
- **The server ships its own Tabby app.** The terminal is the fork's Solid UI, built from the `vendor/tabby`
  submodule into the image, in place of upstream's `tabby-web-container` from npm. `add-version`,
  `remove-version`, `/app-dist`, the admin zone's Versions page, `APP_DIST_STORAGE` and `NPM_REGISTRY` are gone
  (the two variables are ignored with a warning); `/api/1/versions` lists the one bundled version.
- **SSH works in the browser, end to end.** The desktop app's Rust SSH client runs in the page as WebAssembly and
  only its encrypted stream goes through the connection gateway: password, key (from the vault) and
  keyboard-interactive logins, host key verification against the config's known hosts, SFTP, jump hosts and
  SOCKS/HTTP proxies. Agents, X11 and port forwarding stay desktop-only. A Content Security Policy in front of the
  app must allow `'wasm-unsafe-eval'`; building the image needs clang and `wasm-bindgen-cli` (the Dockerfile has them).
- **`/demo` is gone.** It booted upstream's newest Tabby from `api.tabby.sh`; it now returns 404, and `add-version`
  no longer downloads `tabby-web-demo`. `/go/privacy-policy` and `/go/terms-of-use` (the hosted tabby.sh service's)
  are gone too.
- **Shared gateways go through a relay on the server, and need a login.** The browser no longer gets a gateway
  token: `POST /api/1/gateways/choose` answers with a one-time ticket for `/api/1/gateways/connect`, a WebSocket
  the server relays to the gateway. So the server counts each user's open connections and enforces the connection
  limit itself, which a modified page can't get around, along with 20 requests a minute. Anonymous callers are
  refused unless `CONNECTION_GATEWAY_REQUIRE_LOGIN=0`. The server now has to reach the gateways' public ports,
  and the reverse proxy has to pass WebSocket upgrades ([details](DEPLOYMENT.md#gateway-access-and-limits)).
- **Sync tokens are stored hashed.** `app_user.config_sync_token` holds `sha256:<hex>` of the token (m0007 hashes
  the existing ones, which keep working). Settings and the admin zone show a token only once, when it's
  generated, and `GET /api/1/user` returns `config_sync_token` as an empty string. A rollback to Django leaves
  desktop apps unable to sync until users copy the value Django shows (see
  [Rollback](DEPLOYMENT.md#rollback)).
- **Connection limits are roles.** They're seeded on first start from `GITHUB_ELIGIBLE_SPONSORSHIPS` and
  `GITHUB_SPONSORS_MIN_PAYMENT`, which are ignored afterwards; `force_pro` users get the "Unlimited" role. Manage
  roles in the admin zone or with `tabby role`.
- **The Django admin is gone.** Use the admin zone at `/admin` or the CLI (`tabby user`, `tabby gateway`,
  `tabby role`, `tabby audit`). Make the first administrator with `tabby user set-staff <name> true --superuser`.
- **Removed:** `GA_ID` and `GA_DOMAIN` (Universal Analytics shut down in 2023), `DOCKERIZE_ARGS` (the server retries
  the database for 60 s), the Node SSR server, `/static/`, `/manage.sh` and `/start.sh`. The server warns at startup
  if a removed variable is still set.

### Docker image

- **Listens on 8080 and runs as the unprivileged `tabby` user** (uid 1000). Map `9090:8080` instead of `9090:80`
  and drop `PORT=80`. A SQLite database on a volume is handed to `tabby` at start. See
  [Upgrading to the non-root image](DEPLOYMENT.md#upgrading-to-the-non-root-image).
- The compose samples take the MariaDB password from `DB_PASSWORD` in `.env` instead of `123`.
- Debian slim instead of Alpine; the command is `tabby serve`, which migrates first (`--no-migrate` to skip).
- Admin commands: `docker compose exec tabby tabby <command>` instead of `/manage.sh <command>`;
  `add_version` is now `add-version`.
- The image no longer takes `EXTRA_DEPS`: S3 and GCS storage are always built in.
- It stops on `SIGINT` and shuts down gracefully.
- amd64 and arm64, as before.

### Security headers and timeouts

- A Content Security Policy on every response: nonce-based for the pages, a separate one for the Tabby app, and
  `CSP_GATEWAY_SOURCES` for the gateways the page may connect to.
- `Strict-Transport-Security` on HTTPS requests (`HSTS_MAX_AGE`, `HSTS_INCLUDE_SUBDOMAINS`).
- Header and body read timeouts against slow clients (`HTTP_HEADER_TIMEOUT`, `HTTP_BODY_TIMEOUT`).
- `APP_ORIGIN` serves the Tabby app from a hostname of its own, so script in the terminal can't use the site's
  session ([deployment](DEPLOYMENT.md#the-tabby-app-on-its-own-origin)).

### Accounts and login

- Each provider's account is keyed by its immutable subject id. Google accounts move from the email address to
  `sub`, and older rows are rewritten at each user's first login, so nobody gets a second account.
- A login attaches to an existing account by email only when the provider marks the email verified and exactly one
  user has it; otherwise it asks the user to contact an administrator (B10). Before, an unverified email could
  take over an account or create a duplicate.
- `tabby user duplicates`, `tabby user merge` and the admin zone's Duplicates page find and merge duplicate
  accounts. `tabby user email-index` then adds a unique index on the lowercased email.
- Generic OIDC (`oidc`) works. It was listed as a button but returned 404 (B14).
- GitLab, Google, Microsoft, Auth0 and generic OIDC use PKCE. OIDC logins check the ID token's nonce.
- Azure AD (single tenant) asks for a Microsoft Graph token instead of the retired Azure AD Graph
  (`graph.windows.net`).
- OIDC, Azure AD and Auth0 logins store the user's groups (`SOCIAL_AUTH_OIDC_GROUPS_CLAIM`,
  `SOCIAL_AUTH_AUTH0_GROUPS_CLAIM`) for group-based roles; LDAP groups come through an OIDC provider.
- Logins no longer keep provider credentials nothing uses: refresh and ID tokens, and access tokens other than
  GitHub's (the sponsor check needs that one). m0008 removes them from existing `extra_data`.
- A login's `next` must be a local path or a URL on this host, `FRONTEND_URL` or `BACKEND_URL`; payloads such as
  `/\evil` and `https:evil` fall back to the default (B3).

### Fixes

| # | Fix |
| --- | --- |
| B1 | `/app-dist/<version>/<path>` rejects `..`, absolute paths, backslashes and NUL; it could read files outside `APP_DIST_STORAGE` |
| B2 | `DEBUG=False` no longer turns debug on |
| B4 | Gateway certificates and hostnames are verified |
| B5 | `config_sync_token` is read-only in `PUT /api/1/user` (use Regenerate), unique, and compared in constant time |
| B6 | `PUT /api/1/user` refuses another user's config as `active_config` |
| B7 | The sponsor check counts each eligible sponsorship's own tier price, not the user's total across all sponsorships |
| B8 | Sponsor results are cached whether true or false, so non-sponsors don't hit GitHub on every request; an unset `GITHUB_SPONSORS_MIN_PAYMENT` no longer causes a 500 |
| B9 | The analytics middleware that could raise inside its own error handler is gone |
| B10 | Email association needs a verified email |
| B11 | `?auth_token=` is redacted from request logs; `Referrer-Policy: same-origin` on every response |
| B13 | A gateway that hangs costs 5 s, not 20, and the next gateway is tried; 503 when none answers |
| B14 | Generic OIDC login works |
| B15 | A user with two GitHub links no longer gets a 500 from `/api/1/user` |

`add-version` checks the version is semver, downloads the packages concurrently, and refuses archive entries that
would escape the target directory.

### New UI

The Leptos UI keeps the dark, terminal-first look and is rendered on the server, so the rail, warnings and login
buttons show before the WebAssembly loads. Fixed along the way:

- The "version no longer available" and "no Tabby versions installed" warnings show when they should (F1, F2).
- Cancelling a config deletion does nothing (F3); deleting the last config no longer breaks the page (F4).
- Keystrokes typed before the gateway says `connected` are buffered instead of corrupting the handshake (F5);
  binary frames are read without an extra await (F6); a gateway closing the connection shows as an error (F7);
  closing is idempotent (F8).
- Turning off the custom gateway in Settings clears its address and token (F9).
- Duplicating a config while logged out gives the copy its own id and a "(copy)" name (F10).
- A pending save writes to the config it was made for, even after switching configs (F12).
- The upgrade dialog shows the user's limit and each role that would raise it, instead of a hard-coded $3/month
  and three connections (F13).
- `/login` redirects a logged-in user to `/` (F15); the app.tabby.sh shutdown banner is gone (F14).

### Admin zone

`/admin`, for staff: users (enable, disable, staff and superuser flags, custom gateway, regenerate token, delete),
social links, config metadata (never content), roles and rules with a preview of who matches, duplicates and merge,
gateways, Tabby versions, and the audit log. It accepts a browser session only, never a sync token.

### API additions

`GET /api/1/user` gains `is_staff`, `roles` and `connection_limit`. `is_pro` and `is_sponsor` keep their meaning
(`is_pro` is true when the limit is unlimited). Old clients ignore the new fields.

### Rollback

The new migrations add tables, columns and indexes, and hash sync tokens in place, so the previous Django image
still runs on the same database for one release, with desktop apps needing their token copied again. See [Rollback](DEPLOYMENT.md#rollback).
