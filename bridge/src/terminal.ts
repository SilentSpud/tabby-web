// Runs inside the /terminal iframe: waits for the page's connector, then loads and boots Tabby from the dist.
import { CONNECTOR_READY, REQUEST_CONNECTOR } from './protocol'
import type { TabbyConnector } from './protocol'

interface TabbyGlobal {
  loadPlugins: (urls: string[], progress: (current: number, total: number) => void) => Promise<unknown[]>
  bootstrap: (options: Record<string, unknown>) => Promise<unknown>
}

type LoaderWindow = Window & Record<string, unknown>

export async function waitForConnector (win: LoaderWindow): Promise<TabbyConnector> {
  await new Promise<void>(resolve => {
    const listener = (event: MessageEvent): void => {
      if (event.data === CONNECTOR_READY) {
        win.removeEventListener('message', listener)
        resolve()
      }
    }
    win.addEventListener('message', listener)
    win.parent.postMessage(REQUEST_CONNECTOR, '*')
  })
  return win['__connector__'] as TabbyConnector
}

// The dist bundles are CommonJS-shaped and expect `module`/`exports` globals while they evaluate.
async function webRequire (win: LoaderWindow, url: string): Promise<unknown> {
  const script = win.document.createElement('script')
  const module = { exports: {} }
  win['module'] = module
  win['exports'] = module.exports
  await new Promise<void>((resolve, reject) => {
    script.onload = () => { resolve() }
    script.onerror = () => { reject(new Error(`Failed to load ${url}`)) }
    script.src = url
    win.document.head.appendChild(script)
  })
  return module.exports
}

async function prefetch (url: string): Promise<void> {
  await (await fetch(url)).text()
}

export async function start (win: LoaderWindow): Promise<void> {
  // Tabby's Node-flavoured code reads `__filename`.
  win['__filename'] = ''

  const connector = await waitForConnector(win)
  const baseUrl = `${connector.getDistURL()}/${connector.getAppVersion()}`
  const coreURLs = [
    `${baseUrl}/tabby-web-container/dist/preload.js`,
    `${baseUrl}/tabby-web-container/dist/bundle.js`,
  ]

  // Fetch both in parallel, then evaluate in order from the HTTP cache.
  await Promise.all(coreURLs.map(prefetch))
  for (const url of coreURLs) {
    await webRequire(win, url)
  }

  const root = win.document.querySelector<HTMLElement>('app-root')
  if (root) {
    root.style.display = 'flex'
  }

  const tabby = win['Tabby'] as TabbyGlobal
  const bar = win.document.querySelector<HTMLElement>('.progress .bar')
  const pluginModules = await tabby.loadPlugins(
    connector.getPluginsToLoad().map(x => `${baseUrl}/${x}`),
    (current, total) => {
      if (bar) {
        bar.style.width = `${100 * current / total}%`
      }
    },
  )

  await tabby.bootstrap({
    packageModules: pluginModules,
    bootstrapData: {
      // Passed unawaited, as the Angular loader did: Tabby awaits it itself.
      config: connector.loadConfig(),
      executable: 'web',
      isFirstWindow: true,
      windowID: 1,
      installedPlugins: [],
      userPluginsPath: '/',
    },
    debugMode: false,
    connector,
  })
}

if (typeof window !== 'undefined' && typeof document !== 'undefined') {
  const spinner = document.body.querySelector('.pre-bootstrap-spinner')
  start(window as unknown as LoaderWindow).catch((err: unknown) => {
    console.error('Tabby failed to start', err)
  }).finally(() => {
    spinner?.remove()
  })
}
