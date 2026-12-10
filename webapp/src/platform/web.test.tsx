import { afterEach, describe, expect, it, vi } from 'vitest'
import { Subject, lastValueFrom } from 'rxjs'
import {
    Backend, ConfigService, HostAppService, ModalHost, Platform, PlatformService, bootstrapPlugins, corePlugin,
} from 'tabby-core'
import { mount, settle, keydown } from '../../tabby/tabby-core/src/ui/test-utils'
import {
    WebBackend, WebPlatformService, createWebPlatform, detectConfigPlatform, resolveWebConnector, showContextMenu,
    type WebConnector, type WebConnectorSocket,
} from './index'

function fakeConnector (config = 'enableWelcomeTab: false\n'): WebConnector & { saved: string[] } {
    const saved: string[] = []
    return {
        saved,
        loadConfig: async () => config,
        saveConfig: async (content: string) => {
            saved.push(content)
        },
        getAppVersion: () => '1.2.3-web',
    }
}

function fakeSocket () {
    const socket = {
        connect$: new Subject<void>(),
        data$: new Subject<Uint8Array>(),
        error$: new Subject<any>(),
        close$: new Subject<void>(),
        written: [] as Uint8Array[],
        closed: false,
        connectedTo: null as null|{ host: string, port: number },
        async connect (options: { host: string, port: number }) {
            this.connectedTo = options
        },
        write (data: Uint8Array) {
            this.written.push(data)
        },
        close () {
            this.closed = true
        },
    }
    return socket satisfies WebConnectorSocket
}

afterEach(() => {
    document.body.innerHTML = ''
    delete (window as any).__connector__
})

describe('resolveWebConnector', () => {
    it('returns a connector the page already set', async () => {
        const connector = fakeConnector()
        ;(window as any).__connector__ = connector
        expect(await resolveWebConnector()).toBe(connector)
    })

    it('asks the parent page and waits for connector-ready', async () => {
        const connector = fakeConnector()
        const listeners: ((e: MessageEvent) => void)[] = []
        const parent = {
            postMessage: vi.fn((message: string) => {
                expect(message).toBe('request-connector')
                setTimeout(() => {
                    fakeWindow.__connector__ = connector
                    listeners.forEach(l => l(new MessageEvent('message', { data: 'connector-ready' })))
                }, 5)
            }),
        }
        const fakeWindow: any = {
            parent,
            addEventListener: (_: string, l: any) => listeners.push(l),
            removeEventListener: vi.fn(),
        }
        expect(await resolveWebConnector({ window: fakeWindow })).toBe(connector)
        expect(parent.postMessage).toHaveBeenCalledOnce()
    })

    it('talks to a page on another origin through the port it sends', async () => {
        const listeners: ((e: any) => void)[] = []
        // The page's end: answers like bridge/src/remote.ts
        const received: any[] = []
        const port: any = {
            onmessage: null,
            postMessage (message: any) {
                received.push(message)
                const reply = (data: any) => queueMicrotask(() => port.onmessage?.({ data }))
                if (message.call === 'loadConfig') {
                    reply({ id: message.id, result: 'from the page' })
                } else if (message.call === 'connect') {
                    reply({ id: message.id })
                    reply({ socket: message.socket, event: 'connect' })
                    reply({ socket: message.socket, event: 'data', data: new Uint8Array([7]) })
                    reply({ socket: message.socket, event: 'close' })
                }
            },
        }
        const parent = {
            postMessage: vi.fn(() => {
                setTimeout(() => {
                    listeners.forEach(l => l({ data: 'connector-ready', ports: [port], source: parent }))
                    port.onmessage?.({ data: { _: 'hello', version: '9.9.9' } })
                }, 5)
            }),
        }
        const fakeWindow: any = { parent, addEventListener: (_: string, l: any) => listeners.push(l), removeEventListener: vi.fn() }
        const connector = await resolveWebConnector({ window: fakeWindow })
        expect(fakeWindow.__connector__).toBe(connector)
        expect(connector.getAppVersion()).toBe('9.9.9')
        expect(await connector.loadConfig()).toBe('from the page')
        const socket = connector.createSocket!()
        const events: string[] = []
        socket.connect$.subscribe(() => events.push('connect'))
        socket.data$.subscribe(d => events.push(`data ${[...d]}`))
        socket.close$.subscribe(() => events.push('close'))
        await socket.connect({ host: 'example.com', port: 22 })
        socket.write(new Uint8Array([1]))
        await new Promise(r => setTimeout(r, 5))
        expect(events).toEqual(['connect', 'data 7', 'close'])
        expect(received.map(m => m.call)).toEqual(['loadConfig', 'createSocket', 'connect', 'write'])
    })

    it('rejects when no connector arrives', async () => {
        await expect(resolveWebConnector({ timeout: 20 })).rejects.toThrow(/connector/)
    })
})

describe('WebBackend', () => {
    it('reads and writes the config through the connector', async () => {
        const connector = fakeConnector('a: 1\n')
        const backend = new WebBackend(connector)
        expect(await backend.config.read()).toBe('a: 1\n')
        await backend.config.write('a: 2\n')
        expect(connector.saved).toEqual(['a: 2\n'])
        expect((await backend.system.appInfo()).version).toBe('1.2.3-web')
        await expect(backend.streams.openPty({} as any)).rejects.toThrow(/not supported|Local terminals/i)
    })

    it('opens TCP connections through connector sockets', async () => {
        const socket = fakeSocket()
        const backend = new WebBackend({ ...fakeConnector(), createSocket: () => socket })
        const connecting = backend.streams.openTcp({ host: 'example.org', port: 23 })
        expect(socket.connectedTo).toEqual({ host: 'example.org', port: 23 })
        socket.connect$.next()
        const stream = await connecting
        const output: string[] = []
        const events: string[] = []
        stream.output$.subscribe(data => output.push(new TextDecoder().decode(data)))
        stream.events$.subscribe(e => events.push(e.event))
        socket.data$.next(new TextEncoder().encode('hello'))
        await stream.write(new TextEncoder().encode('hi'))
        expect(output).toEqual(['hello'])
        expect(new TextDecoder().decode(socket.written[0])).toBe('hi')
        await stream.close()
        expect(socket.closed).toBe(true)
        expect(events).toEqual(['closed'])
    })

    it('rejects a connection when the socket errors', async () => {
        const socket = fakeSocket()
        const backend = new WebBackend({ ...fakeConnector(), createSocket: () => socket })
        const connecting = backend.streams.openTcp({ host: 'example.org', port: 23 })
        socket.error$.next(new Error('refused'))
        await expect(connecting).rejects.toThrow('refused')
    })

    it('ends the stream when the gateway closes the socket', async () => {
        const socket = fakeSocket()
        const backend = new WebBackend({ ...fakeConnector(), createSocket: () => socket })
        const connecting = backend.streams.openTcp({ host: 'example.org', port: 23 })
        socket.connect$.next()
        const stream = await connecting
        const events: string[] = []
        stream.events$.subscribe(e => events.push(e.event))
        socket.close$.next()
        expect(events).toEqual(['closed'])
    })
})

describe('detectConfigPlatform', () => {
    it('maps user agents to config platforms', () => {
        expect(detectConfigPlatform('Mozilla/5.0 (Windows NT 10.0; Win64; x64)')).toBe(Platform.Windows)
        expect(detectConfigPlatform('Mozilla/5.0 (Macintosh; Intel Mac OS X 14_0)')).toBe(Platform.macOS)
        expect(detectConfigPlatform('Mozilla/5.0 (X11; Linux x86_64)')).toBe(Platform.Linux)
    })
})

describe('web platform plugin', () => {
    async function bootWeb (connector = fakeConnector()) {
        const { plugin, backend } = createWebPlatform(connector)
        const { injector } = await bootstrapPlugins([corePlugin, plugin], {
            providers: [{ provide: 'BOOTSTRAP_DATA', useValue: {
                config: {}, executable: 'web', isMainWindow: true, windowID: 1, installedPlugins: [], userPluginsPath: '',
            } }],
        })
        return { injector, backend, connector }
    }

    it('boots core with the connector as config storage', async () => {
        const connector = fakeConnector('enableWelcomeTab: false\nappearance:\n  tabsLocation: bottom\n')
        const { injector, backend } = await bootWeb(connector)
        expect(injector.get(Backend)).toBe(backend)
        expect(injector.get(PlatformService)).toBeInstanceOf(WebPlatformService)
        expect(injector.get(HostAppService).platform).toBe(Platform.Web)
        const config = injector.get(ConfigService)
        await lastValueFrom(config.ready$)
        expect(config.store.appearance.tabsLocation).toBe('bottom')
        expect(config.store.web.preventAccidentalTabClosure).toBe(false)
        config.store.appearance.tabsLocation = 'left'
        await config.save()
        expect(connector.saved.at(-1)).toContain('tabsLocation: left')
        injector.destroy()
    })

    it('opens only web, mail and ftp links', async () => {
        const { injector } = await bootWeb()
        const platform = injector.get(PlatformService)
        const open = vi.spyOn(window, 'open').mockReturnValue(null)
        vi.spyOn(console, 'warn').mockImplementation(() => {})
        for (const url of ['javascript:1/%0Aalert%281%29', 'JavaScript:alert(1)', ' javascript:alert(1)', 'data:text/html,x', 'vbscript:x', 'file:///etc/passwd']) {
            await platform.openExternal(url)
        }
        expect(open).not.toHaveBeenCalled()
        await platform.openExternal('https://example.org/a?b=1')
        await platform.openExternal('mailto:a@example.org')
        await platform.openExternal('ftp://example.org/f')
        expect(open.mock.calls.map(c => c[0])).toEqual(['https://example.org/a?b=1', 'mailto:a@example.org', 'ftp://example.org/f'])
        vi.restoreAllMocks()
        injector.destroy()
    })

    it('shows message boxes as modals and returns the pressed button', async () => {
        const { injector } = await bootWeb()
        const { container, dispose } = mount(() => <ModalHost />, [], injector)
        const platform = injector.get(PlatformService)

        const first = platform.showMessageBox({ type: 'warning', message: 'Close?', detail: 'Really', buttons: ['Close', 'Keep'], defaultId: 0, cancelId: 1 })
        await settle(10)
        const dialog = document.querySelector('.modal-body')!
        expect(dialog.textContent).toContain('Close?')
        expect(dialog.textContent).toContain('Really')
        const buttons = [...document.querySelectorAll<HTMLButtonElement>('.modal-footer .btn')]
        expect(buttons.map(b => b.textContent)).toEqual(['Close', 'Keep'])
        expect(buttons[0].classList.contains('btn-primary')).toBe(true)
        buttons[1].click()
        expect(await first).toEqual({ response: 1 })

        const second = platform.showMessageBox({ type: 'warning', message: 'Again', buttons: ['A', 'B', 'C'], defaultId: 2 })
        await settle(10)
        keydown(document.activeElement ?? document.body, 'Enter')
        expect(await second).toEqual({ response: 2 })

        const third = platform.showMessageBox({ type: 'warning', message: 'Esc', buttons: ['A', 'B'], cancelId: 0 })
        await settle(10)
        keydown(document.activeElement ?? document.body, 'Escape')
        expect(await third).toEqual({ response: 0 })

        dispose()
        container.remove()
    })
})

describe('context menu', () => {
    it('renders items, separators, checks and submenus, and runs the clicked item', async () => {
        const clicked: string[] = []
        showContextMenu([
            { label: 'Copy', click: () => clicked.push('copy') },
            { type: 'separator' },
            { label: 'Disabled', enabled: false, click: () => clicked.push('disabled') },
            { label: 'Wrap', type: 'checkbox', checked: true, click: () => clicked.push('wrap') },
            { label: 'More', submenu: [{ label: 'Nested', click: () => clicked.push('nested') }] },
        ], { x: 10, y: 20 })
        await settle()
        const menu = document.querySelector<HTMLElement>('.context-menu.show')!
        expect(menu.style.left).toBe('10px')
        expect(menu.querySelectorAll('.dropdown-divider')).toHaveLength(1)
        const items = [...menu.querySelectorAll<HTMLButtonElement>('.dropdown-item')]
        expect(items.map(x => x.textContent?.trim())).toEqual(['Copy', 'Disabled', 'Wrap', 'More', 'Nested'])
        expect(items[1].disabled).toBe(true)
        expect(items[2].querySelector('.fa-check')).not.toBeNull()

        items[3].dispatchEvent(new MouseEvent('mouseenter'))
        items[3].parentElement!.dispatchEvent(new MouseEvent('mouseenter'))
        expect(items[4].closest('.dropdown-menu')!.classList.contains('show')).toBe(true)
        items[4].click()
        await settle()
        expect(clicked).toEqual(['nested'])
        expect(document.querySelector('.context-menu')).toBeNull()
    })

    it('closes on Escape and on clicks outside, and replaces an open menu', async () => {
        showContextMenu([{ label: 'One' }])
        await settle()
        showContextMenu([{ label: 'Two' }])
        await settle()
        expect(document.querySelectorAll('.context-menu.show')).toHaveLength(1)
        expect(document.querySelector('.context-menu')!.textContent).toContain('Two')

        keydown(document.body, 'Escape')
        await settle()
        expect(document.querySelector('.context-menu')).toBeNull()

        showContextMenu([{ label: 'Three' }])
        await settle()
        document.body.dispatchEvent(new MouseEvent('mousedown', { bubbles: true }))
        await settle()
        expect(document.querySelector('.context-menu')).toBeNull()
    })

    it('moves focus with the arrow keys', async () => {
        showContextMenu([{ label: 'A' }, { label: 'B', enabled: false }, { label: 'C' }])
        await settle()
        keydown(document.body, 'ArrowDown')
        expect(document.activeElement?.textContent).toBe('A')
        keydown(document.activeElement!, 'ArrowDown')
        expect(document.activeElement?.textContent).toBe('C')
        keydown(document.activeElement!, 'ArrowDown')
        expect(document.activeElement?.textContent).toBe('A')
        keydown(document.body, 'Escape')
        await settle()
    })
})
