// Stands in for the SSH client when this app was built without it (vite.config.ts), e.g. by
// `vitest` on a machine without the Rust toolchain.
export class SocketSink { }

export class SshWasm {
    constructor () {
        throw new Error('This build of Tabby Web has no SSH client (webapp/scripts/ssh-wasm.mjs did not run)')
    }
}

export default async function init (): Promise<void> { }
