import { describe, expect, test } from 'bun:test'
import { readCookie } from '../src/bridge'
import { Emitter } from '../src/emitter'
import { compareVersions, sortNewestFirst } from '../src/semver'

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
