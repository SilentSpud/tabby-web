import { describe, expect, test } from 'bun:test'
import { CONNECTOR_READY, REQUEST_CONNECTOR } from '../src/protocol'
import { parseRequest } from '../src/remote'
import type { PortLike, PortReply } from '../src/remote'
import { FakeWebSocket, setup, tick } from './fakes'
import type { Route } from './fakes'

const SITE = 'https://tabby.example.com'
const APP = 'https://term.example.net'

const route: Route = call => {
  if (call.url === '/api/1/configs/7' && call.method === 'GET') {
    return { status: 200, body: { content: 'content of 7' } }
  }
  if (call.url === '/api/1/configs/7' && call.method === 'PATCH') {
    return { status: 200, body: { modified_at: 'now' } }
  }
  if (call.url === '/api/1/gateways/choose') {
    return { status: 200, body: { url: 'wss://gw.example.test', auth_token: 'gw-secret' } }
  }
  return { status: 404 }
}

class FakePort implements PortLike {
  onmessage: ((event: { data: unknown }) => void) | null = null
  readonly replies: PortReply[] = []
  closed = false
  postMessage (message: PortReply): void { this.replies.push(message) }
  close (): void { this.closed = true }
  send (data: unknown): void { this.onmessage?.({ data }) }
}

async function boot () {
  const ports: FakePort[] = []
  const ctx = setup(route, {
    origin: SITE,
    appOrigin: APP,
    createChannel: () => {
      const port = new FakePort()
      ports.push(port)
      return { port1: port, port2: 'the-other-end' }
    },
  })
  await ctx.bridge.load(ctx.options())
  return { ...ctx, ports }
}

describe('terminal on its own origin', () => {
  test('loads the terminal from the app origin and hands it a port, not an object', async () => {
    const { bridge, win, iframe, ports } = await boot()
    expect(iframe.src).toBe(`${APP}/terminal`)
    // Wrong origin: nothing happens
    win.dispatch({ data: REQUEST_CONNECTOR, source: iframe.contentWindow, origin: SITE })
    expect(ports).toHaveLength(0)
    win.dispatch({ data: REQUEST_CONNECTOR, source: iframe.contentWindow, origin: APP })
    expect(iframe.contentWindow['__connector__']).toBeUndefined()
    expect(iframe.posted).toEqual([CONNECTOR_READY])
    expect(iframe.targets).toEqual([{ origin: APP, transfer: ['the-other-end'] }])
    expect(ports[0]!.replies).toEqual([{ _: 'hello', version: '1.0.200' }])
    await bridge.unload()
    expect(ports[0]!.closed).toBe(true)
  })

  test('config calls go through the page', async () => {
    const { bridge, win, iframe, ports, http } = await boot()
    win.dispatch({ data: REQUEST_CONNECTOR, source: iframe.contentWindow, origin: APP })
    const port = ports[0]!
    port.send({ id: 1, call: 'loadConfig' })
    port.send({ id: 2, call: 'saveConfig', content: 'new' })
    await tick()
    expect(port.replies).toContainEqual({ id: 1, result: 'content of 7' })
    expect(port.replies).toContainEqual({ id: 2 })
    await bridge.flush()
    expect(http.calls.map(c => `${c.method} ${c.url}`)).toEqual(['GET /api/1/configs/7', 'PATCH /api/1/configs/7'])
    expect(http.calls[1]!.body).toEqual({ content: 'new' })
  })

  test('sockets: the gateway token stays in the page', async () => {
    const { win, iframe, ports } = await boot()
    win.dispatch({ data: REQUEST_CONNECTOR, source: iframe.contentWindow, origin: APP })
    const port = ports[0]!
    port.send({ call: 'createSocket', socket: 1 })
    port.send({ id: 3, call: 'connect', socket: 1, host: 'example.com', port: 22 })
    port.send({ call: 'write', socket: 1, data: new Uint8Array([1, 2]) })
    await tick()
    const ws = FakeWebSocket.last()
    ws.open()
    ws.serverJson({ _: 'hello' })
    ws.serverJson({ _: 'ready' })
    ws.serverJson({ _: 'connected' })
    ws.serverBinary([9, 8])
    await tick()
    expect(ws.binaryFrames()).toEqual([[1, 2]])
    expect(port.replies).toContainEqual({ socket: 1, event: 'connect' })
    expect(port.replies).toContainEqual({ socket: 1, event: 'data', data: new Uint8Array([9, 8]) })
    expect(JSON.stringify(port.replies)).not.toContain('gw-secret')
    port.send({ call: 'close', socket: 1 })
    expect(port.replies).toContainEqual({ socket: 1, event: 'close' })
  })

  test('malformed requests are dropped', () => {
    for (const bad of [
      null, 'loadConfig', { call: 'loadConfig' }, { id: 0, call: 'loadConfig' }, { id: 1, call: 'saveConfig' },
      { id: 1, call: 'saveConfig', content: 5 }, { call: 'createSocket' }, { call: 'createSocket', socket: -1 },
      { id: 1, call: 'connect', socket: 1, host: 'h', port: 70000 }, { call: 'write', socket: 1, data: [1] },
      { call: 'close', socket: 1, error: 5 }, { id: 1, call: 'fetch', url: '/api/1/user' },
    ]) {
      expect(parseRequest(bad)).toBeNull()
    }
    expect(parseRequest({ id: 1, call: 'connect', socket: 2, host: 'h', port: 22 })).not.toBeNull()
  })
})
