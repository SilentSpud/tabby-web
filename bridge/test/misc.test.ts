import { describe, expect, test } from 'bun:test'
import { readCookie } from '../src/bridge'
import { DemoConnector, DemoSocket } from '../src/demo'
import { Emitter } from '../src/emitter'
import { CONNECTOR_READY, REQUEST_CONNECTOR } from '../src/protocol'
import { compareVersions, sortNewestFirst } from '../src/semver'
import { waitForConnector } from '../src/terminal'

describe('Emitter', () => {
  test('delivers until completed, then ignores', () => {
    const e = new Emitter<number>()
    const seen: number[] = []
    const sub = e.subscribe(v => { seen.push(v) })
    e.next(1)
    sub.unsubscribe()
    e.next(2)
    e.subscribe(v => { seen.push(v * 10) })
    e.next(3)
    e.complete()
    e.next(4)
    e.subscribe(v => { seen.push(v) })
    e.next(5)
    expect(seen).toEqual([1, 30])
    expect(e.closed).toBe(true)
  })
})

describe('semver', () => {
  test('sorts newest first like compare-loose', () => {
    const sorted = sortNewestFirst([
      { version: '1.0.9' },
      { version: '1.0.200' },
      { version: '1.0.200-beta.2' },
      { version: 'v1.0.200-beta.10' },
      { version: 'garbage' },
      { version: '2.0.0' },
    ]).map(x => x.version)
    expect(sorted).toEqual(['2.0.0', '1.0.200', 'v1.0.200-beta.10', '1.0.200-beta.2', '1.0.9', 'garbage'])
    expect(compareVersions('1.2.3', '=1.2.3')).toBe(0)
  })
})

describe('readCookie', () => {
  test('finds the XSRF cookie', () => {
    expect(readCookie('a=1; XSRF-TOKEN=ab%3Dc; b=2', 'XSRF-TOKEN')).toBe('ab=c')
    expect(readCookie('a=1', 'XSRF-TOKEN')).toBeNull()
  })
})

describe('terminal loader', () => {
  test('asks the parent for the connector and resolves on connector-ready', async () => {
    const listeners = new Set<(e: { data: unknown }) => void>()
    const connector = { marker: true }
    const parentPosts: unknown[] = []
    const win: Record<string, unknown> = {
      addEventListener: (_: string, fn: (e: { data: unknown }) => void) => { listeners.add(fn) },
      removeEventListener: (_: string, fn: (e: { data: unknown }) => void) => { listeners.delete(fn) },
      parent: {
        postMessage: (msg: unknown) => {
          parentPosts.push(msg)
          win['__connector__'] = connector
          for (const fn of [...listeners]) {
            fn({ data: 'something else' })
            fn({ data: CONNECTOR_READY })
          }
        },
      },
    }
    const got = await waitForConnector(win as unknown as Parameters<typeof waitForConnector>[0])
    expect(got as unknown).toBe(connector)
    expect(parentPosts).toEqual([REQUEST_CONNECTOR])
    expect(listeners.size).toBe(0)
  })
})

describe('demo', () => {
  test('connector serves upstream demo settings and a socket that refuses', async () => {
    const target: Record<string, unknown> = {}
    const demo = new DemoConnector(target, '1.0.200')
    expect(target['tabbyWebDemoDataPath']).toBe('https://api.tabby.sh/app-dist/1.0.200/tabby-web-demo/data')
    expect(demo.getPluginsToLoad()).toContain('tabby-web-demo')
    expect(await demo.loadConfig()).toContain('recoverTabs: false')

    const socket = demo.createSocket()
    expect(socket).toBeInstanceOf(DemoSocket)
    const errors: string[] = []
    socket.error$.subscribe(e => { errors.push(e.message) })
    await socket.connect({ host: 'x', port: 1 })
    expect(errors[0]).toContain('web demo can\'t actually access Internet')
  })
})
