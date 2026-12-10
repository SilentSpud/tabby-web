/**
 * The browser SSH client: tabby's `crates/tabby-ssh-web`, built by `scripts/ssh-wasm.mjs`
 * (wasm-bindgen `--target web`). vite.config.ts points this name at the build, or at
 * `unavailable.ts` when there is none.
 */
declare module 'tabby-ssh-wasm' {
    /** Where the page delivers what arrives on a socket opened by `openSocket` */
    export class SocketSink {
        private constructor ()
        free (): void
        data (bytes: Uint8Array): void
        /** The socket closed; russh sees end of stream */
        end (): void
    }

    export interface SocketHandle {
        write (bytes: Uint8Array): void
        close (): void
    }

    export class SshWasm {
        constructor (
            emit: (callback: number, message: string|Uint8Array) => void,
            openSocket: (host: string, port: number, sink: SocketSink) => Promise<SocketHandle>,
        )
        free (): void
        /** Resolves to JSON text, or bytes; rejects with `{ kind, message }` */
        invoke (cmd: string, args: string, body?: Uint8Array|null): Promise<string|Uint8Array>
    }

    export default function init (options?: { module_or_path?: unknown }): Promise<unknown>
}
