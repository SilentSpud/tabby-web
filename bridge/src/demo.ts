// The /demo page: boots upstream's newest Tabby from api.tabby.sh with a fixed config and no network access.
import { Emitter } from './emitter'
import { CONNECTOR_READY, REQUEST_CONNECTOR } from './protocol'
import type { TabbyConnector, TabbySocket } from './protocol'
import { sortNewestFirst } from './semver'

// Upstream's hosted demo; left pointing there on purpose (plan §4.4).
export const DEMO_API = 'https://api.tabby.sh'

export const DEMO_PLUGINS = [
  'tabby-core',
  'tabby-settings',
  'tabby-terminal',
  'tabby-community-color-schemes',
  'tabby-ssh',
  'tabby-telnet',
  'tabby-web',
  'tabby-web-demo',
]

// Kept byte-for-byte from the Angular demo.
const DEMO_CONFIG = `{
            recoverTabs: false,
            web: {
                preventAccidentalTabClosure: false,
            },
            terminal: {
              fontSize: 11,
            },
        }`

export class DemoSocket implements TabbySocket {
  readonly connect$ = new Emitter<void>()
  readonly data$ = new Emitter<Uint8Array>()
  readonly error$ = new Emitter<Error>()
  readonly close$ = new Emitter<void>()

  async connect (): Promise<void> {
    this.error$.next(new Error('This web demo can\'t actually access Internet, but feel free to download the release and try it out!'))
  }

  write (): void { }

  close (): void { }
}

export class DemoConnector implements TabbyConnector {
  constructor (
    target: Record<string, unknown>,
    private readonly version: string,
  ) {
    target['tabbyWebDemoDataPath'] = `${this.getDistURL()}/${version}/tabby-web-demo/data`
  }

  async loadConfig (): Promise<string> {
    return DEMO_CONFIG
  }

  async saveConfig (): Promise<void> { }

  getAppVersion (): string {
    return this.version
  }

  getDistURL (): string {
    return `${DEMO_API}/app-dist`
  }

  getPluginsToLoad (): string[] {
    return [...DEMO_PLUGINS]
  }

  createSocket (): TabbySocket {
    return new DemoSocket()
  }
}

async function startDemo (): Promise<void> {
  let version: string | null = null
  let iframe: HTMLIFrameElement | null = null

  window.addEventListener('message', event => {
    const target = iframe?.contentWindow as (Window & Record<string, unknown>) | null | undefined
    if (event.data !== REQUEST_CONNECTOR || !target || version === null || event.source !== target) {
      return
    }
    target['__connector__'] = new DemoConnector(target, version)
    target.postMessage(CONNECTOR_READY, '*')
  })

  if (document.readyState === 'loading') {
    await new Promise(resolve => { document.addEventListener('DOMContentLoaded', resolve, { once: true }) })
  }
  iframe = document.querySelector('iframe')
  const versions = await (await fetch(`${DEMO_API}/api/1/versions`)).json() as { version: string }[]
  version = sortNewestFirst(versions)[0]?.version ?? null
  if (iframe && version !== null) {
    iframe.src = '/terminal'
  }
}

if (typeof window !== 'undefined' && typeof document !== 'undefined') {
  startDemo().catch((err: unknown) => {
    console.error('The demo failed to start', err)
  })
}
