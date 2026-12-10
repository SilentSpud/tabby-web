// The page's side of the connector for a terminal on another origin (`APP_ORIGIN`): what `__connector__` offers,
// as messages on a MessagePort, so the app never shares this page's realm, cookies or API.
// The app's side is webapp/src/platform/remote.ts; keep the two message shapes in step.
import type { TabbyConnector, TabbySocket } from './protocol'

// app → page
export type PortRequest =
  | { id: number, call: 'loadConfig' }
  | { id: number, call: 'saveConfig', content: string }
  | { id: number, call: 'connect', socket: number, host: string, port: number }
  | { call: 'createSocket', socket: number }
  | { call: 'write', socket: number, data: Uint8Array }
  | { call: 'close', socket: number, error?: string }

// page → app
export type PortReply =
  | { _: 'hello', version: string }
  | { id: number, result?: string, error?: string }
  | { socket: number, event: 'connect' | 'close' }
  | { socket: number, event: 'data', data: Uint8Array }
  | { socket: number, event: 'error', message: string }

export interface PortLike {
  postMessage: (message: PortReply) => void
  onmessage: ((event: { data: unknown }) => void) | null
  close: () => void
}

// Sockets one terminal may have open at once through the port; the connection limit applies on top.
const MAX_SOCKETS = 256

const isObject = (x: unknown): x is Record<string, unknown> => typeof x === 'object' && x !== null
const isId = (x: unknown): x is number => Number.isSafeInteger(x) && (x as number) > 0

// Validates what arrives: anything else is dropped, as the app's origin is the less trusted side.
export function parseRequest (data: unknown): PortRequest | null {
  if (!isObject(data) || typeof data.call !== 'string') {
    return null
  }
  const { call } = data
  if ((call === 'loadConfig' || call === 'saveConfig' || call === 'connect') && !isId(data.id)) {
    return null
  }
  if (call !== 'loadConfig' && call !== 'saveConfig' && !isId(data.socket)) {
    return null
  }
  switch (call) {
    case 'loadConfig':
    case 'createSocket':
      return data as PortRequest
    case 'saveConfig':
      return typeof data.content === 'string' ? data as PortRequest : null
    case 'connect':
      return typeof data.host === 'string' && Number.isInteger(data.port) && (data.port as number) > 0 &&
        (data.port as number) < 65536
        ? data as PortRequest
        : null
    case 'write':
      return data.data instanceof Uint8Array ? data as PortRequest : null
    case 'close':
      return data.error === undefined || typeof data.error === 'string' ? data as PortRequest : null
    default:
      return null
  }
}

// Answers `port` with `connector` until closed. Sockets the app opened are closed with the port.
export function serveConnector (connector: TabbyConnector, port: PortLike): { close: () => void } {
  const sockets = new Map<number, TabbySocket>()
  let open = true
  const post = (message: PortReply): void => {
    if (open) {
      port.postMessage(message)
    }
  }
  const answer = (id: number, work: Promise<string | undefined>): void => {
    work.then(
      result => { post(result === undefined ? { id } : { id, result }) },
      (err: unknown) => { post({ id, error: err instanceof Error ? err.message : String(err) }) },
    )
  }

  port.onmessage = event => {
    const req = parseRequest(event.data)
    if (!req) {
      return
    }
    switch (req.call) {
      case 'loadConfig':
        answer(req.id, connector.loadConfig())
        return
      case 'saveConfig':
        answer(req.id, connector.saveConfig(req.content).then(() => undefined))
        return
      case 'createSocket': {
        if (sockets.has(req.socket) || sockets.size >= MAX_SOCKETS) {
          return
        }
        const id = req.socket
        const socket = connector.createSocket()
        sockets.set(id, socket)
        socket.connect$.subscribe(() => { post({ socket: id, event: 'connect' }) })
        socket.data$.subscribe(data => { post({ socket: id, event: 'data', data }) })
        socket.error$.subscribe(err => { post({ socket: id, event: 'error', message: err.message }) })
        socket.close$.subscribe(() => {
          sockets.delete(id)
          post({ socket: id, event: 'close' })
        })
        return
      }
      case 'connect': {
        const socket = sockets.get(req.socket)
        if (!socket) {
          post({ id: req.id, error: 'No such socket' })
          return
        }
        answer(req.id, socket.connect({ host: req.host, port: req.port }).then(() => undefined))
        return
      }
      case 'write':
        sockets.get(req.socket)?.write(req.data)
        return
      case 'close':
        sockets.get(req.socket)?.close(req.error === undefined ? undefined : new Error(req.error))
    }
  }
  post({ _: 'hello', version: connector.getAppVersion() })

  return {
    close: () => {
      for (const socket of [...sockets.values()]) {
        socket.close()
      }
      sockets.clear()
      open = false
      port.onmessage = null
      port.close()
    },
  }
}
