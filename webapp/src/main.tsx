// The app inside the server's terminal iframe: the desktop frontend's boot sequence and built-in plugins
// on the web platform (./platform), which gets config storage and gateway sockets from the page's bridge.
import 'source-sans-pro/source-sans-pro.css'
import 'source-code-pro/source-code-pro.css'
import '@fortawesome/fontawesome-free/css/solid.css'
import '@fortawesome/fontawesome-free/css/brands.css'
import '@fortawesome/fontawesome-free/css/regular.css'
import '@fortawesome/fontawesome-free/css/fontawesome.css'
import '@xterm/xterm/css/xterm.css'
import '@tabby/frontend/styles/index.scss'
import themeCss from '../tabby/tabby-core/src/theme.new.scss?inline'

import * as solidJs from 'solid-js'
import * as solidWeb from '@solidjs/web'
import * as rxjs from 'rxjs'
import * as rxjsOperators from 'rxjs/operators'
import * as tabbyCore from 'tabby-core'
import * as tabbyTerminal from 'tabby-terminal'
import * as tabbyLocal from 'tabby-local'
import * as tabbySettings from 'tabby-settings'
import * as tabbySsh from 'tabby-ssh'
import { version as solidVersion } from 'solid-js/package.json'

import { AppShell } from 'tabby-core'
import { boot } from '@tabby/frontend/boot/boot'
import { registerSharedModule } from '@tabby/frontend/boot/importMap'
import { builtinPlugins } from '@tabby/frontend/builtins'
import { DevShell } from '@tabby/frontend/DevShell'
import * as web from './platform'

registerSharedModule('solid-js', solidJs)
registerSharedModule('@solidjs/web', solidWeb)
registerSharedModule('rxjs', rxjs)
registerSharedModule('rxjs/operators', rxjsOperators)
registerSharedModule('tabby-core', tabbyCore)
registerSharedModule('tabby-terminal', tabbyTerminal)
registerSharedModule('tabby-local', tabbyLocal)
registerSharedModule('tabby-settings', tabbySettings)
registerSharedModule('tabby-ssh', tabbySsh)
registerSharedModule('tabby-web', web)

/** Shown until ThemesService takes this `<style>` element over */
function applyDefaultTheme () {
    let style = document.getElementById('theme-css')
    if (!style) {
        style = document.createElement('style')
        style.id = 'theme-css'
        document.head.append(style)
    }
    style.textContent = themeCss
}

function setProgress (current: number, total: number) {
    const bar = document.querySelector<HTMLElement>('.preload-logo .progress .bar')
    if (bar) {
        bar.style.width = `${100 * current / Math.max(total, 1)}%`
    }
}

async function main () {
    location.hash = ''
    applyDefaultTheme()
    const root = document.querySelector<HTMLElement>('app-root')!
    const connector = await web.resolveWebConnector()
    const { plugin, backend } = web.createWebPlatform(connector)
    const result = await boot({
        backend,
        builtins: builtinPlugins(plugin),
        hostVersions: { 'solid-js': solidVersion, '@solidjs/web': solidVersion },
        onProgress: setProgress,
        mount: injector => {
            root.querySelector('.preload-logo')?.remove()
            return solidWeb.render(() => <AppShell injector={injector} fallback={DevShell} />, root)
        },
    })
    console.log('Started with plugins:', result.plugins.map(x => x.id), result.safeMode ? '(safe mode)' : '')
    for (const failure of result.failures) {
        console.warn(`Plugin ${failure.plugin.packageName} was not loaded:`, failure.error)
    }
}

main().catch(error => {
    console.error('Bootstrap failed:', error)
    document.querySelector<HTMLElement>('.preload-logo .progress .bar')?.classList.add('failed')
    const message = document.createElement('pre')
    message.className = 'boot-error'
    message.textContent = `${error}\n${error?.stack ?? ''}`
    document.querySelector('.preload-logo > div')?.append(message)
})
