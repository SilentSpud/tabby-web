/**
 * SSH in the browser: the IPC that tabby-ssh's russh shim talks to, answered by the desktop's
 * Rust SSH client compiled to WebAssembly (tabby's `crates/tabby-ssh-web`) instead of by Tauri.
 * The SSH connection runs in this page, end to end; the connection gateway only relays the
 * encrypted stream, as for any other TCP connection.
 *
 * The shim passes Tauri `Channel`s for callbacks; here they are plain objects with an id that the
 * wasm side emits to. The module is loaded on the first SSH command, not at boot.
 */
import type { SocketHandle, SocketSink, SshWasm } from 'tabby-ssh-wasm'

/** Matches tabby-tauri's `TauriIPC` (src/ipc.ts), which the shim accepts through `setSSHBackend` */
export interface SSHIPC {
    invoke: <T>(cmd: string, args?: Record<string, unknown>|Uint8Array|ArrayBuffer|number[], options?: { headers: Record<string, string> }) => Promise<T>
    Channel: new <T = unknown>(onmessage?: (message: T) => void) => { id: number, onmessage: (message: T) => void }
}

/** A TCP connection through the gateway */
export interface SSHSocket {
    write (data: Uint8Array): void
    close (): void
}

export type OpenSocket = (host: string, port: number, handlers: {
    data: (data: Uint8Array) => void
    end: () => void
}) => Promise<SSHSocket>

export interface SshWasmModule {
    default: (options?: { module_or_path?: unknown }) => Promise<unknown>
    SshWasm: new (
        emit: (callback: number, message: string|Uint8Array) => void,
        openSocket: (host: string, port: number, sink: SocketSink) => Promise<SocketHandle>,
    ) => SshWasm
}

/** Headers the shim puts the target of a raw-body write in (STREAM_ID_HEADER, SFTP_FILE_ID_HEADER) */
const BODY_TARGETS: Record<string, [header: string, field: string]> = {
    stream_write: ['x-stream-id', 'id'],
    sftp_file_write: ['x-sftp-file-id', 'fileId'],
}

function asBytes (data: Uint8Array|ArrayBuffer|number[]): Uint8Array {
    if (data instanceof Uint8Array) {
        return data
    }
    return data instanceof ArrayBuffer ? new Uint8Array(data) : Uint8Array.from(data)
}

export function createSSHIPC (load: () => Promise<SshWasmModule>, openSocket: OpenSocket): SSHIPC {
    const channels = new Map<number, { onmessage: (message: any) => void }>()
    // The data channel that belongs to each stream's event channel, dropped together on `closed`
    const dataChannels = new Map<number, number>()
    let nextChannel = 1

    class WasmChannel<T = unknown> {
        readonly id = nextChannel++

        constructor (public onmessage: (message: T) => void = () => undefined) {
            channels.set(this.id, this)
        }

        toJSON (): number {
            return this.id
        }
    }

    const emit = (callback: number, message: string|Uint8Array) => {
        const channel = channels.get(callback)
        if (typeof message !== 'string') {
            channel?.onmessage(message)
            return
        }
        const parsed = JSON.parse(message)
        channel?.onmessage(parsed)
        // Last messages: a stream's or SFTP session's `closed`, a client's `disconnect`
        if (parsed?.event === 'closed' || parsed?.event === 'disconnect') {
            channels.delete(callback)
            const data = dataChannels.get(callback)
            if (data !== undefined) {
                channels.delete(data)
                dataChannels.delete(callback)
            }
        }
    }

    const open = async (host: string, port: number, sink: SocketSink): Promise<SocketHandle> => {
        let ended = false
        const end = () => {
            if (!ended) {
                ended = true
                sink.end()
                sink.free()
            }
        }
        try {
            return await openSocket(host, port, { data: d => ended || sink.data(d), end })
        } catch (error) {
            end()
            throw error
        }
    }

    let client: Promise<SshWasm>|null = null
    const getClient = () => {
        client ??= load().then(async module => {
            await module.default()
            return new module.SshWasm(emit, open)
        }).catch(error => {
            client = null
            throw error
        })
        return client
    }

    return {
        Channel: WasmChannel as SSHIPC['Channel'],
        async invoke<T> (cmd: string, args?: Record<string, unknown>|Uint8Array|ArrayBuffer|number[], options?: { headers: Record<string, string> }): Promise<T> {
            let json: Record<string, unknown> = {}
            let body: Uint8Array|null = null
            if (args instanceof Uint8Array || args instanceof ArrayBuffer || Array.isArray(args)) {
                const target = BODY_TARGETS[cmd]
                if (!target) {
                    throw { kind: 'invalidArgument', message: `${cmd} takes no raw body` }
                }
                body = asBytes(args)
                json = { [target[1]]: Number(options?.headers[target[0]]) }
            } else if (args) {
                json = args
            }
            if (cmd === 'ssh_channel_activate' && json.onEvent instanceof WasmChannel && json.onData instanceof WasmChannel) {
                dataChannels.set(json.onEvent.id, json.onData.id)
            }
            const ssh = await getClient()
            const result = await ssh.invoke(cmd, JSON.stringify(json), body)
            return (typeof result === 'string' ? JSON.parse(result) : result) as T
        },
    }
}
