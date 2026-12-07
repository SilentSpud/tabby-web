// Look-and-feel capture (plan §4.1): screenshots the Leptos UI on the real server (`e2e/server.ts`: SQLite, a real
// Tabby install, GitHub mocked) at three widths and writes a review page beside the Angular baselines. No pixel
// threshold; a person signs off.
//
//   cd bridge && bun run build && bun run test:look    (builds the site itself, see e2e/server.ts)
import { chromium } from 'playwright'
import type { Browser, BrowserContext, Page } from 'playwright'
import { mkdirSync, readdirSync, writeFileSync } from 'node:fs'
import { join, resolve } from 'node:path'
import { login, startServer } from '../e2e/server'

const OUT = resolve(import.meta.dir, '../../crates/app/tests/look')
const SHOTS = join(OUT, 'shots')
const BASELINE = '../fixtures/baseline'

const WIDTHS: Array<[string, number, number]> = [['1440', 1440, 900], ['900', 900, 700], ['390', 390, 844]]

interface Scene {
  name: string
  title: string
  as: 'anon' | 'dave' | 'alice-gh'   // a GitHub persona; dave is a plain user, alice-gh the seeded superuser
  path: string
  act?: (page: Page) => Promise<void>
  baseline?: string     // baseline file stem, without -desktop/-mobile
}

const open = (label: string) => async (page: Page): Promise<void> => {
  await page.getByTitle(label).click()
  await page.locator('dialog[open] .dlg-box').waitFor()
  await page.waitForTimeout(250)
}

const SCENES: Scene[] = [
  { name: 'app-anonymous', title: '/ anonymous', as: 'anon', path: '/', baseline: 'app-anonymous' },
  { name: 'app', title: '/ logged in', as: 'dave', path: '/', baseline: 'app' },
  { name: 'login', title: '/login, GitHub configured', as: 'anon', path: '/login', baseline: 'login' },
  { name: 'config-modal', title: 'Config dialog', as: 'dave', path: '/', act: open('Manage configs'), baseline: 'config-modal' },
  {
    name: 'version-menu',
    title: 'Version menu',
    as: 'dave',
    path: '/',
    act: async page => {
      await open('Manage configs')(page)
      await page.locator('.menu-toggle').click()
      await page.waitForTimeout(150)
    },
  },
  { name: 'settings-modal', title: 'Settings dialog', as: 'dave', path: '/', act: open('Settings'), baseline: 'settings-modal' },
  {
    name: 'upgrade-modal',
    title: 'Upgrade dialog (connection limit)',
    as: 'anon',
    path: '/',
    act: async page => {
      // `limitListener` is TypeScript-private only; calling it is what a socket past the limit does
      await page.evaluate(() => { void (window as unknown as { tabbyBridge: { limitListener: () => unknown } }).tabbyBridge.limitListener() })
      await page.locator('dialog[open] .dlg-box').waitFor()
      await page.waitForTimeout(250)
    },
  },
  { name: 'admin-users', title: 'Admin: users', as: 'alice-gh', path: '/admin/users' },
  // dave signs up second, after the seeded alice
  { name: 'admin-user', title: 'Admin: user detail', as: 'alice-gh', path: '/admin/users/2' },
  { name: 'admin-roles', title: 'Admin: roles', as: 'alice-gh', path: '/admin/roles' },
  { name: 'admin-duplicates', title: 'Admin: duplicates', as: 'alice-gh', path: '/admin/duplicates' },
  { name: 'admin-gateways', title: 'Admin: gateways', as: 'alice-gh', path: '/admin/gateways' },
  { name: 'admin-versions', title: 'Admin: versions', as: 'alice-gh', path: '/admin/versions' },
  { name: 'admin-audit', title: 'Admin: audit', as: 'alice-gh', path: '/admin/audit' },
  { name: 'admin-refused', title: 'Admin, non-staff user (refused)', as: 'dave', path: '/admin' },
]

interface Tokens { ground: string, ink: string, font: string, mono: string }

/// One signed-in session per persona, reused by every scene and width.
async function sessions (browser: Browser, base: string): Promise<Map<string, BrowserContext>> {
  const out = new Map<string, BrowserContext>([['anon', await browser.newContext()]])
  for (const persona of ['dave', 'alice-gh']) {
    const context = await browser.newContext()
    await login(await context.newPage(), base, persona)
    out.set(persona, context)
  }
  return out
}

async function main (): Promise<void> {
  mkdirSync(SHOTS, { recursive: true })
  const server = await startServer()
  const BASE = server.base
  const browser = await chromium.launch()
  const problems: string[] = []
  let tokens: Tokens | null = null
  const contexts = await sessions(browser, BASE)

  for (const scene of SCENES) {
    for (const [label, width, height] of WIDTHS) {
      const state = await contexts.get(scene.as)?.storageState()
      const page = await (await browser.newContext({ viewport: { width, height }, ...(state ? { storageState: state } : {}) })).newPage()
      const errors: string[] = []
      page.on('console', m => {
        if (m.type() !== 'error') return
        if (scene.name === 'admin-refused' && m.text().includes('403')) return
        errors.push(m.text())
      })
      await page.goto(`${BASE}${scene.path}`)
      await page.waitForLoadState('networkidle')
      // Hydration finished once the bridge has the page's callbacks
      await page.waitForFunction(() => document.fonts.status === 'loaded')
      await page.waitForTimeout(400)
      await scene.act?.(page)
      if (!tokens) {
        tokens = await page.evaluate(() => {
          const body = getComputedStyle(document.body)
          const probe = document.createElement('span')
          probe.className = 'mono'
          document.body.append(probe)
          const mono = getComputedStyle(probe).fontFamily
          probe.remove()
          return { ground: body.backgroundColor, ink: body.color, font: body.fontFamily, mono }
        })
      }
      await page.screenshot({
        path: join(SHOTS, `${scene.name}-${label}.png`),
        // Sync tokens stay out of committed images
        mask: [page.locator('#dlg-sync-token'), page.locator('.adm-token')],
      })
      if (errors.length) problems.push(`${scene.name} @${label}: ${errors.join(' | ')}`)
      await page.context().close()
    }
  }
  await browser.close()
  server.stop()
  writeFileSync(join(OUT, 'index.html'), review(tokens, problems))
  console.log(`wrote ${SCENES.length * WIDTHS.length} shots and ${join(OUT, 'index.html')}`)
  if (problems.length) {
    console.error(problems.join('\n'))
    process.exitCode = 1
  }
}

const esc = (s: string): string => s.replace(/[&<>"]/g, c => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;' })[c] ?? c)

function review (tokens: Tokens | null, problems: string[]): string {
  const baselines = new Set(readdirSync(resolve(OUT, BASELINE)))
  const rows = SCENES.map(s => {
    const base = (['desktop', 'mobile'] as const)
      .map(kind => `${s.baseline ?? ''}-${kind}.png`)
      .filter(f => s.baseline && baselines.has(f))
      .map(f => `<figure><img src="${BASELINE}/${f}" loading="lazy"><figcaption>Angular ${f.includes('mobile') ? '390×844' : '1280×800'}</figcaption></figure>`)
      .join('')
    const shots = WIDTHS.map(([label]) =>
      `<figure><img src="shots/${s.name}-${label}.png" loading="lazy"><figcaption>Leptos ${label}px</figcaption></figure>`).join('')
    return `<section><h2>${esc(s.title)}</h2>${NOTES[s.name] ? `<p class="note">${esc(NOTES[s.name] ?? '')}</p>` : ''}` +
      `<div class="strip">${base || '<p class="none">No Angular baseline for this state.</p>'}</div><div class="strip">${shots}</div></section>`
  }).join('\n')
  const t = tokens ? Object.entries(tokens).map(([k, v]) => `<tr><td>${k}</td><td><code>${esc(v)}</code></td><td>${TOKEN_EXPECT[k as keyof Tokens]}</td></tr>`).join('') : ''
  return `<!DOCTYPE html>
<html lang="en"><head><meta charset="utf-8"><title>Look and feel: Leptos vs Angular</title>
<style>
body { background: #222; color: #ddd; font: 14px/1.5 system-ui, sans-serif; margin: 2rem; }
h1 { font-weight: 400; } h2 { font-weight: 400; margin: 2.5rem 0 .5rem; border-top: 1px solid #444; padding-top: 1rem; }
.strip { display: flex; gap: 1rem; overflow-x: auto; align-items: flex-start; margin: .5rem 0; }
figure { margin: 0; flex: none; } img { max-height: 420px; border: 1px solid #555; display: block; }
figcaption, .none { color: #999; font-size: 12px; } .note { color: #f0ad4e; max-width: 70rem; }
table { border-collapse: collapse; } td { padding: .2rem .8rem; border-bottom: 1px solid #444; } code { color: #f0ad4e; }
ul.diff li { margin: .25rem 0; max-width: 70rem; }
</style></head><body>
<h1>Look and feel: Leptos (real server) vs Angular baselines</h1>
<p>Regenerate with <code>bun run test:look</code> in <code>bridge/</code> after <code>bun run build</code>: it builds the site and starts the real server on SQLite with a real Tabby install and GitHub mocked. No pixel threshold (plan §4.1): the maintainer signs off. Sync tokens are masked.</p>
<h2>Token check</h2><table><tr><th>token</th><th>computed</th><th>expected</th></tr>${t}</table>
${problems.length ? `<h2>Console errors</h2><pre>${esc(problems.join('\n'))}</pre>` : '<p>No console errors, hydration warnings included.</p>'}
<h2>Obvious differences</h2><ul class="diff">${DIFFS.map(d => `<li>${esc(d)}</li>`).join('')}</ul>
${rows}
</body></html>
`
}

const TOKEN_EXPECT: Record<keyof Tokens, string> = {
  ground: 'rgb(12, 19, 27) (#0c131b)',
  ink: 'rgb(204, 204, 204) (#ccc)',
  font: 'Source Sans (3, was Pro)',
  mono: 'Source Code Pro',
}

const NOTES: Record<string, string> = {
  'upgrade-modal': 'New content (F13): the limit and the roles that would raise it, instead of the hard-coded $3/month pitch.',
  'admin-refused': 'Served with HTTP 403.',
}

const DIFFS = [
  'Baselines are 1280×800 and 390×844; Leptos shots are 1440×900, 900×700 and 390×844, so compare layout, not pixels.',
  'Tabby runs in the iframe in both; the Leptos shots run a newer Tabby build than the baselines.',
  'Not captured on the real server: "no versions" and "no providers", which need a differently configured server.',
  'Rail: same 64 px width, logo and icon sizes; icons are Font Awesome 6 shapes (slightly different gear and sign-in/out glyphs than FA 5). Staff users get an extra shield button above the config button.',
  'Settings: the sync token gains a Regenerate button beside Copy (B5); the token field is masked in both captures.',
  'Dialogs are native <dialog> with a fade/slide-in; the backdrop is a flat 50% black like Bootstrap\'s.',
  'Font: Source Sans 3 (the maintained successor of Source Sans Pro) - letterforms are nearly identical.',
  'The app.tabby.sh shutdown banner is gone (F14).',
]

await main()
