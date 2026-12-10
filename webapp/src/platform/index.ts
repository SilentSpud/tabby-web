/**
 * Tabby Web: the platform plugin for running the app in a plain browser,
 * inside the tabby-web server's page, which provides a `WebConnector`
 * (config storage, app version, proxied TCP sockets).
 */
import {
    Backend, ConfigProvider, DockingService, HostAppService, HostWindowService, Injectable, LogService, PlatformService,
    UpdaterService, corePlugin, definePlugin,
} from 'tabby-core'
import type { PluginDefinition, Screen } from 'tabby-core'

import { WebPlatformService } from './platform'
import { ConsoleLogService } from './services/log.service'
import { NullUpdaterService } from './services/updater.service'
import { WebHostWindow } from './services/hostWindow.service'
import { WebHostApp } from './services/hostApp.service'
import { WebConfigProvider } from './config'
import { WebBackend } from './backend'
import { WEB_CONNECTOR, type WebConnector } from './connector'
import { installWebSSH } from './ssh'

export { WebBackend, WebPlatformService, WebHostApp, WebHostWindow, ConsoleLogService, NullUpdaterService, WebConfigProvider }
export { HTMLFileDownload } from './platform'
export { detectConfigPlatform } from './services/hostApp.service'
export { MessageBoxModal } from './components/messageBoxModal.component'
export { ContextMenu, showContextMenu, closeContextMenu } from './components/contextMenu.component'
export * from './connector'
export { createSSHIPC, gatewaySockets, installWebSSH } from './ssh'
export type { OpenSocket, SSHIPC, SSHSocket } from './ssh'

/** A browser tab has no screens to dock to */
@Injectable()
export class WebDockingService extends DockingService {
    dock (): void { }

    getScreens (): Screen[] {
        return []
    }
}

export interface WebPlatform {
    plugin: PluginDefinition
    /** The same instance the plugin provides as `Backend`; the boot sequence reads the config through it */
    backend: WebBackend
}

/**
 * The platform plugin for a connector. Call once per page.
 *
 * ```ts
 * const { plugin, backend } = createWebPlatform(await resolveWebConnector())
 * ```
 */
export function createWebPlatform (connector: WebConnector): WebPlatform {
    const backend = new WebBackend(connector)
    installWebSSH(connector)
    const plugin = definePlugin({
        id: 'tabby-web-platform',
        imports: [corePlugin],
        providers: [
            { provide: WEB_CONNECTOR, useValue: connector },
            { provide: Backend, useValue: backend },
            { provide: PlatformService, useClass: WebPlatformService },
            { provide: LogService, useClass: ConsoleLogService },
            { provide: UpdaterService, useClass: NullUpdaterService },
            { provide: HostWindowService, useClass: WebHostWindow },
            { provide: HostAppService, useClass: WebHostApp },
            { provide: DockingService, useClass: WebDockingService },
            { provide: ConfigProvider, useClass: WebConfigProvider, multi: true },
        ],
        bootstrap (injector) {
            // bootstrap hooks run in plugin order; let the later ones finish first
            queueMicrotask(() => connector.onAppStarted?.(injector))
        },
    })
    return { plugin, backend }
}
