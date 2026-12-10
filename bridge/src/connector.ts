import { CONNECTOR_READY, REQUEST_CONNECTOR } from './protocol'
import type { TabbyConnector, TabbySocket } from './protocol'
import { serveConnector } from './remote'
import type { PortLike } from './remote'
import { GatewaySocket, asError } from './socket'
import type { GatewayCredentials, GatewaySocketHost, WebSocketFactory } from './socket'

export const SAVE_DEBOUNCE_MS = 1000

export interface IframeLike {
  src: string
  readonly contentWindow: (Record<string, unknown> & {
    postMessage: (message: unknown, targetOrigin: string, transfer?: unknown[]) => void
  }) | null
}

export interface MessageEventLike {
  data: unknown
  source: unknown
  origin?: string
}

export interface WindowLike {
  addEventListener: (type: 'message', listener: (event: MessageEventLike) => void) => void
  removeEventListener: (type: 'message', listener: (event: MessageEventLike) => void) => void
}

export interface BridgeEnv {
  window: WindowLike
  fetch: (url: string, init: RequestInit) => Promise<Response>
  WebSocket: WebSocketFactory
  setTimeout: (fn: () => void, ms: number) => unknown
  clearTimeout: (handle: unknown) => void
  readCookie: (name: string) => string | null
  // This page's origin, and the Tabby app's when it is served from its own (`APP_ORIGIN`); unset in unit tests
  // that only need the same-origin terminal.
  origin?: string
  appOrigin?: string | null
  createChannel?: () => { port1: PortLike, port2: unknown }
}

export interface LoadOptions {
  iframe: IframeLike
  configId: number
  // An anonymous "Temporary config": content lives only in this page, never on the server.
  temporary?: boolean
  version: string
  // The user's custom gateway, or null to ask `POST /api/1/gateways/choose` per connection (through the relay).
  gateway: GatewayCredentials | null
  // Open sockets allowed before `onLimitReached` is asked; null for unlimited.
  connectionLimit: number | null
  // Prefix for `/api/1/...` requests; '' when the API is on this origin.
  apiBase?: string
  terminalUrl?: string
}

export interface SocketInfo {
  id: number
  host: string
  port: number
  url: string | null
}

type SocketsListener = (sockets: SocketInfo[]) => void
type LimitListener = () => Promise<boolean> | boolean
type SavedListener = (configId: number, modifiedAt: string) => void
type SaveFailedListener = (configId: number, message: string) => void

interface PendingSave {
  content: string
  apiBase: string
  timer: unknown
}

export class Bridge {
  private options: LoadOptions | null = null
  private connector: PageConnector | null = null
  // The cross-origin terminal's end of the connector, while one is loaded
  private port: { close: () => void } | null = null
  private readonly sockets = new Map<number, GatewaySocket>()
  private nextSocketId = 1
  private readonly pendingSaves = new Map<number, PendingSave>()
  private readonly inFlight = new Set<Promise<void>>()
  private readonly temporaryContent = new Map<number, string>()

  private socketsListener: SocketsListener | null = null
  private limitListener: LimitListener | null = null
  private savedListener: SavedListener | null = null
  private saveFailedListener: SaveFailedListener | null = null

  constructor (private readonly env: BridgeEnv) {
    env.window.addEventListener('message', this.onMessage)
  }

  onSockets (fn: SocketsListener | null): void {
    this.socketsListener = fn
    fn?.(this.listSockets())
  }

  onLimitReached (fn: LimitListener | null): void {
    this.limitListener = fn
  }

  onSaved (fn: SavedListener | null): void {
    this.savedListener = fn
  }

  onSaveFailed (fn: SaveFailedListener | null): void {
    this.saveFailedListener = fn
  }

  // Boots `version` with `configId` in the iframe. Saves still pending for the previous config are written first.
  async load (options: LoadOptions): Promise<void> {
    await this.teardown()
    this.options = options
    if (options.temporary && !this.temporaryContent.has(options.configId)) {
      this.temporaryContent.set(options.configId, '{}')
    }
    this.connector = new PageConnector(this, options)
    options.iframe.src = this.terminalUrl(options)
  }

  async unload (): Promise<void> {
    const iframe = this.options?.iframe
    await this.teardown()
    this.options = null
    if (iframe) {
      iframe.src = 'about:blank'
    }
  }

  // Writes every debounced save now and waits for all requests in flight.
  async flush (): Promise<void> {
    for (const [configId, pending] of [...this.pendingSaves]) {
      this.env.clearTimeout(pending.timer)
      this.pendingSaves.delete(configId)
      this.track(this.persist(configId, pending))
    }
    while (this.inFlight.size) {
      await Promise.all([...this.inFlight])
    }
  }

  closeSocket (id: number): void {
    this.sockets.get(id)?.close(new Error('Connection closed by user'))
  }

  listSockets (): SocketInfo[] {
    const list: SocketInfo[] = []
    for (const socket of this.sockets.values()) {
      if (socket.options) {
        list.push({ id: socket.id, host: socket.options.host, port: socket.options.port, url: socket.url })
      }
    }
    return list
  }

  // F10: an anonymous duplicate needs its own copy of the content, which only the bridge holds.
  copyTemporaryConfig (fromId: number, toId: number): void {
    this.temporaryContent.set(toId, this.temporaryContent.get(fromId) ?? '{}')
  }

  dispose (): void {
    this.env.window.removeEventListener('message', this.onMessage)
  }

  // Called by PageConnector.

  async readConfig (options: LoadOptions): Promise<string> {
    if (options.temporary) {
      return this.temporaryContent.get(options.configId) ?? '{}'
    }
    const response = await this.request(options, 'GET', `/api/1/configs/${options.configId}`)
    if (!response.ok) {
      throw new Error(`Couldn't load the config (HTTP ${response.status})`)
    }
    const body = await response.json() as { content?: unknown }
    return typeof body.content === 'string' ? body.content : '{}'
  }

  // F12: the pending save is keyed by its own config id, not whichever config is active when the timer fires.
  scheduleSave (options: LoadOptions, content: string): void {
    if (options.temporary) {
      this.temporaryContent.set(options.configId, content)
      return
    }
    const configId = options.configId
    const previous = this.pendingSaves.get(configId)
    if (previous) {
      this.env.clearTimeout(previous.timer)
    }
    const timer = this.env.setTimeout(() => {
      const pending = this.pendingSaves.get(configId)
      if (pending && pending.timer === timer) {
        this.pendingSaves.delete(configId)
        this.track(this.persist(configId, pending))
      }
    }, SAVE_DEBOUNCE_MS)
    this.pendingSaves.set(configId, { content, apiBase: options.apiBase ?? '', timer })
  }

  createSocket (options: LoadOptions): TabbySocket {
    const host: GatewaySocketHost = {
      WebSocket: this.env.WebSocket,
      chooseGateway: async () => {
        return options.gateway ?? this.chooseGateway(options)
      },
      admit: async socket => this.admit(socket, options),
      changed: () => { this.emitSockets() },
      released: socket => {
        this.sockets.delete(socket.id)
        this.emitSockets()
      },
    }
    const socket = new GatewaySocket(this.nextSocketId++, host)
    this.sockets.set(socket.id, socket)
    return socket
  }

  private terminalUrl (options: LoadOptions): string {
    return options.terminalUrl ?? (this.env.appOrigin ? `${this.env.appOrigin}/terminal` : '/terminal')
  }

  // The terminal's origin when it differs from this page's, else null.
  private crossOrigin (options: LoadOptions): string | null {
    if (this.env.origin === undefined) {
      return null
    }
    const origin = new URL(this.terminalUrl(options), this.env.origin).origin
    return origin === this.env.origin ? null : origin
  }

  private readonly onMessage = (event: MessageEventLike): void => {
    if (event.data !== REQUEST_CONNECTOR || !this.options || !this.connector) {
      return
    }
    const target = this.options.iframe.contentWindow
    if (!target || (event.source != null && event.source !== target)) {
      return
    }
    const origin = this.crossOrigin(this.options)
    if (origin === null) {
      target['__connector__'] = this.connector
      target.postMessage(CONNECTOR_READY, '*')
      return
    }
    // Another origin can't be handed an object: it gets a port, and only if it is the frame and origin we loaded
    if (event.source !== target || event.origin !== origin || !this.env.createChannel) {
      return
    }
    const channel = this.env.createChannel()
    this.port?.close()
    this.port = serveConnector(this.connector, channel.port1)
    target.postMessage(CONNECTOR_READY, origin, [channel.port2])
  }

  private async teardown (): Promise<void> {
    if (this.connector) {
      this.connector.detach()
      this.connector = null
    }
    this.port?.close()
    this.port = null
    // Sockets live in this page, not the iframe, so reloading the iframe alone would leave them open.
    for (const socket of [...this.sockets.values()]) {
      socket.close(new Error('The terminal was reloaded'))
    }
    this.sockets.clear()
    this.emitSockets()
    await this.flush()
  }

  private async admit (socket: GatewaySocket, options: LoadOptions): Promise<boolean> {
    const limit = options.connectionLimit
    if (limit === null) {
      return true
    }
    const open = [...this.sockets.values()].filter(x => !x.isClosed && x.id <= socket.id).length
    if (open <= limit) {
      return true
    }
    if (!this.limitListener) {
      return false
    }
    return Boolean(await this.limitListener())
  }

  private async chooseGateway (options: LoadOptions): Promise<GatewayCredentials> {
    const response = await this.request(options, 'POST', '/api/1/gateways/choose', {})
    if (response.status === 503) {
      throw new Error('All connection gateways are unavailable right now')
    }
    // 403: not logged in (CONNECTION_GATEWAY_REQUIRE_LOGIN); 429: the server's per-user limits. Both explain.
    if (response.status === 403 || response.status === 429) {
      const detail = await response.json().then((b: { detail?: unknown }) => b.detail, () => undefined)
      if (typeof detail === 'string' && detail) {
        throw new Error(detail)
      }
    }
    if (!response.ok) {
      throw new Error(`Couldn't choose a connection gateway (HTTP ${response.status})`)
    }
    const body = await response.json() as { url?: unknown, auth_token?: unknown }
    if (typeof body.url !== 'string' || typeof body.auth_token !== 'string') {
      throw new Error('The server returned an invalid connection gateway')
    }
    // The server's relay: a path on the API's origin, opened as a WebSocket. The auth token is a relay ticket.
    return { url: this.webSocketUrl(options, body.url), authToken: body.auth_token }
  }

  private webSocketUrl (options: LoadOptions, url: string): string {
    if (!url.startsWith('/')) {
      return url
    }
    const resolved = new URL(`${options.apiBase ?? ''}${url}`, this.env.origin ?? 'http://localhost')
    resolved.protocol = resolved.protocol === 'https:' ? 'wss:' : 'ws:'
    return resolved.toString()
  }

  private async persist (configId: number, save: PendingSave): Promise<void> {
    try {
      const response = await this.request({ apiBase: save.apiBase }, 'PATCH', `/api/1/configs/${configId}`, { content: save.content })
      if (!response.ok) {
        throw new Error(`HTTP ${response.status}`)
      }
      const body = await response.json() as { modified_at?: unknown }
      this.savedListener?.(configId, typeof body.modified_at === 'string' ? body.modified_at : '')
    } catch (err) {
      this.saveFailedListener?.(configId, `Couldn't save the config: ${asError(err).message}`)
    }
  }

  private track (promise: Promise<void>): void {
    this.inFlight.add(promise)
    void promise.finally(() => this.inFlight.delete(promise))
  }

  private async request (options: { apiBase?: string }, method: string, path: string, body?: unknown): Promise<Response> {
    const headers: Record<string, string> = { Accept: 'application/json' }
    if (body !== undefined) {
      headers['Content-Type'] = 'application/json'
    }
    const xsrf = this.env.readCookie('XSRF-TOKEN')
    if (xsrf !== null && method !== 'GET') {
      headers['X-XSRF-TOKEN'] = xsrf
    }
    const init: RequestInit = { method, headers, credentials: 'include' }
    if (body !== undefined) {
      init.body = JSON.stringify(body)
    }
    return this.env.fetch(`${options.apiBase ?? ''}${path}`, init)
  }

  private emitSockets (): void {
    this.socketsListener?.(this.listSockets())
  }
}

// The object Tabby sees as `window.__connector__`, bound to one load so a late save can't cross configs.
export class PageConnector implements TabbyConnector {
  private content: Promise<string> | null = null
  private attached = true

  constructor (
    private readonly bridge: Bridge,
    private readonly options: LoadOptions,
  ) { }

  detach (): void {
    this.attached = false
  }

  async loadConfig (): Promise<string> {
    this.content ??= this.bridge.readConfig(this.options)
    return this.content
  }

  async saveConfig (content: string): Promise<void> {
    this.content = Promise.resolve(content)
    if (this.attached) {
      this.bridge.scheduleSave(this.options, content)
    }
  }

  getAppVersion (): string {
    return this.options.version
  }


  createSocket (): TabbySocket {
    return this.bridge.createSocket(this.options)
  }
}
