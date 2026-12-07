# Contract capture (migration plan, Phase 0)

Records what the Django backend does today, so the Rust backend can be checked against it. Nothing here runs in
CI. The fixtures are committed, and this harness only rebuilds them.

```sh
git worktree add ../tabby-django 9ca8c59         # the Django code was removed after the port; build it from then
docker build -t tabby-web-django:contract ../tabby-django
bash crates/server/tests/contract/run.sh
```

A run takes about two minutes. Every compose service sits on an internal network with no internet access, so
nothing reaches GitHub, Google or npm. The run rewrites:

| Output | What it holds |
| --- | --- |
| `../fixtures/contract/<variant>/<case>.json` | One request/response pair each. Rust must match status, the listed headers, cookies and the body |
| `../fixtures/bugs/<id>.json` | Plan §3.6: what Django does today (`observed`) and what Rust must do instead (`expected`) |
| `../fixtures/oauth/social-rows.json` | The `social_auth_usersocialauth` rows the logins created, as the adopt migration will find them |
| `../fixtures/oauth/social-core-rules.md` | `uid`, `extra_data` and pipeline rules per provider, read from the locked social-core (written by hand) |
| `../../../app/tests/fixtures/baseline/*.png` | The Angular UI at desktop and mobile sizes: the look-and-feel baseline for the Leptos port |

## Variants

| Service | Configuration |
| --- | --- |
| `tabby` | Same-origin, the default. Source of `contract/same-origin` |
| `tabby-split` | `FRONTEND_URL=https://frontend.test`. Source of `contract/split-https` |
| `tabby-split-http` | `FRONTEND_URL=http://frontend.test`. Source of `contract/split-http` and B12 |
| `tabby-bugs` | Same as `tabby`, kept clean for the bug reproductions |
| `tabby-debug-false`, `tabby-ga`, `tabby-sponsors*`, `tabby-gw*` | One per bug that needs its own settings (B2, B9, B7/B8, B4/B13) |

Stand-ins: `mocks/github.py` answers as `github.com` and `api.github.com` (OAuth, `/user`, `/user/emails`,
the sponsors GraphQL query), trusted through `REQUESTS_CA_BUNDLE` and a throwaway CA from `pki.sh`. Its personas
cover a new user, a returning user, an email match, an unverified email and sponsors. `mocks/gateway.py` is a
gateway admin port that either takes the `authorize-client` message or accepts TLS and never answers.

## Placeholders

Values that change between runs are replaced before writing. Tokens become `<alice-token>`, `<bob-token>`,
`<sync-token>` or `<hex64>`. Times become `<datetime>` and `(<date>)`. OAuth `state`, `code` and `nonce` become
`<state>` and so on. Cookie values become `<value>`; their attributes are kept. Request headers list only what was
sent; `cookies` lists cookie names. HTML and binary bodies are recorded as length and SHA-256: the Rust backend
serves the same built files in Phase 1, so the hashes hold until the frontend is rebuilt.

## Not covered

- **Generic OIDC.** The locked social-core 4.1.0 can't log in through it (B14), so there's no Django behaviour to
  record beyond the 404. Phase 1 tests the Rust OIDC login against a local provider instead.
- **Google, GitLab, Microsoft, Azure AD and Auth0** aren't exercised. Their rules come from reading the source
  (`social-core-rules.md`). Only GitHub logins run end to end.
- **MariaDB and Postgres.** The capture uses SQLite. The adopt-migration tests in Phase 1 cover the other two.
- **The connection gateway's data path.** Only the admin handshake is captured.
