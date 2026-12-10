// Page-side entry: `import { bridge } from '/bridge/bridge.js'`, or `window.tabbyBridge` after it loads.
import { Bridge } from './connector'
import type { BridgeEnv } from './connector'
import type { PortLike } from './remote'
import type { WebSocketFactory } from './socket'

export { Bridge, PageConnector, SAVE_DEBOUNCE_MS } from './connector'
export type { BridgeEnv, IframeLike, LoadOptions, MessageEventLike, SocketInfo, WindowLike } from './connector'
export type { GatewayCredentials } from './socket'
export { CONNECTOR_READY, REQUEST_CONNECTOR } from './protocol'
export { parseRequest, serveConnector } from './remote'
export type { PortLike, PortReply, PortRequest } from './remote'
export type { SocketOptions, TabbyConnector, TabbySocket } from './protocol'

export function readCookie (cookies: string, name: string): string | null {
  for (const part of cookies.split(';')) {
    const eq = part.indexOf('=')
    if (eq >= 0 && part.slice(0, eq).trim() === name) {
      return decodeURIComponent(part.slice(eq + 1).trim())
    }
  }
  return null
}

export function browserEnv (): BridgeEnv {
  return {
    window,
    fetch: async (url, init) => fetch(url, init),
    WebSocket: WebSocket as unknown as WebSocketFactory,
    setTimeout: (fn, ms) => window.setTimeout(fn, ms),
    clearTimeout: handle => { window.clearTimeout(handle as number) },
    readCookie: name => readCookie(document.cookie, name),
    origin: location.origin,
    appOrigin: document.querySelector<HTMLMetaElement>('meta[name="tabby-app-origin"]')?.content || null,
    createChannel: () => {
      const channel = new MessageChannel()
      return { port1: channel.port1 as unknown as PortLike, port2: channel.port2 }
    },
  }
}

declare global {
  interface Window {
    tabbyBridge?: Bridge
  }
}

export const bridge: Bridge | null = typeof window === 'undefined'
  ? null
  : window.tabbyBridge ??= new Bridge(browserEnv())
