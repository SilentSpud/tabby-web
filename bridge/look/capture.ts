// Look-and-feel capture (plan §4.1): screenshots the Leptos UI over the dev server's fake backend at three widths
// and writes a review page beside the Angular baselines. No pixel threshold; a person signs off.
//
//   cargo leptos watch            # or serve; the dev server on 127.0.0.1:3000
//   bun run test:look             # from bridge/
import { chromium } from 'playwright'
import type { Page } from 'playwright'
import { mkdirSync, readdirSync, writeFileSync } from 'node:fs'
import { join, resolve } from 'node:path'

const BASE = process.env.LOOK_URL ?? 'http://127.0.0.1:3000'
const OUT = resolve(import.meta.dir, '../../crates/app/tests/look')
const SHOTS = join(OUT, 'shots')
const BASELINE = '../fixtures/baseline'

const WIDTHS: Array<[string, number, number]> = [['1440', 1440, 900], ['900', 900, 700], ['390', 390, 844]]

interface Scene {
  name: string
  title: string
  as: string            // dev login: 'anon' or a fake user id
  path: string
  versions?: boolean
  providers?: number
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
  { name: 'app', title: '/ logged in', as: '4', path: '/', baseline: 'app' },
  { name: 'app-no-versions', title: '/ logged in, no versions', as: '4', path: '/', versions: false },
  { name: 'login-3', title: '/login, 3 providers', as: 'anon', path: '/login', baseline: 'login' },
  { name: 'login-0', title: '/login, no providers', as: 'anon', path: '/login', providers: 0 },
  { name: 'config-modal', title: 'Config dialog', as: '4', path: '/', act: open('Manage configs'), baseline: 'config-modal' },
  {
    name: 'version-menu',
    title: 'Version menu',
    as: '4',
    path: '/',
    act: async page => {
      await open('Manage configs')(page)
      await page.locator('.menu-toggle').click()
      await page.waitForTimeout(150)
    },
  },
  { name: 'settings-modal', title: 'Settings dialog', as: '4', path: '/', act: open('Settings'), baseline: 'settings-modal' },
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
  { name: 'admin-users', title: 'Admin: users', as: '1', path: '/admin/users' },
  { name: 'admin-user', title: 'Admin: user detail', as: '1', path: '/admin/users/4' },
  { name: 'admin-roles', title: 'Admin: roles', as: '1', path: '/admin/roles' },
  { name: 'admin-duplicates', title: 'Admin: duplicates', as: '1', path: '/admin/duplicates' },
  { name: 'admin-gateways', title: 'Admin: gateways', as: '1', path: '/admin/gateways' },
  { name: 'admin-versions', title: 'Admin: versions', as: '1', path: '/admin/versions' },
  { name: 'admin-audit', title: 'Admin: audit', as: '1', path: '/admin/audit' },
  { name: 'admin-refused', title: 'Admin, non-staff user (refused)', as: '4', path: '/admin' },
]

interface Tokens { ground: string, ink: string, font: string, mono: string }

async function main (): Promise<void> {
  mkdirSync(SHOTS, { recursive: true })
  const browser = await chromium.launch()
  const problems: string[] = []
  let tokens: Tokens | null = null

  for (const scene of SCENES) {
    for (const [label, width, height] of WIDTHS) {
      const page = await browser.newPage({ viewport: { width, height } })
      const errors: string[] = []
      page.on('console', m => {
        // The fake has no Tabby dist, so the terminal's own loads 404 by design
        if (m.type() !== 'error' || /app-dist|404|Tabby failed to start/.test(m.text())) return
        if (scene.name === 'admin-refused' && m.text().includes('403')) return
        errors.push(m.text())
      })
      await page.goto(`${BASE}/_dev/scenario?versions=${scene.versions === false ? 0 : 1}&providers=${scene.providers ?? 3}`)
      await page.goto(`${BASE}/_dev/as/${scene.as}?next=${encodeURIComponent(scene.path)}`)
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
        // The sync token is a secret even in the fake: keep it out of committed images
        mask: [page.locator('#dlg-sync-token'), page.locator('.adm-token')],
      })
      if (errors.length) problems.push(`${scene.name} @${label}: ${errors.join(' | ')}`)
      await page.close()
    }
  }
  await browser.close()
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
<h1>Look and feel: Leptos (fake backend) vs Angular baselines</h1>
<p>Regenerate with <code>bun run test:look</code> in <code>bridge/</code> against <code>cargo leptos watch</code>. No pixel threshold (plan §4.1): the maintainer signs off. Sync tokens are masked.</p>
<h2>Token check</h2><table><tr><th>token</th><th>computed</th><th>expected</th></tr>${t}</table>
${problems.length ? `<h2>Console errors</h2><pre>${esc(problems.join('\n'))}</pre>` : '<p>No console errors (hydration warnings included) apart from the missing Tabby dist.</p>'}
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
  'app-anonymous': 'The terminal area is empty: the fake backend has no Tabby distribution, so only the loader runs.',
  app: 'Same as above; the baseline shows Tabby itself running in the iframe.',
  'upgrade-modal': 'New content (F13): the limit and the roles that would raise it, instead of the hard-coded $3/month pitch.',
  'admin-refused': 'Served with HTTP 403.',
}

const DIFFS = [
  'Baselines are 1280×800 and 390×844; Leptos shots are 1440×900, 900×700 and 390×844, so compare layout, not pixels.',
  'The terminal iframe is blank in every Leptos shot (no Tabby dist in the fake); in the baselines Tabby is running.',
  'Rail: same 64 px width, logo and icon sizes; icons are Font Awesome 6 shapes (slightly different gear and sign-in/out glyphs than FA 5). Staff users get an extra shield button above the config button.',
  'Settings: the sync token gains a Regenerate button beside Copy (B5); the token field is masked in both captures.',
  'Dialogs are native <dialog> with a fade/slide-in; the backdrop is a flat 50% black like Bootstrap\'s.',
  'Font: Source Sans 3 (the maintained successor of Source Sans Pro) - letterforms are nearly identical.',
  'The app.tabby.sh shutdown banner is gone (F14).',
]

await main()
