# social_core 4.1.0 rules the Rust login must reproduce

Read from `social-auth-core` 4.1.0 and `social-auth-app-django` 4.0.0, the versions in `backend/poetry.lock`,
as installed in the image built from this repository. These rules decide which `social_auth_usersocialauth` row
an existing user is found by. Get one wrong and every user of that provider gets a second, empty account on
their first login after cutover (plan §3.4).

## `uid` per backend

`uid` is `str(backend.get_user_id(details, response))` (`social_django/storage.py`), so integer ids are stored as
decimal strings. The column is `varchar(255)`, and `(provider, uid)` is `unique_together`.

| Backend (`provider` column) | Legacy `uid` (what rows hold today) | Source | Canonical `uid` (plan §3.4) | Rewrite on first login? |
| --- | --- | --- | --- | --- |
| `github` | `str(id)` from `GET https://api.github.com/user` | `BaseOAuth2.ID_KEY = 'id'` | same | No |
| `gitlab` | `str(id)` from `GET https://gitlab.com/api/v4/user?access_token=…` | `ID_KEY = 'id'` | same | No |
| `google-oauth2` | The **email** from `https://www.googleapis.com/oauth2/v3/userinfo`, because `SOCIAL_AUTH_GOOGLE_OAUTH2_USE_UNIQUE_USER_ID` is not set | `BaseGoogleAuth.get_user_id` | `sub` from the same userinfo | **Yes**: look up `(google-oauth2, email)` when `(google-oauth2, sub)` misses |
| `microsoft-graph` | Graph `id` from `GET https://graph.microsoft.com/v1.0/me` | `MicrosoftOAuth2.get_user_id` | same | No |
| `azuread-tenant-oauth2` | `sub` of the ID token (verified against the tenant JWKS, RS256, `aud` = client id) | `AzureADTenantOAuth2.get_user_id` | same | No. The plan's `oid` is **not** what is stored; switching would need a rewrite with no way to map old rows, so keep `sub` |
| `auth0` | `sub` of the ID token (`details['user_id'] = payload['sub']`) | `Auth0OAuth2.get_user_id` | same | No |
| `oidc` | `sub` from the **userinfo endpoint** response (`ID_KEY = 'sub'`), not the ID token | `OpenIdConnectAuth` | same | No |

`azuread-oauth2` (multi-tenant, `upn` as uid) is in `AUTHENTICATION_BACKENDS` but has no entry in
`PROVIDER_CONFIG`, so no login button reaches it. It needs no port; the Phase 1 adopt migration should report any
rows with that provider rather than drop them.

## `extra_data`

Every backend stores `auth_time` (Unix seconds of the login). OAuth2 backends add `access_token` and `token_type`.
Then each backend's `EXTRA_DATA`, where an entry is `name`, `(name, alias)` or `(name, alias, discard_if_empty)`
and the value is `response[name] or details[name] or details[alias]`:

| Backend | Keys stored |
| --- | --- |
| `github` | `auth_time`, `access_token`, `token_type`, `id`, `expires` (null: GitHub tokens don't expire), `login` |
| `gitlab` | `auth_time`, `access_token`, `token_type`, `id`, `expires` (from `expires_in`), `refresh_token` |
| `google-oauth2` | `auth_time`, `access_token`, `token_type` (dropped when empty), `refresh_token` (dropped when empty), `expires` (from `expires_in`) |
| `microsoft-graph` | `auth_time`, `access_token`, `token_type` |
| `azuread-tenant-oauth2` | `auth_time`, `access_token`, `token_type`, `id_token`, `refresh_token`, `expires` (`expires_in`), `expires_on`, `not_before`, `first_name` (`given_name`), `last_name` (`family_name`) |
| `auth0` | `auth_time`, `access_token`, `token_type`, `picture`, `id_token` (from `SOCIAL_AUTH_AUTH0_EXTRA_DATA`) |
| `oidc` | `auth_time`, `access_token`, `token_type`, `id_token`, `refresh_token`, `id` (from `sub`) |

Tabby reads only two of these: `github` → `login` (the `github_username` field of `/api/1/user`) and `github` →
`access_token` (the sponsors check). The rest only has to be carried over, not understood. The captured rows in
`social-rows.json` confirm the `github` and `oidc` sets.

## Pipeline behaviour (`SOCIAL_AUTH_PIPELINE` in `settings.py`)

1. `social_details` → `details` = `{username, email, fullname, first_name, last_name}` per backend:
   - GitHub: `login`, `email`. When `/user` has no email, `/user/emails` is fetched and the first **primary**
     entry is used, **whether or not it is verified**.
   - GitLab: `username`, `email`.
   - Google: the local part of the email, and the email.
   - Microsoft: the `userPrincipalName` local part; `mail`, or the UPN if `mail` is empty.
   - Azure AD tenant: `username` is the **full name** (`name` claim); `email` is `upn`.
   - Auth0: `nickname`, `email`.
   - OIDC: `preferred_username`, `email`.
2. `social_uid`: the table above.
3. `auth_allowed`: no whitelist is configured, so always allowed.
4. `social_user`: find `(provider, uid)`. If found and a different user is logged in → `AuthAlreadyAssociated`
   ("This account is already in use."). If found and nobody is logged in → that user.
5. `get_username`: for a new user only. Take `details.username`, or a random `uuid4().hex` if it's empty. Strip
   non-ASCII, then anything outside `[\w.@+_-]`, and cut to 150 characters. While the result is empty or taken,
   use the first 134 characters plus 16 hex characters of a new `uuid4`.
6. `associate_by_email`: only when no user was found yet. Match `email__iexact` against **all** users, including
   inactive ones, with no verified check. Exactly one match → log in as that user. More than one → `AuthException`.
7. `create_user`: `username` + `email`.
8. `associate_user`: insert `(provider, uid, user)`. An IntegrityError race re-runs `social_user`.
9. `load_extra_data`: replace `extra_data` with the set above, on every login.
10. `user_details`: copy `first_name` / `last_name` from `details` when they changed. `username`, `email`,
    `is_active`, `is_staff` and `is_superuser` are **protected**, so an email change at the provider never
    reaches `app_user.email`. The plan's §3.4 step 3 needs correcting: only first and last name are updated.

## OIDC specifics

- Discovery from `SOCIAL_AUTH_OIDC_OIDC_ENDPOINT` + `/.well-known/openid-configuration`.
- `state` and `nonce` are both required. The nonce is stored in `social_auth_nonce` and consumed once.
- The ID token is checked for `iss` (from discovery), `aud` = client id, RS256 against the JWKS, `exp`, `nbf`,
  and `iat` within the last 600 s (`ID_TOKEN_MAX_AGE`).
- `uid` and `details` come from the userinfo response, not from the ID token claims.
