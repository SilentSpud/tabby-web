import { describe, expect, test } from 'bun:test'
import { SAVE_DEBOUNCE_MS } from '../src/connector'
import type { PageConnector } from '../src/connector'
import { CONNECTOR_READY, REQUEST_CONNECTOR } from '../src/protocol'
import { setup, tick } from './fakes'
import type { FetchCall, Route } from './fakes'

const configs: Route = (call: FetchCall) => {
  const m = /^\/api\/1\/configs\/(\d+)$/.exec(call.url)
  if (!m) {
    return { status: 404 }
  }
  if (call.method === 'GET') {
    return { status: 200, body: { id: Number(m[1]), content: `content of ${m[1]}` } }
  }
  if (call.method === 'PATCH') {
    return { status: 200, body: { id: Number(m[1]), modified_at: '2026-12-07T10:11:12.123456Z' } }
  }
  return { status: 405 }
}

async function boot (route: Route = configs, extra = {}) {
  const ctx = setup(route)
  await ctx.bridge.load(ctx.options(extra))
  ctx.win.dispatch({ data: REQUEST_CONNECTOR, source: ctx.iframe.contentWindow })
  const connector = ctx.iframe.contentWindow['__connector__'] as PageConnector
  return { ...ctx, connector }
}

describe('handshake', () => {
  test('load points the iframe at /terminal and answers request-connector', async () => {
    const { iframe, connector } = await boot()
    expect(iframe.src).toBe('/terminal')
    expect(connector).toBeDefined()
    expect(iframe.posted).toEqual([CONNECTOR_READY])
  })

  test('ignores request-connector from another window', async () => {
    const ctx = setup(configs)
    await ctx.bridge.load(ctx.options())
    ctx.win.dispatch({ data: REQUEST_CONNECTOR, source: {} })
    expect(ctx.iframe.contentWindow['__connector__']).toBeUndefined()
    expect(ctx.iframe.posted).toEqual([])
  })

  test('connector getters', async () => {
    const { connector } = await boot()
    expect(connector.getAppVersion()).toBe('1.0.200')
    expect(connector.getDistURL()).toBe('/app-dist')
    expect(connector.getPluginsToLoad()).toEqual(['tabby-core', 'tabby-ssh', 'tabby-web', 'tabby-extra'])
  })
})

describe('config load and save', () => {
  test('loads the content from the API once', async () => {
    const { connector, http } = await boot()
    expect(await connector.loadConfig()).toBe('content of 7')
    expect(await connector.loadConfig()).toBe('content of 7')
    expect(http.calls).toHaveLength(1)
    expect(http.calls[0]).toMatchObject({ method: 'GET', url: '/api/1/configs/7' })
    expect(http.calls[0]!.headers['X-XSRF-TOKEN']).toBeUndefined()
  })

  test('honours apiBase', async () => {
    const { connector, http } = await boot(call => configs({ ...call, url: call.url.replace('https://api.example', '') }), { apiBase: 'https://api.example' })
    await connector.loadConfig()
    expect(http.calls[0]!.url).toBe('https://api.example/api/1/configs/7')
  })

  test('debounces saves by one second and reports the new modified_at', async () => {
    const { bridge, connector, http, timers } = await boot()
    const saved: [number, string][] = []
    bridge.onSaved((id, at) => { saved.push([id, at]) })

    await connector.saveConfig('a')
    timers.advance(SAVE_DEBOUNCE_MS - 1)
    await connector.saveConfig('b')
    timers.advance(SAVE_DEBOUNCE_MS - 1)
    expect(http.calls).toHaveLength(0)
    timers.advance(1)
    await tick()

    expect(http.calls).toHaveLength(1)
    expect(http.calls[0]).toMatchObject({ method: 'PATCH', url: '/api/1/configs/7', body: { content: 'b' } })
    expect(http.calls[0]!.headers['X-XSRF-TOKEN']).toBe('xsrf-value')
    expect(saved).toEqual([[7, '2026-12-07T10:11:12.123456Z']])
    expect(await connector.loadConfig()).toBe('b')
  })

  test('F12: switching configs flushes the pending save to its own config first', async () => {
    const { bridge, connector, http, timers, options } = await boot()
    await connector.saveConfig('for seven')
    await bridge.load(options({ configId: 8 }))

    expect(http.calls).toHaveLength(1)
    expect(http.calls[0]).toMatchObject({ method: 'PATCH', url: '/api/1/configs/7', body: { content: 'for seven' } })
    expect(timers.pending).toBe(0)

    // A late save from the old iframe goes nowhere rather than into config 8.
    await connector.saveConfig('stale')
    timers.advance(SAVE_DEBOUNCE_MS)
    await tick()
    expect(http.calls).toHaveLength(1)
  })

  test('flush writes now and waits for the request', async () => {
    const { bridge, connector, http } = await boot()
    await connector.saveConfig('x')
    await bridge.flush()
    expect(http.calls.map(c => c.method)).toEqual(['PATCH'])
  })

  test('a failed save is reported without its content', async () => {
    const { bridge, connector } = await boot(call => call.method === 'PATCH' ? { status: 500 } : configs(call))
    const failures: [number, string][] = []
    bridge.onSaveFailed((id, message) => { failures.push([id, message]) })
    await connector.saveConfig('secret-ish content')
    await bridge.flush()
    expect(failures).toEqual([[7, 'Couldn\'t save the config: HTTP 500']])
  })

  test('temporary configs never reach the server and survive a reload', async () => {
    const { bridge, connector, http, options, iframe, win } = await boot(configs, { temporary: true, configId: 1700000000000 })
    expect(await connector.loadConfig()).toBe('{}')
    await connector.saveConfig('edited')
    await bridge.flush()

    bridge.copyTemporaryConfig(1700000000000, 1700000000001)
    await bridge.load(options({ temporary: true, configId: 1700000000001 }))
    win.dispatch({ data: REQUEST_CONNECTOR, source: iframe.contentWindow })
    const copy = iframe.contentWindow['__connector__'] as PageConnector
    expect(await copy.loadConfig()).toBe('edited')
    expect(http.calls).toHaveLength(0)
  })
})
