// End to end against the real server (plan §4.6 step 6): login, config switch, settings, admin refusal and an
// audited admin change, and the bridge contract with a real Tabby build in the iframe. Runs twice: the terminal
// on the site's origin, then on its own (APP_ORIGIN: localhost while the site is 127.0.0.1). Any Content
// Security Policy violation, in the page or the iframe, fails the run.
//
//   cd bridge && bun run build && bun run test:e2e    (E2E_RELEASE=1 for a release site; it runs cargo leptos build)
//   E2E_MODES=same-origin or E2E_MODES=app-origin runs one of the two
import { chromium } from 'playwright'
import type { Browser, Frame, Page } from 'playwright'
import { existsSync } from 'node:fs'
import { ALICE_TOKEN, VERSION, login, startServer } from './server'
import { SSHD, startAdminPort, startGateway, startSshd } from './ssh'

const failures: string[] = []
function check (ok: boolean, what: string): void {
  console.log(`${ok ? 'ok  ' : 'FAIL'} ${what}`)
  if (!ok) failures.push(what)
}

const CSP = 'CSP violation: '

async function newPage (browser: Browser, errors: string[], violations: string[], init?: () => void): Promise<Page> {
  const context = await browser.newContext({ viewport: { width: 1280, height: 800 } })
  // Every frame, the cross-origin terminal included, reports what its policy blocked
  await context.addInitScript(prefix => {
    document.addEventListener('securitypolicyviolation', e => {
      console.error(`${prefix}${e.effectiveDirective} blocked ${e.blockedURI || 'inline'} in ${e.documentURI}`)
    })
  }, CSP)
  if (init) await context.addInitScript(init)
  const page = await context.newPage()
  page.on('console', m => {
    if (m.text().startsWith(CSP)) violations.push(m.text())
    else if (m.type() === 'error') errors.push(m.text())
  })
  page.on('pageerror', e => { errors.push(e.message); if (process.env.E2E_STACKS) console.log('PAGEERROR', e.stack) })
  // Failed requests explain most hangs, e.g. a missing /pkg or /bridge asset
  page.on('requestfailed', r => { errors.push(`request failed: ${r.url()} (${r.failure()?.errorText ?? ''})`) })
  page.on('response', r => { if (r.status() >= 400) errors.push(`${r.status()} ${r.url()}`) })
  return page
}

const api = async (page: Page, path: string): Promise<any> =>
  await page.evaluate(async p => await (await fetch(p)).json(), path)

// POST /api/1/gateways/choose the way the bridge does it, CSRF header included
const choose = async (page: Page): Promise<{ status: number, detail: unknown, url: unknown }> =>
  await page.evaluate(async () => {
    const xsrf = document.cookie.split('; ').find(c => c.startsWith('XSRF-TOKEN='))?.slice(11)
    const headers: Record<string, string> = { 'Content-Type': 'application/json', ...(xsrf ? { 'X-XSRF-TOKEN': xsrf } : {}) }
    const res = await fetch('/api/1/gateways/choose', { method: 'POST', headers, body: '{}', credentials: 'include' })
    const body = await res.json()
    return { status: res.status, detail: body.detail, url: body.url }
  })

// waitForFunction doesn't await an async predicate, so poll from here
async function until (what: () => Promise<boolean>, timeout = 15_000): Promise<boolean> {
  for (const end = Date.now() + timeout; Date.now() < end;) {
    if (await what()) return true
    await new Promise(r => setTimeout(r, 200))
  }
  return false
}

async function terminal (page: Page): Promise<Frame> {
  await page.locator('iframe.main-frame:not([hidden])').waitFor({ timeout: 30_000 })
  for (let i = 0; i < 300; i++) {
    const frame = page.frames().find(f => f.url().includes('/terminal'))
    if (frame && await frame.evaluate(() => '__connector__' in window).catch(() => false)) return frame
    await page.waitForTimeout(100)
  }
  throw new Error('the terminal iframe never got its connector')
}

// Init script: keeps the Tabby app's root injector in `window.__e2eInjector` (the web platform hands it to the
// connector's optional `onAppStarted` once the app has booted)
function captureInjector (): void {
  let connector: any
  Object.defineProperty(window, '__connector__', {
    configurable: true,
    get: () => connector,
    set: value => {
      connector = value
      value.onAppStarted = (injector: unknown) => { (window as any).__e2eInjector = injector }
    },
  })
}

async function bootedApp (page: Page): Promise<Frame> {
  for (let i = 0; i < 600; i++) {
    const frame = page.frames().find(f => f.url().includes('/terminal'))
    if (frame && await frame.evaluate(() => !!(window as any).__e2eInjector).catch(() => false)) return frame
    await page.waitForTimeout(100)
  }
  throw new Error('the Tabby app never booted')
}

// Opens the SSH profile, answers the host key prompt if `acceptHostKey`, runs a command in the shell and returns
// whether its output came back, plus whether a host key prompt was shown
const VAULT_PASSPHRASE = 'e2e vault passphrase'

// The vault asks for its passphrase in a modal whenever it isn't remembered
async function unlockVault (frame: Frame): Promise<void> {
  const input = frame.locator('input[placeholder="Master passphrase"]')
  if (await input.isVisible().catch(() => false)) {
    await input.fill(VAULT_PASSPHRASE)
    await input.press('Enter')
  }
}

async function sshRoundTrip (frame: Frame, profile: object, acceptHostKey: boolean): Promise<{ output: boolean, prompted: boolean }> {
  await frame.evaluate(async p => {
    const w = window as any
    const core = w.__tabbyShared__['tabby-core']
    w.__e2eOut = ''
    w.__e2eTab = await w.__e2eInjector.get(core.ProfilesService).openNewTabForProfile(p)
  }, profile)
  let prompted = false
  const accept = frame.getByText('Accept and remember key')
  const ready = async (): Promise<boolean> => await frame.evaluate(() => {
    const w = window as any
    const tabs = [w.__e2eTab, ...(w.__e2eTab?.getAllTabs?.() ?? [])]
    const tab = tabs.find(t => t?.session?.open)
    if (tab && !w.__e2eSubscribed?.has(tab.session)) {
      w.__e2eSubscribed ??= new WeakSet()
      w.__e2eSubscribed.add(tab.session)
      tab.session.output$.subscribe((d: string) => { w.__e2eOut += d })
      tab.sendInput('echo marker-$((6*7))\r')
    }
    return !!tab
  })
  for (const end = Date.now() + 30_000; Date.now() < end;) {
    await unlockVault(frame)
    if (acceptHostKey && !prompted && await accept.isVisible().catch(() => false)) {
      prompted = true
      await accept.click()
    }
    if (await ready()) break
    await frame.page().waitForTimeout(200)
  }
  prompted ||= await accept.isVisible().catch(() => false)
  const output = await until(async () => await frame.evaluate(() => ((window as any).__e2eOut as string).includes('marker-42')), 15_000)
  return { output, prompted }
}

async function openDialog (page: Page, title: string): Promise<void> {
  await page.getByTitle(title).click()
  await page.locator('dialog[open] .dlg-box').waitFor()
}

interface Mode { name: string, port: number, env: (port: number) => Record<string, string> }

const MODES: Mode[] = [
  { name: 'same-origin', port: 9876, env: () => ({}) },
  {
    name: 'app-origin',
    port: 9877,
    env: port => ({ APP_ORIGIN: `http://localhost:${port}`, SITE_ORIGIN: `http://127.0.0.1:${port}` }),
  },
]

async function main (mode: Mode): Promise<void> {
  console.log(`\n# ${mode.name}`)
  const port = Number(process.env.E2E_PORT ?? mode.port)
  // A shared gateway, registered at startup; the SSH check also uses it as erin's own gateway
  const gateway = startGateway('e2e-gateway-token')
  const admin = startAdminPort(gateway)
  const server = await startServer(port, {
    ...mode.env(port),
    CONNECTION_GATEWAY_AUTH_CA: admin.caFile,
    E2E_GATEWAY: `localhost:${gateway.port}:${admin.port}`,
  })
  const base = server.base
  const appOrigin = mode.env(port).APP_ORIGIN
  const browser = await chromium.launch()
  const errors: string[] = []
  const violations: string[] = []
  try {
    // Anonymous: a temporary config, Tabby running, the nudge to log in
    const anon = await newPage(browser, errors, violations)
    await anon.goto(`${base}/`)
    await terminal(anon)
    check(await anon.getByText('To save profiles and settings').isVisible(), 'anonymous visitor is asked to log in')
    const anonChoose = await choose(anon)
    check(anonChoose.status === 403 && anonChoose.detail === 'Log in to connect through a connection gateway.', 'anonymous visitors get no gateway token')

    // A new GitHub user signs up; the page makes them a config
    const dave = await newPage(browser, errors, violations)
    await login(dave, base, 'dave')
    const frame = await terminal(dave)
    let me = await api(dave, '/api/1/user')
    check(me.username === 'dave' && me.active_config !== null, 'GitHub sign-up lands on / with an active config')
    // Past the login check, the shared gateway takes a token and the page gets a relay ticket
    const daveChoose = await choose(dave)
    check(daveChoose.status === 200 && daveChoose.url === '/api/1/gateways/connect', 'a signed-in user gets a relay ticket for the shared gateway')

    // Bridge contract: everything Tabby calls on `window.__connector__`
    const contract = await frame.evaluate(async () => {
      const c = (window as any).__connector__
      const socket = c.createSocket()
      return {
        version: c.getAppVersion(),
        config: typeof await c.loadConfig(),
        socket: ['connect', 'write', 'close'].every(k => typeof socket[k] === 'function') &&
          ['connect$', 'data$', 'error$', 'close$'].every(k => typeof socket[k]?.subscribe === 'function'),
      }
    })
    check(contract.version === VERSION, `getAppVersion() is the bundled ${VERSION}`)
    check(contract.config === 'string', 'loadConfig() returns text')
    check(contract.socket, 'createSocket() has the SocketProxy shape')
    // A mapping, since Tabby reads it back on the next load; no trailing newline, as the API trims like DRF did
    const marker = `e2eMarker: ${Date.now()}`
    await frame.evaluate(async m => { await (window as any).__connector__.saveConfig(m) }, marker)
    await dave.evaluate(async () => { await (window as any).tabbyBridge.flush() })
    // Tabby may save its own config over the marker meanwhile; either way the latest save must be on the server
    const latest = await frame.evaluate(async () => await (window as any).__connector__.loadConfig())
    const saved = await api(dave, `/api/1/configs/${me.active_config}`)
    check(saved.content === latest, `saveConfig() reaches the server after flush()${saved.content === latest ? '' : ` (server ${String(saved.content).length} B, page ${String(latest).length} B, marker ${saved.content === marker})`}`)
    // main.tsx removes the preload logo once the app mounts, or appends .boot-error if boot fails
    const booted = await until(async () => await frame.locator('app-root .preload-logo').count() === 0, 30_000)
    check(booted && await frame.locator('.boot-error').count() === 0, 'Tabby itself boots in the iframe')

    if (appOrigin) {
      // Script in the terminal gets neither the site's session nor its API
      check(new URL(frame.url()).origin === appOrigin, `the terminal runs on ${appOrigin}`)
      const inside = await frame.evaluate(async () => {
        let parentReadable = true
        try { void window.parent.document.title } catch { parentReadable = false }
        return { cookies: document.cookie, api: (await fetch('/api/1/user')).status, sf: (await fetch('/_sf/admin/me', { method: 'POST' })).status, parentReadable }
      })
      check(inside.cookies === '' && !inside.parentReadable, 'the terminal sees no site cookies and cannot reach into the page')
      check(inside.api === 404 && inside.sf === 404, 'the app origin answers no API or server function')
      check((await api(dave, '/api/1/user')).username === 'dave', 'the site keeps its session')
    }

    // Config switch: a new config becomes active, then the first one again
    const first = me.active_config
    await openDialog(dave, 'Manage configs')
    await dave.getByText('New config').click()
    const active = async (): Promise<number> => (await api(dave, '/api/1/user')).active_config
    check(await until(async () => await active() !== first), 'New config becomes the active one')
    await openDialog(dave, 'Manage configs')
    await dave.locator('.list-action').first().click()
    check(await until(async () => await active() === first), 'switching back makes the first config active')

    // The sync token is stored hashed: Settings shows a new one once, and it works
    await openDialog(dave, 'Settings')
    check(await dave.locator('#dlg-sync-token').count() === 0, 'Settings shows no stored sync token')
    await dave.locator('dialog[open] button[title="Regenerate"]').click()
    await dave.locator('dialog[open] .dlg-confirm button', { hasText: 'Regenerate' }).click()
    await dave.locator('#dlg-sync-token').waitFor()
    const synced = await dave.locator('#dlg-sync-token').inputValue()
    check(/^[0-9a-f]{128}$/.test(synced) && await dave.getByText("you won't see it again").isVisible(), 'a regenerated token is shown once')
    const byToken = await browser.newContext({ extraHTTPHeaders: { Authorization: `Bearer ${synced}` } })
    check((await (await byToken.request.get(`${base}/api/1/user`)).json()).username === 'dave', 'the shown token works')
    await byToken.close()
    await dave.getByRole('button', { name: 'Cancel' }).click()
    await dave.locator('dialog[open]').waitFor({ state: 'detached' }).catch(() => {})

    // Settings → Apply writes the gateway pair
    await openDialog(dave, 'Settings')
    await dave.getByText('Use a custom connection gateway').click()
    await dave.locator('#dlg-gw-addr').fill('wss://gw.example.test')
    await dave.locator('#dlg-gw-token').fill('gw-token')
    await dave.getByRole('button', { name: 'Apply' }).click()
    await dave.locator('dialog[open]').waitFor({ state: 'detached' }).catch(() => {})
    me = await api(dave, '/api/1/user')
    check(me.custom_connection_gateway === 'wss://gw.example.test' && me.custom_connection_gateway_token === 'gw-token', 'Settings → Apply saves the gateway')

    // The admin zone refuses a non-staff session and a valid sync token
    const policy = (await dave.goto(`${base}/`))?.headers()['content-security-policy'] ?? ''
    check(/script-src 'self' 'nonce-[\w-]{22}'/.test(policy) && policy.includes(`frame-src ${appOrigin ?? "'self'"}`), 'the page carries a nonce CSP framing only the terminal origin')
    const refused = await dave.goto(`${base}/admin`)
    check(refused?.status() === 403, 'non-staff session gets 403 on /admin')
    const token = await browser.newContext({ extraHTTPHeaders: { Authorization: `Bearer ${ALICE_TOKEN}` } })
    check((await token.request.get(`${base}/admin/users`)).status() === 403, "staff member's sync token gets 403 on /admin/users")
    const sf = await token.request.post(`${base}/_sf/admin/users`, { form: { q: '', page: '1' }, headers: { Origin: base } })
    check(sf.status() === 403, "staff member's sync token gets 403 from /_sf/admin/users")
    await token.close()

    // A staff member deactivates dave; the change is in the audit log
    const alice = await newPage(browser, errors, violations)
    await login(alice, base, 'alice-gh')
    await alice.goto(`${base}/admin/users`)
    await alice.getByRole('link', { name: 'dave' }).click()
    await alice.getByText('Flags').waitFor()
    await alice.locator('label.switch', { hasText: 'Active' }).locator('input').click()
    await alice.waitForTimeout(500)
    await alice.goto(`${base}/admin/audit`)
    const row = alice.locator('tr', { hasText: 'user.update' }).first()
    await row.waitFor()
    check((await row.textContent())?.includes('alice') ?? false, 'admin toggle is audited with its actor')
    check((await api(alice, `/api/1/user`)).username === 'alice', 'admin session still works')
    const after = await dave.goto(`${base}/`)
    check(after?.ok() === true && await dave.getByTitle('Log in').count() === 1, 'the deactivated user is logged out')

    // SSH end to end: the WebAssembly client in the app, through a connection gateway, to a real OpenSSH server
    if (!existsSync(SSHD)) {
      console.log(`skip SSH: ${SSHD} not found`)
    } else {
      const sshd = await startSshd()
      try {
        const erin = await newPage(browser, errors, violations, captureInjector)
        await login(erin, base, 'erin')
        await terminal(erin)
        await openDialog(erin, 'Settings')
        await erin.getByText('Use a custom connection gateway').click()
        await erin.locator('#dlg-gw-addr').fill(gateway.url)
        await erin.locator('#dlg-gw-token').fill('e2e-gateway-token')
        await erin.getByRole('button', { name: 'Apply' }).click()
        await erin.locator('dialog[open]').waitFor({ state: 'detached' }).catch(() => {})
        await erin.reload()
        const app = await bootedApp(erin)
        // The private key comes from the vault, as a user would add it in the profile editor
        await app.evaluate(async ({ key, passphrase }) => {
          const w = window as any
          const core = w.__tabbyShared__['tabby-core']
          const vault = w.__e2eInjector.get(core.VaultService)
          await vault.setEnabled(true, passphrase)
          // Asks for the passphrase (unlockVault below)
          void vault.addSecret({ type: 'file', key: { id: 'e2e-key', description: 'e2e key' }, value: btoa(key) })
            .then(() => { w.__e2eKeyStored = true })
        }, { key: sshd.privateKey, passphrase: VAULT_PASSPHRASE })
        check(await until(async () => {
          await unlockVault(app)
          return await app.evaluate(() => !!(window as any).__e2eKeyStored)
        }), 'SSH: the private key is stored in the vault')
        const profile = {
          type: 'ssh',
          name: 'e2e sshd',
          // No multiplexing, so the second tab makes a second connection and checks the host key again
          options: { host: '127.0.0.1', port: sshd.port, user: sshd.user, auth: 'publicKey', privateKeys: ['vault://e2e-key'], reuseSession: false },
        }
        const first = await sshRoundTrip(app, profile, true)
        check(first.prompted, 'SSH: an unknown host key is shown for verification')
        check(first.output, 'SSH: a command runs in the shell over the gateway (key from the vault)')
        const known = await app.evaluate(p => (window as any).__e2eInjector.get((window as any).__tabbyShared__['tabby-core'].ConfigService)
          .store.ssh.knownHosts.some((h: any) => h.host === '127.0.0.1' && h.port === p), sshd.port)
        check(known, 'SSH: the accepted host key is in the known hosts')
        const second = await sshRoundTrip(app, profile, false)
        check(second.output && !second.prompted, 'SSH: a known host connects without a prompt')
        check(gateway.connections() === 2, `SSH: both connections went through the gateway (${gateway.connections()})`)

        // Without a gateway of her own, the connection goes through the server's relay to the shared gateway
        await openDialog(erin, 'Settings')
        // The switch is on once the dialog has the user's gateway
        await erin.locator('#dlg-gw-addr').waitFor()
        await erin.getByRole('checkbox', { name: 'Use a custom connection gateway' }).uncheck()
        await erin.locator('#dlg-gw-addr').waitFor({ state: 'detached' })
        await erin.getByRole('button', { name: 'Apply' }).click()
        await erin.locator('dialog[open]').waitFor({ state: 'detached' }).catch(() => {})
        check(await until(async () => (await api(erin, '/api/1/user')).custom_connection_gateway === null), 'Settings → Apply turns the custom gateway off')
        await erin.reload()
        const relayedApp = await bootedApp(erin)
        const third = await sshRoundTrip(relayedApp, profile, true)
        check(third.output, 'SSH: a command runs in the shell through the relay to the shared gateway')
        check(gateway.relayed() === 1, `SSH: the shared gateway got a token from the server, not the page (${gateway.relayed()})`)
      } finally {
        sshd.stop()
      }
    }

    // Log out everywhere from a second browser ends the first one's session too
    const alice2 = await newPage(browser, errors, violations)
    await login(alice2, base, 'alice-gh')
    // The settings button works once the page has hydrated, which the terminal waits for
    await terminal(alice2)
    await openDialog(alice2, 'Settings')
    await alice2.getByRole('button', { name: 'Log out everywhere' }).first().click()
    await alice2.locator('dialog[open] .dlg-confirm button', { hasText: 'Log out everywhere' }).click()
    check(await until(async () => await alice2.getByTitle('Log in').count() === 1), 'log out everywhere signs this browser out')
    await alice.goto(`${base}/`)
    check(await alice.getByTitle('Log in').count() === 1, 'and every other browser')
  } catch (e) {
    // Leave the next failure self-explaining: where each page was and what it logged
    for (const page of browser.contexts().flatMap(c => c.pages())) {
      console.error(`page ${page.url()}\n${(await page.locator('body').innerText().catch(() => '')).slice(0, 400)}`)
    }
    console.error(`page errors:\n  ${errors.join('\n  ') || '(none)'}`)
    throw e
  } finally {
    await browser.close()
    server.stop()
    admin.stop()
    gateway.stop()
  }
  // Tabby's own dist logs its missing optional assets, the 403 pages log their status and navigations abort requests
  const real = errors.filter(e => !/403|favicon|Failed to load resource|^\d{3} |ERR_ABORTED/.test(e))
  check(real.length === 0, `no console errors${real.length ? `: ${real.join(' | ')}` : ''}`)
  check(violations.length === 0, `no CSP violations${violations.length ? `: ${[...new Set(violations)].join(' | ')}` : ''}`)
}

const only = process.env.E2E_MODES?.split(',')
for (const mode of MODES.filter(m => !only || only.includes(m.name))) {
  await main(mode)
}
if (failures.length) {
  console.error(`\n${failures.length} failed`)
  process.exitCode = 1
}
