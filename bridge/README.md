# Tabby bridge

The TypeScript that sits between the Tabby Web page and the Tabby app running in the `/terminal` iframe
(`docs/MIGRATION_PLAN.md` §4.4). It replaces `frontend/src/terminal.ts`, `frontend/src/demo.ts` and the Angular
`AppConnectorService`/`SocketProxy`, with no Angular, no RxJS and no runtime dependencies.

```sh
bun install --frozen-lockfile
bun run build       # ../public/bridge/{bridge,terminal,demo}.js (+ .map) and dist/types/*.d.ts
bun run watch       # rebuild on change, unminified
bun test            # unit tests against a fake WebSocket, fetch, timers and iframe
bun run typecheck   # tsc --noEmit
```

## Files

| Built file | Source | Loaded by | Role |
| --- | --- | --- | --- |
| `bridge.js` | `src/bridge.ts` | the main page (Leptos), as `<script type="module">` | Creates `window.tabbyBridge`, serves `__connector__` to the iframe, talks to the API and the gateways |
| `terminal.js` | `src/terminal.ts` | `terminal.html` inside the iframe | Waits for the connector, loads `tabby-web-container` and the plugins from the dist, boots Tabby |
| `demo.js` | `src/demo.ts` | `demo.html` | Upstream's demo: newest version from `api.tabby.sh`, fixed config, sockets that refuse |
| `types/bridge.d.ts` | – | the Rust extern block, as a reference | Declarations for the page API |

Entry names are stable (no content hash), so the server can serve them as `/bridge/<name>.js`. Cache them with
revalidation rather than `immutable`, or add a version query when the page references them.

## Page API: `window.tabbyBridge`

Created when `bridge.js` is evaluated (also exported as `bridge` from the module). All methods are on one `Bridge`
instance.

### Leptos → bridge

```ts
load(options: LoadOptions): Promise<void>
unload(): Promise<void>
flush(): Promise<void>
closeSocket(id: number): void
listSockets(): SocketInfo[]
copyTemporaryConfig(fromId: number, toId: number): void

interface LoadOptions {
  iframe: HTMLIFrameElement
  configId: number
  temporary?: boolean           // anonymous "Temporary config": content stays in this page
  version: string               // e.g. "1.0.200"
  plugins: string[]             // the version's list from /api/1/versions; the bridge orders it
  distUrl: string               // e.g. "/app-dist" (trailing slash ignored)
  gateway: { url: string, authToken: string } | null  // the user's custom gateway, or null to choose per socket
  connectionLimit: number | null                      // null: unlimited
  apiBase?: string              // prefix for /api/1/..., default "" (same origin)
  terminalUrl?: string          // default "/terminal"
}

interface SocketInfo { id: number, host: string, port: number, url: string | null }
```

- `load` flushes pending saves of the previous config, closes the previous terminal's sockets, then sets
  `iframe.src` to `/terminal`. Call it again to switch config or version; there is no separate reload.
- `unload` does the same and sets `iframe.src = 'about:blank'`.
- `flush` writes every debounced save now and resolves once all PATCH requests have settled. Call it before
  navigating away or before a server function that reads the config's content.
- `closeSocket` closes a connection as the connection list's close button did (Tabby sees "Connection closed by
  user").
- `copyTemporaryConfig` gives an anonymous duplicate its own copy of the content (F10); only the bridge holds it.

The bridge does **not** record `last_used_with_version`; the old `loadApp` PATCH belongs in Leptos's
`select_config`.

### Bridge → Leptos

Register once on hydrate; each setter replaces the previous callback, `null` removes it.

```ts
onSockets(fn: (sockets: SocketInfo[]) => void): void              // called at once and on every change
onLimitReached(fn: () => Promise<boolean> | boolean): void        // true: "skip once" and connect anyway
onSaved(fn: (configId: number, modifiedAt: string) => void): void // after each successful PATCH
onSaveFailed(fn: (configId: number, message: string) => void): void
```

Without an `onLimitReached` callback a connection past the limit is refused. The "skip once" session flag
(`upgrade-skip-active`) is the dialog's business, not the bridge's.

### Differences from plan §4.4

- `load` takes one options object instead of five positional arguments: it also needs the iframe, the
  connection limit, the anonymous flag and an optional API base, and an object stays extensible.
- `onSaveFailed`, `listSockets` and `copyTemporaryConfig` were added; the old UI silently dropped save errors.

## Protocol with the terminal iframe

Copied from the Angular app; Tabby's `web-container` depends on every name here.

1. The page sets `iframe.src = '/terminal'` (same origin).
2. `terminal.js` sets `window.__filename = ''` and posts the string `'request-connector'` to `window.parent`
   (target origin `'*'`).
3. The page, on a `message` event whose `data === 'request-connector'` and whose `source` is the iframe's window,
   sets `iframe.contentWindow.__connector__` and posts the string `'connector-ready'` to the iframe.
4. `terminal.js` reads `window.__connector__` and calls `getDistURL()` and `getAppVersion()`. It prefetches
   `<dist>/<version>/tabby-web-container/dist/preload.js` and `bundle.js` in parallel, then evaluates each in
   order as a classic `<script>` with `window.module = { exports: {} }` and `window.exports` set.
5. It shows `app-root` (`display: flex`), then calls
   `window.Tabby.loadPlugins(getPluginsToLoad().map(p => '<dist>/<version>/' + p), progress)`, where `progress`
   sets the width of `.progress .bar`.
6. It calls `window.Tabby.bootstrap({ packageModules, bootstrapData: { config: connector.loadConfig(),
   executable: 'web', isFirstWindow: true, windowID: 1, installedPlugins: [], userPluginsPath: '/' },
   debugMode: false, connector })`. `config` is the unawaited promise, as before.
7. `.pre-bootstrap-spinner` is removed when that settles, success or not.

### `__connector__` (what Tabby calls)

| Method | Returns | Behaviour |
| --- | --- | --- |
| `loadConfig()` | `Promise<string>` | `GET /api/1/configs/<id>` → `content` once per load, then the last saved content. Temporary configs: in-page content, `'{}'` initially |
| `saveConfig(content)` | `Promise<void>` | Resolves at once; `PATCH /api/1/configs/<id> {content}` after 1 s without another save, keyed to this load's config id (F12). Temporary configs: kept in the page |
| `getAppVersion()` | `string` | `LoadOptions.version` |
| `getDistURL()` | `string` | `LoadOptions.distUrl` without a trailing slash |
| `getPluginsToLoad()` | `string[]` | `tabby-core`, `tabby-settings`, `tabby-terminal`, `tabby-ssh`, `tabby-community-color-schemes`, `tabby-web` in that order where present, then the rest in server order |
| `createSocket()` | socket | See below |

A connector stays bound to its own load: after the next `load`, its saves are ignored instead of landing in the
new config.

API requests send cookies (`credentials: 'include'`) and, for non-GET requests, `X-XSRF-TOKEN` from the
`XSRF-TOKEN` cookie when it is readable.

### Sockets (what Tabby's `SocketProxy` polyfill calls)

Tabby subscribes to `connect$`, `data$` and `error$`, and calls `connect({host, port})`, `write(chunk)` and
`close(error?)`. Each emitter has `subscribe(fn) → { unsubscribe }`; `close$` exists but Tabby never listens.

`connect({host, port})`:

1. If `connectionLimit` is set and the open sockets (this one included) exceed it, await `onLimitReached()`;
   false → `error$` "Connection limit reached".
2. Gateway: `LoadOptions.gateway`, else `POST /api/1/gateways/choose {}` → `{url, auth_token}`.
   503 → `error$` "All connection gateways are unavailable right now".
3. `new WebSocket(url)` with `binaryType = 'arraybuffer'` (F6).

The gateway conversation, JSON text frames both ways:

| Gateway sends | Bridge does |
| --- | --- |
| `{"_":"hello"}` | sends `{"_":"hello","version":1,"auth_token":"<token>"}` |
| `{"_":"ready"}` | sends `{"_":"connect","host":"<host>","port":<port>}` |
| `{"_":"connected"}` | emits `connect$`, then sends the writes queued so far, in order |
| `{"_":"error","details":"…"}` | `error$` with `details`, then closes |
| binary frame | `data$` with a `Uint8Array` over the frame |
| WebSocket `error` | `error$` "Failed to connect to the connection gateway at `<url>`", closes |
| WebSocket `close` not asked for | `error$` "The connection gateway closed the connection" (F7) |

`write` queues until `connected` (F5) and drops data after close. `close(error?)` runs once (F8): it closes the
WebSocket, emits `error` if given, completes every emitter, emits `close$` and drops the socket from the list.
Sockets live in the page, so `load`/`unload` closes them ("The terminal was reloaded"); the Angular app left them
open after a config switch.

## Not verified here

The unit tests use fakes. Not exercised against a real Tabby distribution, gateway or browser:

- That the current `tabby-web-container` still awaits `bootstrapData.config` and only uses the socket and
  connector members listed above (taken from plan §4.4's reading of Tabby's `web/polyfills.ts`).
- Loading `terminal.js` as a module script: the dist bundles are still injected as classic scripts, which is what
  they expect, but the module script itself runs deferred.
- The real gateway's frame handling, and CSRF/CORS behaviour of the Rust API for split deployments.

## What the rest of the build needs

- `public/terminal.html` and `public/demo.html` load `/bridge/terminal.js` and `/bridge/demo.js` as module
  scripts; the spinner styles live in `terminal.html`.
- The build writes into `public/bridge/` (plan §5), which cargo-leptos copies to `target/site/bridge/`; the server
  serves that at `/bridge/*`.
- Dockerfile: an `oven/bun` stage running `bun install --frozen-lockfile && bun run build` in `bridge/`, copied
  into the runtime image.
- CI: `bun install --frozen-lockfile`, `bun run typecheck`, `bun test`, `bun run build`. ESLint 9 is not set up yet.
