// End to end against the real server (plan §4.6 step 6): login, config switch, settings, admin refusal and an
// audited admin change, and the bridge contract with a real Tabby build in the iframe. Runs twice: the terminal
// on the site's origin, then on its own (APP_ORIGIN: localhost while the site is 127.0.0.1). Any Content
// Security Policy violation, in the page or the iframe, fails the run.
//
//   cd bridge && bun run build && bun run test:e2e    (E2E_RELEASE=1 for a release site; it runs cargo leptos build)
//   E2E_MODES=same-origin or E2E_MODES=app-origin runs one of the two
import { chromium } from 'playwright'
import type { Browser, Frame, Page } from 'playwright'
import { ALICE_TOKEN, VERSION, login, startServer } from './server'

const failures: string[] = []
function check (ok: boolean, what: string): void {
  console.log(`${ok ? 'ok  ' : 'FAIL'} ${what}`)
  if (!ok) failures.push(what)
}

const CSP = 'CSP violation: '

async function newPage (browser: Browser, errors: string[], violations: string[]): Promise<Page> {
  const context = await browser.newContext({ viewport: { width: 1280, height: 800 } })
  // Every frame, the cross-origin terminal included, reports what its policy blocked
  await context.addInitScript(prefix => {
    document.addEventListener('securitypolicyviolation', e => {
      console.error(`${prefix}${e.effectiveDirective} blocked ${e.blockedURI || 'inline'} in ${e.documentURI}`)
    })
  }, CSP)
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
  const server = await startServer(port, mode.env(port))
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

    // A new GitHub user signs up; the page makes them a config
    const dave = await newPage(browser, errors, violations)
    await login(dave, base, 'dave')
    const frame = await terminal(dave)
    let me = await api(dave, '/api/1/user')
    check(me.username === 'dave' && me.active_config !== null, 'GitHub sign-up lands on / with an active config')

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
