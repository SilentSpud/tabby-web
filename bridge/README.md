# Tabby bridge

The TypeScript that sits between the Tabby Web page and the Tabby app running in the `/terminal` iframe
(`docs/MIGRATION_PLAN.md` §4.4). It replaces the Angular `AppConnectorService`/`SocketProxy`, with no Angular, no
RxJS and no runtime dependencies. The app's side of it is `webapp/src/platform/`.

```sh
bun install --frozen-lockfile
bun run build       # ../public/bridge/bridge.js (+ .map) and dist/types/*.d.ts
bun run watch       # rebuild on change, unminified
bun test            # unit tests against a fake WebSocket, fetch, timers and iframe
bun run typecheck   # tsc --noEmit
```

## Files

| Built file | Source | Loaded by | Role |
| --- | --- | --- | --- |
| `bridge.js` | `src/bridge.ts` | the main page (Leptos), as `<script type="module">` | Creates `window.tabbyBridge`, serves `__connector__` to the iframe, talks to the API and the gateways |
| `types/bridge.d.ts` | – | the Rust extern block, as a reference | Declarations for the page API |

Entry names are stable (no content hash), so the server serves `/bridge/<name>.js` with `Cache-Control: no-cache`
(revalidated on every use) rather than `immutable`.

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
  version: string               // the bundled app's, from /api/1/versions
  gateway: { url: string, authToken: string } | null  // the user's custom gateway, or null to choose per socket
  connectionLimit: number | null                      // null: unlimited
  apiBase?: string              // prefix for /api/1/..., default "" (same origin)
  terminalUrl?: string          // default "/terminal", or "<APP_ORIGIN>/terminal" from the page's meta tag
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

1. The page sets `iframe.src = '/terminal'` (same origin), which serves the app's `index.html`.
2. The app (`webapp/src/platform/connector.ts`) posts the string `'request-connector'` to `window.parent`
   (target origin `'*'`), and also polls for `window.__connector__`.
3. The page, on a `message` event whose `data === 'request-connector'` and whose `source` is the iframe's window,
   sets `iframe.contentWindow.__connector__` and posts the string `'connector-ready'` to the iframe.
4. The app boots on the web platform with that connector: config through `loadConfig`/`saveConfig`, connections
   through `createSocket`.

### The terminal on its own origin (`APP_ORIGIN`)

When the server sets `APP_ORIGIN`, the page's `<head>` has `<meta name="tabby-app-origin" content="<origin>">`
and the bridge loads `<origin>/terminal` instead. It can't hand an object to another origin, so step 3 changes:
on `request-connector` from the iframe's window **and** from that origin, it posts `'connector-ready'` to that
origin only, with a `MessagePort`. The page answers the same calls over the port (`src/remote.ts`, the app's side
in `webapp/src/platform/remote.ts`); the app wraps it in a connector and sets its own `window.__connector__`.

| app → page | page → app |
| --- | --- |
| | `{_: 'hello', version}` first, once |
| `{id, call: 'loadConfig'}` | `{id, result}` or `{id, error}` |
| `{id, call: 'saveConfig', content}` | `{id}` or `{id, error}` |
| `{call: 'createSocket', socket}` | `{socket, event: 'connect' \| 'close'}`, `{socket, event: 'data', data}`, `{socket, event: 'error', message}` |
| `{id, call: 'connect', socket, host, port}` | `{id}` or `{id, error}` |
| `{call: 'write', socket, data}`, `{call: 'close', socket, error?}` | |

The page drops anything malformed. The app never sees the page, its cookies or a gateway token or relay ticket, and the port
closes on the next `load`/`unload`.

### `__connector__` (what Tabby calls)

| Method | Returns | Behaviour |
| --- | --- | --- |
| `loadConfig()` | `Promise<string>` | `GET /api/1/configs/<id>` → `content` once per load, then the last saved content. Temporary configs: in-page content, `'{}'` initially |
| `saveConfig(content)` | `Promise<void>` | Resolves at once; `PATCH /api/1/configs/<id> {content}` after 1 s without another save, keyed to this load's config id (F12). Temporary configs: kept in the page |
| `getAppVersion()` | `string` | `LoadOptions.version` |
| `createSocket()` | socket | See below |

A connector stays bound to its own load: after the next `load`, its saves are ignored instead of landing in the
new config.

API requests send cookies (`credentials: 'include'`) and, for non-GET requests, `X-XSRF-TOKEN` from the
`XSRF-TOKEN` cookie when it is readable.

### Sockets (what the app's web platform calls)

The app subscribes to `connect$`, `data$` and `error$`, and calls `connect({host, port})`, `write(chunk)` and
`close(error?)`. Each emitter has `subscribe(fn) → { unsubscribe }`; `close$` exists but Tabby never listens.

`connect({host, port})`:

1. If `connectionLimit` is set and the open sockets (this one included) exceed it, await `onLimitReached()`;
   false → `error$` "Connection limit reached".
2. Gateway: `LoadOptions.gateway`, else `POST /api/1/gateways/choose {}` → `{url, auth_token}`. For the shared
   gateways `url` is the server's relay, `/api/1/gateways/connect`, opened as `ws(s)://` on the API's origin, and
   `auth_token` a one-time relay ticket; the relay speaks the same protocol and keeps the gateway's token.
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

The unit tests use fakes; `bun run test:e2e` drives the real page, API and Tabby app in a browser. Its SSH check
runs a throwaway OpenSSH server (`/usr/sbin/sshd`, skipped without it) and a stand-in gateway speaking the protocol
above (`e2e/ssh.ts`). Not exercised: the real gateway's frame handling, and CSRF/CORS behaviour for split
deployments.

## What the rest of the build needs

- The build writes into `public/bridge/` (plan §5), which cargo-leptos copies to `target/site/bridge/`; the server
  serves that at `/bridge/*`.
- Dockerfile: an `oven/bun` stage running `bun install --frozen-lockfile && bun run build` in `bridge/`.
- CI: `bun install --frozen-lockfile`, `bun run typecheck`, `bun test`, `bun run build`.
