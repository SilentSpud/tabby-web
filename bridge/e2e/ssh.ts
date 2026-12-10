// For the SSH end-to-end check: a throwaway OpenSSH server (key logins only, since it runs without root) and a
// connection gateway speaking the real protocol (bridge/src/socket.ts) that relays to it over TCP. Neither needs
// anything but /usr/sbin/sshd and ssh-keygen.
import { spawn, spawnSync } from 'node:child_process'
import type { ChildProcess } from 'node:child_process'
import { mkdtempSync, readFileSync, writeFileSync } from 'node:fs'
import { connect, createServer } from 'node:net'
import type { Socket } from 'node:net'
import { tmpdir, userInfo } from 'node:os'
import { join } from 'node:path'

export const SSHD = '/usr/sbin/sshd'

export interface Sshd { port: number, user: string, privateKey: string, stop: () => void }

async function freePort (): Promise<number> {
  return await new Promise(resolve => {
    const server = createServer()
    server.listen(0, '127.0.0.1', () => {
      const address = server.address()
      server.close(() => { resolve(typeof address === 'object' && address ? address.port : 0) })
    })
  })
}

export async function startSshd (): Promise<Sshd> {
  const dir = mkdtempSync(join(tmpdir(), 'tabby-e2e-sshd-'))
  for (const name of ['host', 'id_ed25519']) {
    const r = spawnSync('ssh-keygen', ['-q', '-t', 'ed25519', '-N', '', '-C', name, '-f', join(dir, name)])
    if (r.status !== 0) throw new Error(`ssh-keygen failed: ${r.stderr}`)
  }
  writeFileSync(join(dir, 'authorized_keys'), readFileSync(join(dir, 'id_ed25519.pub')))
  const port = await freePort()
  writeFileSync(join(dir, 'sshd_config'), [
    `Port ${port}`, 'ListenAddress 127.0.0.1', `HostKey ${dir}/host`, `PidFile ${dir}/sshd.pid`,
    `AuthorizedKeysFile ${dir}/authorized_keys`, 'StrictModes no', 'UsePAM no', 'PasswordAuthentication no',
    'KbdInteractiveAuthentication no', 'PubkeyAuthentication yes', 'Subsystem sftp internal-sftp', '',
  ].join('\n'))
  const child: ChildProcess = spawn(SSHD, ['-D', '-e', '-f', join(dir, 'sshd_config')], { stdio: ['ignore', 'ignore', 'pipe'] })
  let log = ''
  child.stderr?.on('data', (chunk: Buffer) => { log += chunk.toString() })
  for (let i = 0; ; i++) {
    const up = await new Promise<boolean>(resolve => {
      const s = connect(port, '127.0.0.1', () => { s.destroy(); resolve(true) }).on('error', () => { resolve(false) })
    })
    if (up) break
    if (i > 200 || child.exitCode !== null) throw new Error(`sshd did not start: ${log}`)
    await new Promise(r => setTimeout(r, 50))
  }
  return {
    port,
    user: userInfo().username,
    privateKey: readFileSync(join(dir, 'id_ed25519'), 'utf8'),
    stop: () => { child.kill() },
  }
}

export interface Gateway { url: string, connections: () => number, stop: () => void }

interface Relay { authorized: boolean, tcp: Socket | null }

// The gateway side of the handshake: hello → hello+token → ready → connect → connected, then binary frames both ways
export function startGateway (token: string): Gateway {
  let connections = 0
  const server = Bun.serve<Relay>({
    hostname: '127.0.0.1',
    port: 0,
    fetch (req, srv) {
      return srv.upgrade(req, { data: { authorized: false, tcp: null } }) ? undefined : new Response('websocket only', { status: 400 })
    },
    websocket: {
      open (ws) { ws.send(JSON.stringify({ _: 'hello' })) },
      message (ws, message) {
        if (typeof message !== 'string') {
          ws.data.tcp?.write(message)
          return
        }
        const msg = JSON.parse(message) as { _: string, auth_token?: string, host?: string, port?: number }
        if (msg._ === 'hello') {
          if (msg.auth_token !== token) {
            ws.send(JSON.stringify({ _: 'error', details: 'Bad auth token' }))
            ws.close()
            return
          }
          ws.data.authorized = true
          ws.send(JSON.stringify({ _: 'ready' }))
        } else if (msg._ === 'connect' && ws.data.authorized) {
          const tcp = connect(msg.port ?? 0, msg.host ?? '', () => {
            connections++
            ws.send(JSON.stringify({ _: 'connected' }))
          })
          tcp.on('data', chunk => { ws.send(chunk) })
          tcp.on('error', e => { ws.send(JSON.stringify({ _: 'error', details: e.message })); ws.close() })
          tcp.on('close', () => { ws.close() })
          ws.data.tcp = tcp
        }
      },
      close (ws) { ws.data.tcp?.destroy() },
    },
  })
  return { url: `ws://127.0.0.1:${server.port}`, connections: () => connections, stop: () => { void server.stop(true) } }
}
