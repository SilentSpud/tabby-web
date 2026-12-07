// The real server for end-to-end runs: `cargo leptos build --split` (`--release` with E2E_RELEASE=1), `tabby
// add-version` into a cached app-dist, then `crates/server/tests/e2e_serve.rs` on a fresh SQLite file with GitHub
// mocked. Needs `bun run build` first for /bridge.
import { spawn, spawnSync } from 'node:child_process'
import type { ChildProcess } from 'node:child_process'
import { existsSync, mkdirSync, mkdtempSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join, resolve } from 'node:path'
import type { Page } from 'playwright'

export const ROOT = resolve(import.meta.dir, '../..')
// The Dockerfile's BUNDLED_TABBY: later nightlies don't boot in tabby-web-container
export const VERSION = process.env.E2E_TABBY_VERSION ?? '1.0.187-nightly.1'
// Same value as ALICE_TOKEN in e2e_serve.rs
export const ALICE_TOKEN = 'e2e0'.repeat(32)

const RELEASE = process.env.E2E_RELEASE === '1'
// cargo-leptos builds dev sites with `--cfg erase_components`, which changes the SSR markup; the test binary must
// match the WASM or hydration panics. Same flags as its dev server build, so the two share compiled deps.
const RUSTFLAGS = RELEASE ? undefined : '--cfg erase_components'

const slash = (p: string): string => p.replace(/\\/g, '/')

export interface Server { base: string, stop: () => void }

function env (dir: string, port: number): NodeJS.ProcessEnv {
  const dist = join(ROOT, 'target/e2e/app-dist')
  mkdirSync(dist, { recursive: true })
  return {
    ...process.env,
    // Django form, as in .env; the server adds mode=rwc
    DATABASE_URL: `sqlite:///${slash(dir)}/tabby.db`,
    SECRET_KEY: 'e2e-not-secret',
    APP_DIST_STORAGE: `file://${slash(dist)}`,
    SOCIAL_AUTH_GITHUB_KEY: 'gh-client',
    SOCIAL_AUTH_GITHUB_SECRET: 'gh-secret',
    PORT: String(port),
    LEPTOS_OUTPUT_NAME: 'tabby-web',
    LEPTOS_SITE_ROOT: join(ROOT, 'target/site'),
    LEPTOS_ENV: 'PROD',
    RUST_LOG: process.env.RUST_LOG ?? 'warn',
    ...(RUSTFLAGS ? { RUSTFLAGS } : {}),
  }
}

export async function startServer (port = Number(process.env.E2E_PORT ?? 9876)): Promise<Server> {
  if (!existsSync(join(ROOT, 'public/bridge'))) throw new Error('run `bun run build` first')
  const dir = mkdtempSync(join(tmpdir(), 'tabby-e2e-'))
  const vars = env(dir, port)
  // Built here so the site and the test binary always come from the same mode
  const site = spawnSync('cargo', ['leptos', 'build', '--split', ...(RELEASE ? ['--release'] : [])], { cwd: ROOT, env: { ...process.env }, stdio: 'inherit' })
  if (site.status !== 0) throw new Error('cargo leptos build failed')
  // A real install, once: later runs reuse target/e2e/app-dist
  if (!existsSync(join(ROOT, 'target/e2e/app-dist', VERSION))) {
    const add = spawnSync('cargo', ['run', '-q', '-p', 'tabby-server', '--bin', 'tabby', '--', 'add-version', VERSION], { cwd: ROOT, env: vars, stdio: 'inherit' })
    if (add.status !== 0) throw new Error(`tabby add-version ${VERSION} failed`)
  }
  // Run the test binary itself: killing `cargo test` on Windows would leave it holding the port
  const build = spawnSync('cargo', ['test', '-q', '-p', 'tabby-server', '--test', 'e2e_serve', '--no-run', '--message-format=json'], { cwd: ROOT, env: vars, encoding: 'utf8', maxBuffer: 1 << 28 })
  const exe = build.stdout.split(/\r?\n/).map(l => { try { return JSON.parse(l) } catch { return null } })
    .find(m => m?.reason === 'compiler-artifact' && m.target?.name === 'e2e_serve')?.executable as string | undefined
  if (!exe) throw new Error(`building e2e_serve failed: ${build.stderr}`)
  const child: ChildProcess = spawn(exe, ['--ignored', '--nocapture', 'serve_for_playwright'], { cwd: join(ROOT, 'crates/server'), env: vars, stdio: ['ignore', 'pipe', 'inherit'] })
  await new Promise<void>((ready, fail) => {
    let out = ''
    child.stdout?.on('data', (chunk: Buffer) => {
      out += chunk.toString()
      if (out.includes('e2e server listening')) ready()
    })
    child.on('exit', code => { fail(new Error(`e2e server exited with ${code}: ${out}`)) })
  })
  return { base: `http://127.0.0.1:${port}`, stop: () => { child.kill() } }
}

const begin = (url: URL): boolean => url.pathname.startsWith('/api/1/auth/social/login/')

// Signs in through the real login flow. The browser never reaches GitHub: the server's redirect to its authorize
// page is swapped for the callback with `persona` as the code (Playwright doesn't route a redirect's target).
export async function login (page: Page, base: string, persona: string): Promise<void> {
  await page.route(begin, async route => {
    // Hops on our own origin (the trailing-slash redirect) are followed here, since the browser's wouldn't be routed
    let res = await route.fetch({ maxRedirects: 0 })
    let to = new URL(res.headers().location ?? '', base)
    while (to.origin === base) {
      res = await route.fetch({ url: to.toString(), maxRedirects: 0 })
      to = new URL(res.headers().location ?? '', base)
    }
    const back = new URL(to.searchParams.get('redirect_uri') ?? '')
    back.searchParams.set('code', persona)
    back.searchParams.set('state', to.searchParams.get('state') ?? '')
    await route.fulfill({ response: res, headers: { ...res.headers(), location: back.toString() } })
  })
  await page.goto(`${base}/login`)
  await page.getByText('GitHub').click()
  await page.waitForURL(`${base}/`)
  await page.unroute(begin)
}
