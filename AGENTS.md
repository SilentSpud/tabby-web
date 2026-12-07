# AGENTS.md

Project-specific guidance for AI coding agents.

Tabby Web serves the [Tabby terminal](https://github.com/Eugeny/tabby) as a web app and runs the config sync
service the desktop app talks to. This checkout is a fork with three remotes:

| Remote | Where | Role |
| --- | --- | --- |
| `origin` | `ssh://git@git.silentspud.com:222/silentspud/tabby-web.git` | Primary. Branches are pushed and pull requests opened here |
| `github` | `SilentSpud/tabby-web` on GitHub | The GitHub fork, used only to offer changes upstream |
| `upstream` | `Eugeny/tabby-web` | The original project |

Upstream is unmaintained but still merges fixes, so keep a change small enough to offer back unless it is fork-only.

## Repository layout

Two halves that share nothing but the Dockerfile. Nothing but config, docs and the Compose files lives at the root.

| Path | What it is |
| --- | --- |
| `backend/` | Django 3.2 + Django REST Framework, managed by Poetry. Serves the API, the login flow, the built frontend (WhiteNoise) and the Tabby app distributions |
| `backend/tabby/settings.py` | All configuration, read from the environment (`.env` at the repo root via `python-dotenv`) |
| `backend/tabby/app/api/` | REST endpoints, one module per resource (`auth`, `config`, `user`, `gateway`, `app_version`) |
| `backend/tabby/app/management/commands/add_version.py` | Downloads a `tabby-web-container` release from npm into `APP_DIST_STORAGE` |
| `backend/tabby/app/migrations/` | Django migrations. Excluded from flake8 |
| `frontend/` | Angular 12 app built with webpack and Yarn 1. `src/app` is the main UI, `src/login` the login page, `src/common` services both share. Templates are Pug (`*.component.pug`) |
| `frontend/src/server.ts`, `index.server.ts` | Angular Universal SSR build (`build:server`) |
| `docs/DEPLOYMENT.md` | The deployment guide: Compose, reverse proxies, OAuth setup, troubleshooting |
| `Dockerfile` | Multi-stage: frontend build → backend build (collects static, bundles one Tabby version) → runtime image |

`backend/node_modules/.yarn-integrity` and `backend/yarn.lock` are stray tracked files from upstream. Leave them
alone rather than deleting them in an unrelated change.

## Commands

| Command | Where | Purpose |
| --- | --- | --- |
| `yarn` | `frontend/` | Install frontend dependencies |
| `yarn run build` / `yarn run watch` | `frontend/` | Build to `frontend/build`, which the backend serves |
| `yarn run lint` | `frontend/` | ESLint over `src` (`plugin:@typescript-eslint/all`, no semicolons, 2-space indent) |
| `poetry install` | `backend/` | Install backend dependencies |
| `poetry run ./manage.py migrate` | `backend/` | Set up the database |
| `poetry run ./manage.py add_version <version>` | `backend/` | Install a Tabby app distribution |
| `PORT=9000 poetry run gunicorn --reload` | `backend/` | Run the backend |
| `poetry run flake8 .` | `backend/` | Lint the backend |
| `docker compose up -d` | root | Full stack with MariaDB on port 9090 |

CI (`.github/workflows/lint.yml`) runs only the two linters; both must pass before every commit. There is no test
suite. When a change can't be checked beyond lint, say what was and wasn't run - don't claim a login flow works
unless it was exercised against a real or local provider.

## Old toolchain, pinned on purpose

The Docker image builds on `node:12-alpine` and `python:3.7-alpine`; CI lints on Node 14; `pyproject.toml` allows
Python `^3.7`. The README asks for newer versions for local work, but the image is what ships. Code must still run
on Python 3.7 (no `match`, no `X | Y` type unions, no `dict | dict`) and build under Angular 12 / TypeScript 4.x.
Bumping a runtime or a major dependency is its own change on a `deps/` branch, never a side effect of a feature.

## Configuration

Settings come from environment variables, listed once in the `for key in [...]` loop in `settings.py` and assigned
with `globals()`. A new variable goes in that list, then in the README's environment section, the commented
examples in `docker-compose.yml`, and `docs/DEPLOYMENT.md` where it concerns deployment - in the same commit.
Never commit a real secret, `.env`, or an `app-dist/` download.

### Adding an auth provider

Login buttons are built from what is configured, so a provider has four places to touch:

1. Its `social_core` backend in `AUTHENTICATION_BACKENDS` (`settings.py`).
2. Its variables in the environment loop, plus any scope or extra-data setting beside the others.
3. An entry in `PROVIDER_CONFIG` (`backend/tabby/app/api/auth.py`), keyed by the backend's `name`. If it needs more
   than `_KEY` and `_SECRET` to work, add that check to `is_provider_configured`.
4. The README's provider table and callback URL (`/api/1/auth/social/complete/<backend name>/`), the
   `docker-compose.yml` comments and the OAuth section of `docs/DEPLOYMENT.md`.

## Database

Change a model, then run `poetry run ./manage.py makemigrations` and commit the generated file. Never edit a
migration that has already been committed. MariaDB/MySQL is the default deployment and SQLite the common dev setup;
avoid anything only one of them supports.

## Security

The backend issues sync tokens to the desktop app and signs connection-gateway credentials
(`CONNECTION_GATEWAY_AUTH_*`). Don't log tokens, secrets or config contents, and don't widen
`CORS_ALLOWED_ORIGINS`, `ALLOWED_HOSTS` or `SOCIAL_AUTH_ALLOWED_REDIRECT_HOSTS` without saying why in the commit body.
A user may only ever read or write their own configs: check ownership in every queryset an endpoint touches.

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

Version bumps go through `bumpversion` (`.bumpversion.cfg`), which updates `frontend/package.json` and
`backend/pyproject.toml` together and tags the commit. Don't edit either version by hand.

## Comments

Terse. One line is the median here and three is already long - match that in Python, TypeScript, Pug and shell
alike. Explain *why*: a provider's quirk, a constraint, a decision that reads as a mistake without it. Never restate
what the line does, and leave code that holds no surprise uncommented. Prefer tightening an existing comment to
adding one beside it.
