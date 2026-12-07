import { Emitter } from './emitter'
import type { ServiceMessage, SocketOptions, TabbySocket } from './protocol'

export interface GatewayCredentials {
  url: string
  authToken: string
}

// The parts of `WebSocket` the socket uses, so tests can pass a fake.
export interface WebSocketLike {
  binaryType: string
  readonly readyState: number
  onopen: ((ev: unknown) => void) | null
  onmessage: ((ev: { data: unknown }) => void) | null
  onerror: ((ev: unknown) => void) | null
  onclose: ((ev: unknown) => void) | null
  send: (data: string | Uint8Array) => void
  close: () => void
}

export type WebSocketFactory = new (url: string) => WebSocketLike

export interface GatewaySocketHost {
  WebSocket: WebSocketFactory
  chooseGateway: () => Promise<GatewayCredentials>
  // Resolves false to refuse the connection (over the limit and not skipped).
  admit: (socket: GatewaySocket) => Promise<boolean>
  changed: (socket: GatewaySocket) => void
  released: (socket: GatewaySocket) => void
}

export class GatewaySocket implements TabbySocket {
  readonly connect$ = new Emitter<void>()
  readonly data$ = new Emitter<Uint8Array>()
  readonly error$ = new Emitter<Error>()
  readonly close$ = new Emitter<void>()

  options: SocketOptions | null = null
  url: string | null = null

  private authToken = ''
  private webSocket: WebSocketLike | null = null
  private pending: Uint8Array[] = []
  private connected = false
  private closed = false

  constructor (
    readonly id: number,
    private readonly host: GatewaySocketHost,
  ) { }

  get isClosed (): boolean {
    return this.closed
  }

  async connect (options: SocketOptions): Promise<void> {
    this.options = options
    this.host.changed(this)

    let admitted = false
    try {
      admitted = await this.host.admit(this)
    } catch {
      admitted = false
    }
    if (this.closed) {
      return
    }
    if (!admitted) {
      this.close(new Error('Connection limit reached'))
      return
    }

    let gateway: GatewayCredentials | null = null
    try {
      gateway = await this.host.chooseGateway()
    } catch (err) {
      this.close(asError(err))
      return
    }
    if (this.closed) {
      return
    }
    this.url = gateway.url
    this.authToken = gateway.authToken
    this.host.changed(this)

    let ws: WebSocketLike | null = null
    try {
      ws = new this.host.WebSocket(gateway.url)
    } catch (err) {
      this.close(asError(err))
      return
    }
    this.webSocket = ws
    // F6: frames arrive as ArrayBuffer, so no per-frame `await blob.arrayBuffer()` and no reordering.
    ws.binaryType = 'arraybuffer'
    ws.onerror = () => {
      this.close(new Error(`Failed to connect to the connection gateway at ${gateway.url}`))
    }
    ws.onmessage = event => {
      if (typeof event.data === 'string') {
        this.handleServiceMessage(parseServiceMessage(event.data))
      } else if (event.data instanceof ArrayBuffer) {
        this.data$.next(new Uint8Array(event.data))
      } else if (ArrayBuffer.isView(event.data)) {
        const view = event.data
        this.data$.next(new Uint8Array(view.buffer, view.byteOffset, view.byteLength))
      }
    }
    // F7: Tabby ignores close$, so a close nobody asked for has to surface as an error.
    ws.onclose = () => {
      this.close(new Error('The connection gateway closed the connection'))
    }
  }

  // F5: keystrokes typed before the gateway says `connected` would land inside the JSON handshake.
  write (chunk: Uint8Array): void {
    if (this.closed) {
      return
    }
    if (!this.connected || !this.webSocket) {
      this.pending.push(chunk)
      return
    }
    this.webSocket.send(chunk)
  }

  // F8: idempotent, so `onerror` followed by `onclose` only reports once.
  close (error?: Error): void {
    if (this.closed) {
      return
    }
    this.closed = true
    this.pending = []
    const ws = this.webSocket
    if (ws) {
      ws.onopen = ws.onmessage = ws.onerror = ws.onclose = null
      try {
        ws.close()
      } catch { }
    }
    if (error) {
      this.error$.next(error)
    }
    this.connect$.complete()
    this.data$.complete()
    this.error$.complete()
    this.close$.next()
    this.close$.complete()
    this.host.released(this)
  }

  private handleServiceMessage (msg: ServiceMessage | null): void {
    if (!msg) {
      console.warn('Unparseable message from the connection gateway')
      return
    }
    if (msg._ === 'hello') {
      this.send({ _: 'hello', version: 1, auth_token: this.authToken })
    } else if (msg._ === 'ready') {
      this.send({ _: 'connect', host: this.options?.host ?? '', port: this.options?.port ?? 0 })
    } else if (msg._ === 'connected') {
      this.connected = true
      this.connect$.next()
      this.connect$.complete()
      const queued = this.pending
      this.pending = []
      for (const chunk of queued) {
        this.webSocket?.send(chunk)
      }
    } else if (msg._ === 'error') {
      const details = typeof msg['details'] === 'string' ? msg['details'] : 'Connection gateway error'
      console.error('Connection gateway error:', details)
      this.close(new Error(details))
    } else {
      console.warn('Unknown service message type', msg._)
    }
  }

  private send (msg: ServiceMessage): void {
    this.webSocket?.send(JSON.stringify(msg))
  }
}

function parseServiceMessage (text: string): ServiceMessage | null {
  try {
    const value: unknown = JSON.parse(text)
    if (value && typeof value === 'object' && typeof (value as { _?: unknown })._ === 'string') {
      return value as ServiceMessage
    }
  } catch { }
  return null
}

export function asError (err: unknown): Error {
  return err instanceof Error ? err : new Error(String(err))
}
