// For the SSH end-to-end check: a throwaway OpenSSH server (key logins only, since it runs without root), a
// connection gateway speaking the real protocol (bridge/src/socket.ts) that relays to it over TCP, and that
// gateway's admin port (TLS from a throwaway CA) so the server can register it as a shared one. Nothing needed
// but /usr/sbin/sshd, ssh-keygen and openssl.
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

export interface Gateway {
  url: string
  port: number
  connections: () => number
  // Connections made with a token the admin port issued: through the server's relay
  relayed: () => number
  authorize: (token: string) => void
  stop: () => void
}

interface Relay { authorized: boolean, issued: boolean, tcp: Socket | null }

// The gateway side of the handshake: hello → hello+token → ready → connect → connected, then binary frames both ways
export function startGateway (token: string): Gateway {
  let connections = 0
  let relayed = 0
  const issued = new Set<string>()
  const server = Bun.serve<Relay>({
    hostname: '127.0.0.1',
    port: 0,
    fetch (req, srv) {
      return srv.upgrade(req, { data: { authorized: false, issued: false, tcp: null } }) ? undefined : new Response('websocket only', { status: 400 })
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
          ws.data.issued = issued.has(msg.auth_token ?? '')
          if (msg.auth_token !== token && !ws.data.issued) {
            ws.send(JSON.stringify({ _: 'error', details: 'Bad auth token' }))
            ws.close()
            return
          }
          ws.data.authorized = true
          ws.send(JSON.stringify({ _: 'ready' }))
        } else if (msg._ === 'connect' && ws.data.authorized) {
          const tcp = connect(msg.port ?? 0, msg.host ?? '', () => {
            connections++
            if (ws.data.issued) relayed++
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
  return {
    url: `ws://127.0.0.1:${server.port}`,
    port: server.port ?? 0,
    connections: () => connections,
    relayed: () => relayed,
    authorize: t => { issued.add(t) },
    stop: () => { void server.stop(true) },
  }
}

export interface AdminPort { port: number, caFile: string, stop: () => void }

function openssl (args: string[]): void {
  const r = spawnSync('openssl', args, { encoding: 'utf8' })
  if (r.status !== 0) throw new Error(`openssl ${args[0]} failed: ${r.stderr}`)
}

// The gateway's admin port: TLS with a certificate for localhost from a throwaway CA (`caFile`, for
// CONNECTION_GATEWAY_AUTH_CA), taking `authorize-client` tokens for `gateway`. No client certificate asked for.
export function startAdminPort (gateway: Gateway): AdminPort {
  const dir = mkdtempSync(join(tmpdir(), 'tabby-e2e-pki-'))
  const f = (name: string): string => join(dir, name)
  const ec = ['-newkey', 'ec', '-pkeyopt', 'ec_paramgen_curve:P-256', '-nodes']
  openssl(['req', '-x509', ...ec, '-keyout', f('ca.key'), '-out', f('ca.pem'), '-subj', '/CN=tabby e2e CA', '-days', '1',
    '-addext', 'basicConstraints=critical,CA:TRUE', '-addext', 'keyUsage=critical,keyCertSign'])
  openssl(['req', ...ec, '-keyout', f('key.pem'), '-out', f('leaf.csr'), '-subj', '/CN=localhost'])
  writeFileSync(f('leaf.ext'), 'subjectAltName=DNS:localhost,IP:127.0.0.1\nextendedKeyUsage=serverAuth\n')
  openssl(['x509', '-req', '-in', f('leaf.csr'), '-CA', f('ca.pem'), '-CAkey', f('ca.key'), '-CAcreateserial',
    '-out', f('cert.pem'), '-days', '1', '-extfile', f('leaf.ext')])
  const server = Bun.serve({
    hostname: '127.0.0.1',
    port: 0,
    tls: { cert: readFileSync(f('cert.pem'), 'utf8'), key: readFileSync(f('key.pem'), 'utf8') },
    fetch (req, srv) {
      return srv.upgrade(req, { data: undefined }) ? undefined : new Response('websocket only', { status: 400 })
    },
    websocket: {
      message (_ws, message) {
        const msg = JSON.parse(String(message)) as { _: string, token?: string }
        if (msg._ === 'authorize-client' && msg.token) gateway.authorize(msg.token)
      },
    },
  })
  return { port: server.port ?? 0, caFile: f('ca.pem'), stop: () => { void server.stop(true) } }
}
