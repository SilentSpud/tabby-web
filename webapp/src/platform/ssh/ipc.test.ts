import { describe, expect, it, vi } from 'vitest'
import { Subject } from 'rxjs'
import type { SocketHandle, SocketSink } from 'tabby-ssh-wasm'
import { createSSHIPC, gatewaySockets, type SshWasmModule } from './index'

type Emit = (callback: number, message: string|Uint8Array) => void
type Open = (host: string, port: number, sink: SocketSink) => Promise<SocketHandle>

/** A stand-in for the wasm module that records calls and answers from `reply` */
function fakeModule (reply: (cmd: string, args: any, body: Uint8Array|null) => string|Uint8Array = () => 'null') {
    const calls: { cmd: string, args: any, body: Uint8Array|null }[] = []
    const state = { emit: null as Emit|null, open: null as Open|null, inits: 0 }
    const module: SshWasmModule = {
        default: async () => {
            state.inits++
        },
        SshWasm: class {
            constructor (emit: Emit, open: Open) {
                state.emit = emit
                state.open = open
            }

            free () { }

            async invoke (cmd: string, args: string, body?: Uint8Array|null) {
                calls.push({ cmd, args: JSON.parse(args), body: body ?? null })
                return reply(cmd, JSON.parse(args), body ?? null)
            }
        } as any,
    }
    return { module, calls, state }
}

describe('createSSHIPC', () => {
    it('loads the module once, on the first command', async () => {
        const fake = fakeModule(() => JSON.stringify({ clientId: 7 }))
        const load = vi.fn(async () => fake.module)
        const ipc = createSSHIPC(load, vi.fn())
        expect(load).not.toHaveBeenCalled()
        expect(await ipc.invoke('ssh_connect', { transport: { kind: 'socket', address: 'h:22' } })).toEqual({ clientId: 7 })
        await ipc.invoke('ssh_disconnect', { clientId: 7 })
        expect(load).toHaveBeenCalledTimes(1)
        expect(fake.state.inits).toBe(1)
    })

    it('passes channels as ids and delivers what is emitted to them', async () => {
        const fake = fakeModule()
        const ipc = createSSHIPC(async () => fake.module, vi.fn())
        const events: any[] = []
        const data: Uint8Array[] = []
        const onEvent = new ipc.Channel(e => events.push(e))
        const onData = new ipc.Channel<Uint8Array>(d => data.push(d))
        await ipc.invoke('ssh_channel_activate', { channel: 3, onData, onEvent })
        expect(fake.calls[0].args).toEqual({ channel: 3, onData: onData.id, onEvent: onEvent.id })

        fake.state.emit!(onData.id, new Uint8Array([104, 105]))
        fake.state.emit!(onEvent.id, JSON.stringify({ event: 'end', position: 2 }))
        fake.state.emit!(onEvent.id, JSON.stringify({ event: 'closed', position: 2 }))
        // Both of the stream's channels are forgotten after `closed`
        fake.state.emit!(onData.id, new Uint8Array([1]))
        fake.state.emit!(onEvent.id, JSON.stringify({ event: 'closed', position: 3 }))
        expect(data).toEqual([new Uint8Array([104, 105])])
        expect(events).toEqual([{ event: 'end', position: 2 }, { event: 'closed', position: 2 }])
    })

    it('sends raw bodies with the id from their header', async () => {
        const fake = fakeModule()
        const ipc = createSSHIPC(async () => fake.module, vi.fn())
        await ipc.invoke('stream_write', new Uint8Array([1, 2]), { headers: { 'x-stream-id': '5' } })
        await ipc.invoke('sftp_file_write', new Uint8Array([3]).buffer, { headers: { 'x-sftp-file-id': '9' } })
        expect(fake.calls).toEqual([
            { cmd: 'stream_write', args: { id: 5 }, body: new Uint8Array([1, 2]) },
            { cmd: 'sftp_file_write', args: { fileId: 9 }, body: new Uint8Array([3]) },
        ])
        await expect(ipc.invoke('ssh_auth_none', new Uint8Array([1]))).rejects.toMatchObject({ kind: 'invalidArgument' })
    })

    it('returns byte results as bytes and rejects with the Rust error', async () => {
        const fake = fakeModule(cmd => {
            if (cmd === 'sftp_file_read') {
                return new Uint8Array([7])
            }
            throw { kind: 'unsupported', message: 'X11 forwarding is not available in the browser' }
        })
        const ipc = createSSHIPC(async () => fake.module, vi.fn())
        expect(await ipc.invoke('sftp_file_read', { fileId: 1, length: 10 })).toEqual(new Uint8Array([7]))
        await expect(ipc.invoke('ssh_channel_request_x11', { id: 1 })).rejects.toEqual({
            kind: 'unsupported',
            message: 'X11 forwarding is not available in the browser',
        })
    })

    it('tries loading again after a failure', async () => {
        const fake = fakeModule()
        const load = vi.fn().mockRejectedValueOnce(new Error('offline')).mockResolvedValue(fake.module)
        const ipc = createSSHIPC(load, vi.fn())
        await expect(ipc.invoke('ssh_key_free', { keyId: 1 })).rejects.toThrow('offline')
        await ipc.invoke('ssh_key_free', { keyId: 1 })
        expect(load).toHaveBeenCalledTimes(2)
    })

    it('feeds socket data to the sink and ends it once', async () => {
        const fake = fakeModule()
        let handlers: { data: (d: Uint8Array) => void, end: () => void }|null = null
        const socket = { write: vi.fn(), close: vi.fn() }
        const ipc = createSSHIPC(async () => fake.module, async (_host, _port, h) => {
            handlers = h
            return socket
        })
        await ipc.invoke('ssh_key_free', { keyId: 1 })
        const sink = { data: vi.fn(), end: vi.fn(), free: vi.fn() }
        const handle = await fake.state.open!('example.com', 22, sink as any)
        expect(handle).toBe(socket)
        handlers!.data(new Uint8Array([1]))
        handlers!.end()
        handlers!.end()
        handlers!.data(new Uint8Array([2]))
        expect(sink.data).toHaveBeenCalledTimes(1)
        expect(sink.end).toHaveBeenCalledTimes(1)
        expect(sink.free).toHaveBeenCalledTimes(1)
    })
})

function fakeSocket () {
    return {
        connect$: new Subject<void>(),
        data$: new Subject<Uint8Array>(),
        error$: new Subject<Error>(),
        close$: new Subject<void>(),
        written: [] as Uint8Array[],
        closed: false,
        connectedTo: null as null|{ host: string, port: number },
        async connect (options: { host: string, port: number }) {
            this.connectedTo = options
        },
        write (data: Uint8Array) {
            this.written.push(data)
        },
        close () {
            this.closed = true
        },
    }
}

describe('gatewaySockets', () => {
    const connector = (socket: ReturnType<typeof fakeSocket>) => ({
        loadConfig: () => '',
        saveConfig: () => undefined,
        getAppVersion: () => '1',
        createSocket: () => socket,
    })

    it('resolves once the gateway has connected', async () => {
        const socket = fakeSocket()
        const data = vi.fn()
        const end = vi.fn()
        const opening = gatewaySockets(connector(socket))('example.com', 2222, { data, end })
        await Promise.resolve()
        expect(socket.connectedTo).toEqual({ host: 'example.com', port: 2222 })
        socket.connect$.next()
        const handle = await opening
        handle.write(new Uint8Array([1]))
        socket.data$.next(new Uint8Array([2]))
        socket.close$.next()
        handle.close()
        expect(socket.written).toEqual([new Uint8Array([1])])
        expect(data).toHaveBeenCalledWith(new Uint8Array([2]))
        expect(end).toHaveBeenCalled()
        expect(socket.closed).toBe(true)
    })

    it("rejects with the gateway's error", async () => {
        const socket = fakeSocket()
        const opening = gatewaySockets(connector(socket))('example.com', 22, { data: vi.fn(), end: vi.fn() })
        socket.error$.next(new Error('All connection gateways are unavailable right now'))
        await expect(opening).rejects.toThrow('All connection gateways are unavailable right now')
    })

    it('rejects without a gateway', async () => {
        const opening = gatewaySockets({ loadConfig: () => '', saveConfig: () => undefined, getAppVersion: () => '1' })('h', 22, { data: vi.fn(), end: vi.fn() })
        await expect(opening).rejects.toThrow('no connection gateway')
    })
})
