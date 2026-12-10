import { setSSHBackend } from 'tabby-ssh'
import type { WebConnector } from '../connector'
import { createSSHIPC, type OpenSocket, type SshWasmModule } from './ipc'

export { createSSHIPC } from './ipc'
export type { OpenSocket, SSHIPC, SSHSocket, SshWasmModule } from './ipc'

/**
 * Gateway sockets for the SSH client. Straight from the connector rather than through
 * `WebBackend.openTcp`, whose stream replays all output to late subscribers and so would keep a
 * whole session (or SFTP transfer) in memory.
 */
export function gatewaySockets (connector: WebConnector): OpenSocket {
    return (host, port, handlers) => new Promise((resolve, reject) => {
        if (typeof connector.createSocket !== 'function') {
            reject(new Error('This page provides no connection gateway'))
            return
        }
        const socket = connector.createSocket()
        let connected = false
        socket.data$.subscribe(handlers.data)
        socket.close$.subscribe(() => handlers.end())
        socket.error$.subscribe(error => {
            if (!connected) {
                reject(error instanceof Error ? error : new Error(String(error)))
            }
            handlers.end()
        })
        socket.connect$.subscribe(() => {
            connected = true
            resolve({
                write: data => socket.write(data),
                close: () => socket.close(),
            })
        })
        socket.connect({ host, port }).catch(reject)
    })
}

/** Points tabby-ssh at the WebAssembly SSH client */
export function installWebSSH (connector: WebConnector): void {
    setSSHBackend(createSSHIPC(() => import('tabby-ssh-wasm') as Promise<SshWasmModule>, gatewaySockets(connector)))
}
