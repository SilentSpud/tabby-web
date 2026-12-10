import { beforeEach, describe, expect, test } from 'bun:test'
import type { TabbySocket } from '../src/protocol'
import { FakeWebSocket, setup, tick } from './fakes'
import type { Route } from './fakes'

const GATEWAY = { url: 'wss://gw.example:9000', auth_token: 'gw-token' }

const chooseOk: Route = call => call.url === '/api/1/gateways/choose' ? { status: 200, body: GATEWAY } : { status: 404 }

interface Recorded {
  connected: number
  data: number[][]
  errors: string[]
  closes: number
}

function record (socket: TabbySocket): Recorded {
  const r: Recorded = { connected: 0, data: [], errors: [], closes: 0 }
  socket.connect$.subscribe(() => { r.connected++ })
  socket.data$.subscribe(chunk => { r.data.push([...chunk]) })
  socket.error$.subscribe(err => { r.errors.push(err.message) })
  socket.close$.subscribe(() => { r.closes++ })
  return r
}

async function openSocket (route: Route = chooseOk, extra = {}) {
  const ctx = setup(route)
  await ctx.bridge.load(ctx.options(extra))
  const socket = ctx.bridge.createSocket(ctx.options(extra))
  const rec = record(socket)
  void socket.connect({ host: 'example.org', port: 22 })
  await tick()
  return { ...ctx, socket, rec }
}

function handshake (ws: FakeWebSocket): void {
  ws.open()
  ws.serverJson({ _: 'hello' })
  ws.serverJson({ _: 'ready' })
  ws.serverJson({ _: 'connected' })
}

describe('gateway socket', () => {
  beforeEach(() => { FakeWebSocket.instances = [] })

  test('runs the gateway handshake with the chosen gateway', async () => {
    const { http, rec } = await openSocket()
    expect(http.calls).toHaveLength(1)
    expect(http.calls[0]).toMatchObject({ method: 'POST', url: '/api/1/gateways/choose', body: {} })
    expect(http.calls[0]!.headers['X-XSRF-TOKEN']).toBe('xsrf-value')

    const ws = FakeWebSocket.last()
    expect(ws.url).toBe(GATEWAY.url)
    expect(ws.binaryType).toBe('arraybuffer')

    handshake(ws)
    expect(ws.serviceMessages()).toEqual([
      { _: 'hello', version: 1, auth_token: 'gw-token' },
      { _: 'connect', host: 'example.org', port: 22 },
    ])
    expect(rec.connected).toBe(1)
  })

  test("opens the server's relay as a WebSocket on the API's origin, with the ticket", async () => {
    const relay: Route = call => call.url.endsWith('/api/1/gateways/choose')
      ? { status: 200, body: { url: '/api/1/gateways/connect', auth_token: 'ticket' } }
      : { status: 404 }
    await openSocket(relay)
    expect(FakeWebSocket.last().url).toBe('ws://localhost/api/1/gateways/connect')
    handshake(FakeWebSocket.last())
    expect(FakeWebSocket.last().serviceMessages()[0]).toEqual({ _: 'hello', version: 1, auth_token: 'ticket' })

    FakeWebSocket.instances = []
    await openSocket(relay, { apiBase: 'https://api.example' })
    expect(FakeWebSocket.last().url).toBe('wss://api.example/api/1/gateways/connect')
  })

  test('uses a custom gateway without asking the server', async () => {
    const { http } = await openSocket(chooseOk, { gateway: { url: 'wss://mine', authToken: 'mine-token' } })
    expect(http.calls).toHaveLength(0)
    const ws = FakeWebSocket.last()
    expect(ws.url).toBe('wss://mine')
    ws.serverJson({ _: 'hello' })
    expect(ws.serviceMessages()).toEqual([{ _: 'hello', version: 1, auth_token: 'mine-token' }])
  })

  test('F5: buffers writes until the gateway says connected, then sends them in order', async () => {
    const { socket } = await openSocket()
    const ws = FakeWebSocket.last()
    ws.open()
    socket.write(new Uint8Array([1]))
    ws.serverJson({ _: 'hello' })
    socket.write(new Uint8Array([2]))
    ws.serverJson({ _: 'ready' })
    expect(ws.binaryFrames()).toEqual([])
    ws.serverJson({ _: 'connected' })
    socket.write(new Uint8Array([3]))
    expect(ws.binaryFrames()).toEqual([[1], [2], [3]])
    // The JSON handshake came first and was never interleaved with bytes.
    expect(ws.sent.slice(0, 2).every(x => typeof x === 'string')).toBe(true)
  })

  test('F6: binary frames are emitted synchronously as Uint8Array', async () => {
    const { rec } = await openSocket()
    const ws = FakeWebSocket.last()
    handshake(ws)
    ws.serverBinary([104, 105])
    ws.serverBinary([33])
    expect(rec.data).toEqual([[104, 105], [33]])
  })

  test('F7: an unrequested close from the gateway surfaces as an error', async () => {
    const { rec } = await openSocket()
    const ws = FakeWebSocket.last()
    handshake(ws)
    ws.remoteClose()
    expect(rec.errors).toEqual(['The connection gateway closed the connection'])
    expect(rec.closes).toBe(1)
  })

  test('F8: error then close reports once', async () => {
    const { rec } = await openSocket()
    const ws = FakeWebSocket.last()
    ws.fail()
    expect(rec.errors).toEqual([`Failed to connect to the connection gateway at ${GATEWAY.url}`])
    expect(rec.closes).toBe(1)
    expect(ws.closeCalls).toBe(1)
  })

  test('a gateway error message closes with its details', async () => {
    const { rec } = await openSocket()
    const ws = FakeWebSocket.last()
    ws.open()
    ws.serverJson({ _: 'error', details: 'Host unreachable' })
    expect(rec.errors).toEqual(['Host unreachable'])
    expect(rec.closes).toBe(1)
  })

  test('a requested close emits no error and drops later writes', async () => {
    const { socket, rec } = await openSocket()
    const ws = FakeWebSocket.last()
    handshake(ws)
    socket.close()
    socket.write(new Uint8Array([9]))
    ws.remoteClose()
    expect(rec.errors).toEqual([])
    expect(rec.closes).toBe(1)
    expect(ws.binaryFrames()).toEqual([])
  })

  test('login required and server-side limits show the server\'s reason', async () => {
    const login = await openSocket(() => ({ status: 403, body: { detail: 'Log in to connect through a connection gateway.' } }))
    expect(login.rec.errors).toEqual(['Log in to connect through a connection gateway.'])
    const limit = await openSocket(() => ({ status: 429, body: { detail: 'Too many connection requests. Try again in 5 s.' } }))
    expect(limit.rec.errors).toEqual(['Too many connection requests. Try again in 5 s.'])
    const bare = await openSocket(() => ({ status: 429 }))
    expect(bare.rec.errors).toEqual(['Couldn\'t choose a connection gateway (HTTP 429)'])
  })

  test('no gateways available', async () => {
    const { rec } = await openSocket(() => ({ status: 503, body: { detail: 'no_gateways' } }))
    expect(FakeWebSocket.instances).toHaveLength(0)
    expect(rec.errors).toEqual(['All connection gateways are unavailable right now'])
  })
})

describe('connection limit and socket list', () => {
  test('asks onLimitReached past the limit and refuses when not skipped', async () => {
    const ctx = setup(chooseOk)
    const opts = ctx.options({ connectionLimit: 1 })
    await ctx.bridge.load(opts)
    let asked = 0
    let answer = false
    ctx.bridge.onLimitReached(() => { asked++; return Promise.resolve(answer) })

    const first = ctx.bridge.createSocket(opts)
    void first.connect({ host: 'a', port: 1 })
    await tick()
    expect(asked).toBe(0)

    const second = ctx.bridge.createSocket(opts)
    const rec = record(second)
    void second.connect({ host: 'b', port: 2 })
    await tick()
    expect(asked).toBe(1)
    expect(rec.errors).toEqual(['Connection limit reached'])
    expect(FakeWebSocket.instances).toHaveLength(1)

    answer = true
    const third = ctx.bridge.createSocket(opts)
    void third.connect({ host: 'c', port: 3 })
    await tick()
    expect(asked).toBe(2)
    expect(FakeWebSocket.instances).toHaveLength(2)
  })

  test('refuses past the limit when no listener is registered', async () => {
    const ctx = setup(chooseOk)
    const opts = ctx.options({ connectionLimit: 0 })
    await ctx.bridge.load(opts)
    const socket = ctx.bridge.createSocket(opts)
    const rec = record(socket)
    void socket.connect({ host: 'a', port: 1 })
    await tick()
    expect(rec.errors).toEqual(['Connection limit reached'])
  })

  test('reports sockets and closes one on request', async () => {
    const ctx = setup(chooseOk)
    const opts = ctx.options()
    await ctx.bridge.load(opts)
    const lists: unknown[] = []
    ctx.bridge.onSockets(list => { lists.push(list) })

    const socket = ctx.bridge.createSocket(opts)
    const rec = record(socket)
    void socket.connect({ host: 'example.org', port: 22 })
    await tick()
    expect(ctx.bridge.listSockets()).toEqual([{ id: 1, host: 'example.org', port: 22, url: GATEWAY.url }])

    ctx.bridge.closeSocket(1)
    expect(rec.errors).toEqual(['Connection closed by user'])
    expect(ctx.bridge.listSockets()).toEqual([])
    expect(lists.at(-1)).toEqual([])
  })

  test('reloading the terminal closes its sockets', async () => {
    const ctx = setup(chooseOk)
    await ctx.bridge.load(ctx.options())
    const socket = ctx.bridge.createSocket(ctx.options())
    const rec = record(socket)
    void socket.connect({ host: 'a', port: 1 })
    await tick()
    await ctx.bridge.unload()
    expect(rec.closes).toBe(1)
    expect(FakeWebSocket.last().closeCalls).toBe(1)
    expect(ctx.iframe.src).toBe('about:blank')
  })
})
