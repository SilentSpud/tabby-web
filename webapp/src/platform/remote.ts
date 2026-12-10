/**
 * The connector when the app runs on its own origin (the server's `APP_ORIGIN`): the page can't hand over
 * an object, so it sends a MessagePort and answers the same calls over it. The page's side, and the message
 * shapes to keep in step, are in bridge/src/remote.ts.
 */
import type { ConnectorEvents, WebConnector, WebConnectorSocket } from './connector'

type SocketEvent =
    | { socket: number, event: 'connect' | 'close' }
    | { socket: number, event: 'data', data: Uint8Array }
    | { socket: number, event: 'error', message: string }

type Reply =
    | { _: 'hello', version: string }
    | { id: number, result?: string, error?: string }
    | SocketEvent

export interface PortLike {
    postMessage (message: unknown): void
    onmessage: ((event: { data: unknown }) => void) | null
}

class Events<T> implements ConnectorEvents<T> {
    private subs = new Set<(value: T) => void>()
    private done = false

    subscribe (fn: (value: T) => void) {
        if (!this.done) {
            this.subs.add(fn)
        }
        return { unsubscribe: () => { this.subs.delete(fn) } }
    }

    next (value: T) {
        for (const fn of [...this.subs]) {
            fn(value)
        }
    }

    complete () {
        this.done = true
        this.subs.clear()
    }
}

class PortSocket implements WebConnectorSocket {
    connect$ = new Events<void>()
    data$ = new Events<Uint8Array>()
    error$ = new Events<Error>()
    close$ = new Events<void>()

    constructor (private connector: PortConnector, readonly id: number) { }

    connect (options: { host: string, port: number }): Promise<void> {
        return this.connector.call<void>({ call: 'connect', socket: this.id, host: options.host, port: options.port })
    }

    write (data: Uint8Array): void {
        this.connector.post({ call: 'write', socket: this.id, data })
    }

    close (error?: Error): void {
        this.connector.post({ call: 'close', socket: this.id, error: error?.message })
    }

    deliver (reply: SocketEvent) {
        switch (reply.event) {
            case 'connect': this.connect$.next(); break
            case 'data': this.data$.next(reply.data); break
            case 'error': this.error$.next(new Error(reply.message)); break
            case 'close':
                this.close$.next()
                for (const events of [this.connect$, this.data$, this.error$, this.close$]) {
                    events.complete()
                }
                this.connector.release(this.id)
        }
    }
}

class PortConnector implements WebConnector {
    private nextId = 1
    private pending = new Map<number, { resolve: (value: any) => void, reject: (error: Error) => void }>()
    private sockets = new Map<number, PortSocket>()

    constructor (private port: PortLike, private version: string) { }

    loadConfig (): Promise<string> {
        return this.call<string>({ call: 'loadConfig' })
    }

    async saveConfig (content: string): Promise<void> {
        await this.call<void>({ call: 'saveConfig', content })
    }

    getAppVersion (): string {
        return this.version
    }

    createSocket (): WebConnectorSocket {
        const socket = new PortSocket(this, this.nextId++)
        this.sockets.set(socket.id, socket)
        this.post({ call: 'createSocket', socket: socket.id })
        return socket
    }

    call<T> (request: Record<string, unknown>): Promise<T> {
        const id = this.nextId++
        return new Promise<T>((resolve, reject) => {
            this.pending.set(id, { resolve, reject })
            this.post({ ...request, id })
        })
    }

    post (message: Record<string, unknown>) {
        this.port.postMessage(message)
    }

    release (id: number) {
        this.sockets.delete(id)
    }

    receive (reply: Reply) {
        if ('socket' in reply) {
            this.sockets.get(reply.socket)?.deliver(reply)
        } else if ('id' in reply) {
            const call = this.pending.get(reply.id)
            this.pending.delete(reply.id)
            if (reply.error !== undefined) {
                call?.reject(new Error(reply.error))
            } else {
                call?.resolve(reply.result)
            }
        }
    }
}

/** Resolves once the page has said hello on `port` (which carries the app version) */
export function connectorFromPort (port: PortLike): Promise<WebConnector> {
    return new Promise(resolve => {
        let connector: PortConnector|null = null
        port.onmessage = event => {
            const reply = event.data as Reply
            if (connector) {
                connector.receive(reply)
            } else if (reply && typeof reply === 'object' && '_' in reply && reply._ === 'hello') {
                connector = new PortConnector(port, reply.version)
                resolve(connector)
            }
        }
    })
}
