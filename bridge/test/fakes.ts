import { Bridge } from '../src/connector'
import type { BridgeEnv, IframeLike, LoadOptions, MessageEventLike } from '../src/connector'
import type { WebSocketLike } from '../src/socket'

export class FakeWebSocket implements WebSocketLike {
  static instances: FakeWebSocket[] = []

  binaryType = 'blob'
  readyState = 0
  onopen: ((ev: unknown) => void) | null = null
  onmessage: ((ev: { data: unknown }) => void) | null = null
  onerror: ((ev: unknown) => void) | null = null
  onclose: ((ev: unknown) => void) | null = null
  sent: (string | Uint8Array)[] = []
  closeCalls = 0

  constructor (readonly url: string) {
    FakeWebSocket.instances.push(this)
  }

  static last (): FakeWebSocket {
    const ws = FakeWebSocket.instances.at(-1)
    if (!ws) {
      throw new Error('no WebSocket was opened')
    }
    return ws
  }

  send (data: string | Uint8Array): void {
    this.sent.push(data)
  }

  close (): void {
    this.closeCalls++
    this.readyState = 3
  }

  open (): void {
    this.readyState = 1
    this.onopen?.({})
  }

  serverJson (msg: unknown): void {
    this.onmessage?.({ data: JSON.stringify(msg) })
  }

  serverBinary (bytes: number[]): void {
    this.onmessage?.({ data: new Uint8Array(bytes).buffer })
  }

  // A real failed connection fires `error` and then `close`.
  fail (): void {
    this.onerror?.({})
    this.onclose?.({})
  }

  remoteClose (): void {
    this.readyState = 3
    this.onclose?.({})
  }

  // The JSON frames the client sent, parsed.
  serviceMessages (): unknown[] {
    return this.sent.filter((x): x is string => typeof x === 'string').map(x => JSON.parse(x) as unknown)
  }

  binaryFrames (): number[][] {
    return this.sent.filter((x): x is Uint8Array => typeof x !== 'string').map(x => [...x])
  }
}

export class FakeTimers {
  private next = 1
  private readonly queue = new Map<number, { fn: () => void, at: number }>()
  now = 0

  setTimeout = (fn: () => void, ms: number): unknown => {
    const id = this.next++
    this.queue.set(id, { fn, at: this.now + ms })
    return id
  }

  clearTimeout = (handle: unknown): void => {
    this.queue.delete(handle as number)
  }

  get pending (): number {
    return this.queue.size
  }

  advance (ms: number): void {
    this.now += ms
    for (const [id, t] of [...this.queue].sort((a, b) => a[1].at - b[1].at)) {
      if (t.at <= this.now) {
        this.queue.delete(id)
        t.fn()
      }
    }
  }
}

export class FakeWindow {
  private readonly listeners = new Set<(event: MessageEventLike) => void>()

  addEventListener (_type: 'message', fn: (event: MessageEventLike) => void): void {
    this.listeners.add(fn)
  }

  removeEventListener (_type: 'message', fn: (event: MessageEventLike) => void): void {
    this.listeners.delete(fn)
  }

  dispatch (event: MessageEventLike): void {
    for (const fn of this.listeners) {
      fn(event)
    }
  }
}

export class FakeIframe implements IframeLike {
  src = ''
  readonly posted: unknown[] = []
  readonly targets: { origin: string, transfer: unknown[] }[] = []
  readonly contentWindow: Record<string, unknown> & {
    postMessage: (message: unknown, targetOrigin: string, transfer?: unknown[]) => void
  }

  constructor () {
    const { posted, targets } = this
    this.contentWindow = {
      postMessage: (message: unknown, origin: string, transfer: unknown[] = []) => {
        posted.push(message)
        targets.push({ origin, transfer })
      },
    }
  }
}

export interface FetchCall {
  url: string
  method: string
  headers: Record<string, string>
  body: unknown
}

export type Route = (call: FetchCall) => { status: number, body?: unknown } | Promise<{ status: number, body?: unknown }>

export class FakeFetch {
  readonly calls: FetchCall[] = []

  constructor (private readonly route: Route) { }

  fetch = async (url: string, init: RequestInit): Promise<Response> => {
    const call: FetchCall = {
      url,
      method: init.method ?? 'GET',
      headers: { ...(init.headers as Record<string, string>) },
      body: typeof init.body === 'string' ? JSON.parse(init.body) as unknown : undefined,
    }
    this.calls.push(call)
    const res = await this.route(call)
    return new Response(res.body === undefined ? null : JSON.stringify(res.body), { status: res.status })
  }
}

export function setup (route: Route = () => ({ status: 404 }), extraEnv: Partial<BridgeEnv> = {}): {
  bridge: Bridge
  win: FakeWindow
  timers: FakeTimers
  http: FakeFetch
  iframe: FakeIframe
  options: (extra?: Partial<LoadOptions>) => LoadOptions
} {
  FakeWebSocket.instances = []
  const win = new FakeWindow()
  const timers = new FakeTimers()
  const http = new FakeFetch(route)
  const iframe = new FakeIframe()
  const env: BridgeEnv = {
    window: win,
    fetch: http.fetch,
    WebSocket: FakeWebSocket,
    setTimeout: timers.setTimeout,
    clearTimeout: timers.clearTimeout,
    readCookie: name => name === 'XSRF-TOKEN' ? 'xsrf-value' : null,
    ...extraEnv,
  }
  const bridge = new Bridge(env)
  const options = (extra: Partial<LoadOptions> = {}): LoadOptions => ({
    iframe,
    configId: 7,
    version: '1.0.200',
    gateway: null,
    connectionLimit: null,
    ...extra,
  })
  return { bridge, win, timers, http, iframe, options }
}

// Lets queued promise callbacks run.
export async function tick (times = 5): Promise<void> {
  for (let i = 0; i < times; i++) {
    await new Promise(resolve => { setImmediate(resolve) })
  }
}
