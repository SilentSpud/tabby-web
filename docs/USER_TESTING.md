# User testing before the cutover

Everything below needs a person, a real account or real infrastructure; the automated checks can't cover it. Work
through it on `feat/rust-backend` before merging to `main`. Tick each box, and note anything that fails in an issue.

## Already checked automatically

- `cargo fmt --check`, clippy (workspace, `tabby-app` with `ssr`, and with `hydrate` on wasm32), and 108 Rust tests,
  including the Phase 0 fixture replay against SQLite.
- Bridge: typecheck, build and 28 unit tests.
- Playwright end to end (19 checks) against the real server on SQLite, with a mocked GitHub and a real
  `tabby add-version 1.0.187-nightly.1` install: sign-up, config switch, settings, Tabby booting in the iframe, the
  bridge contract, admin refusal (non-staff session, staff sync token on both `/admin` and `/_sf/admin`), and an
  audited admin change.
- The adopt migration on Django-migrated MariaDB 10.7, Postgres 16 and SQLite databases and on empty ones, run twice.
  m0003–m0005 on all three.
- The Docker image builds for amd64. It migrates SQLite and MariaDB, seeds roles, serves `/`, `/login`, `/terminal`
  and the WASM, and refuses `/admin` to anonymous users.

## 1. CI and the image

- [ ] Push `feat/rust-backend` where its workflows run. Check that `ci.yml` passes: the MariaDB and Postgres test jobs,
      the release `cargo leptos build --split`, and CodeQL. None of these has run anywhere yet.
- [ ] `docker.yml` builds the arm64 image (only amd64 was built locally), and the arm64 image starts.
- [ ] `docker compose up -d` with your real `.env` (it now requires `SECRET_KEY`).

## 2. Upgrading a real deployment (do this on a copy of the production database first)

- [ ] Back up the database, then run `tabby migrate` against the copy. The adopt migration must accept it.
- [ ] `tabby user duplicates --dry-run`: read the pairs, merge the real ones (`tabby user merge`), then
      `tabby user email-index --check` and `tabby user email-index`.
- [ ] `tabby role explain <user>` for a sponsor, a `force_pro` user and an ordinary user: their limits match what
      they had under Django.
- [ ] Everyone is logged out once at cutover (Django sessions aren't carried over). Log back in with each provider
      you use. The same account must open, with its configs, and no second account may be created.
- [ ] The desktop Tabby app keeps syncing with the token it already holds, with no change on the desktop.
- [ ] Rollback: point the previous Django image at the migrated copy. It still starts and serves logins and sync.
- [ ] `DEBUG`: if your compose file had `DEBUG=False`, debug is now actually off. Check that nothing relied on it.

## 3. Logins against real providers (only mocks have been tried)

For each provider you have configured: log in as an existing user (same account, no duplicate), log in as a new
user, and connect a second account from Settings.

- [ ] GitHub: also check the sponsor rules, if you set `GITHUB_ELIGIBLE_SPONSORSHIPS`.
- [ ] GitLab.
- [ ] Google: existing rows hold the email and are rewritten to `sub` on first login.
- [ ] Microsoft.
- [ ] Azure AD tenant: the v1 endpoints with `resource=https://graph.microsoft.com/`. Check that `sub` still matches
      the rows Django created. This is the riskiest provider.
- [ ] Auth0.
- [ ] Generic OIDC: never worked under Django (B14). Check groups too, if a role rule uses them.
- [ ] `?next=` after login lands only on this site or `FRONTEND_URL`/`BACKEND_URL`, and logout works.
- [ ] Settings lists every linked account with Disconnect. Disconnecting the last one is refused.

## 4. Terminal, gateways and storage

- [ ] Open the terminal with each installed Tabby version. Type straight after connecting (F5). Close the gateway
      from its side: the tab must show the disconnect (F7). Switch configs within a second of an edit; the edit
      must stay in its own config (F12).
- [ ] Connection gateway: certificates and hostnames are now verified. A gateway with a self-signed certificate
      needs `CONNECTION_GATEWAY_AUTH_CA`, or `CONNECTION_GATEWAY_TLS_INSECURE=1` (which logs a warning).
- [ ] Admin → Gateways → Probe each gateway. Stop one: `gateways/choose` must move on within 5 s.
- [ ] `APP_DIST_STORAGE` on GCS or S3, if you use it: versions list, `/app-dist/` redirects work, and
      `tabby add-version` uploads. Only an offline signing test covered this.
- [ ] The connection limit: a user on a limited role sees the upgrade dialog with that role's text and link.

## 5. The UI

- [ ] Sign off the look-and-feel review page, `crates/app/tests/look/index.html`. It shows the Leptos shots beside the
      Angular baselines; there's no pixel threshold. The "no versions" and "no providers" states aren't captured, so
      check them by hand: an empty `APP_DIST_STORAGE`, and no `SOCIAL_AUTH_*` set.
- [ ] Manual pass in Chrome, Firefox and Safari, desktop and phone width: login, main view, the three dialogs, the
      version menu and the admin zone.
- [ ] Admin zone as a staff user and as a superuser: users (disable, staff flag, regenerate token, delete), roles
      and rules with preview (superuser only), grants (staff), duplicates and merge, gateways, version install and
      remove, and the audit log showing each change.
- [ ] https://tabby.sh can't embed `/terminal` or call the API, and setting `ALLOW_TABBY_SH_EMBED` only logs a warning.
      Set it if you rely on that.

## 6. After the cutover

- [ ] Merge `feat/rust-backend` into `main`, tag, and publish the release notes (`docs/RELEASE_NOTES.md`).
- [ ] One release later, merge `chore/remove-django-angular`, which deletes `backend/` and `frontend/`. After that,
      the previous Django image is no longer a supported rollback.
