import type { Emitter } from './emitter'

// iframe → page, then page → iframe once `__connector__` is set on the iframe's window.
export const REQUEST_CONNECTOR = 'request-connector'
export const CONNECTOR_READY = 'connector-ready'

export interface SocketOptions {
  host: string
  port: number
}

// What the app's web platform (webapp/src/platform/backend.ts) calls on the object `createSocket()` returns.
export interface TabbySocket {
  connect$: Emitter<void>
  data$: Emitter<Uint8Array>
  error$: Emitter<Error>
  close$: Emitter<void>
  connect: (options: SocketOptions) => Promise<void>
  write: (chunk: Uint8Array) => void
  close: (error?: Error) => void
}

// `window.__connector__` inside the terminal iframe.
export interface TabbyConnector {
  loadConfig: () => Promise<string>
  saveConfig: (content: string) => Promise<void>
  getAppVersion: () => string
  createSocket: () => TabbySocket
}

// JSON text frames on the connection gateway's WebSocket; binary frames are the raw stream.
export type ServiceMessage =
  | { _: 'hello' }
  | { _: 'hello', version: 1, auth_token: string }
  | { _: 'ready' }
  | { _: 'connect', host: string, port: number }
  | { _: 'connected' }
  | { _: 'error', details?: string }
  | { _: string, [k: string]: unknown }
