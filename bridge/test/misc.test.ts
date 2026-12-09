import { describe, expect, test } from 'bun:test'
import { readCookie } from '../src/bridge'
import { Emitter } from '../src/emitter'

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

describe('readCookie', () => {
  test('finds the XSRF cookie', () => {
    expect(readCookie('a=1; XSRF-TOKEN=ab%3Dc; b=2', 'XSRF-TOKEN')).toBe('ab=c')
    expect(readCookie('a=1', 'XSRF-TOKEN')).toBeNull()
  })
})
