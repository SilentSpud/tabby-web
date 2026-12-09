import { ConfigService, HostWindowService, Injectable, TranslateService } from 'tabby-core'

@Injectable()
export class WebHostWindow extends HostWindowService {
    get isFullscreen (): boolean {
        this.windowState.track()
        return !!document.fullscreenElement
    }

    constructor (
        config: ConfigService,
        translate: TranslateService,
    ) {
        super()
        this._maximized = true
        document.addEventListener('fullscreenchange', () => this.windowState.bump())
        window.addEventListener('focus', () => this.windowFocused.next())
        // after the services that subscribe in their constructors exist
        queueMicrotask(() => {
            this.windowShown.next()
            this.windowFocused.next()
        })

        const unloadHandler = (event: BeforeUnloadEvent) => {
            if (config.store.web?.preventAccidentalTabClosure) {
                event.preventDefault()
                event.returnValue = translate.instant('Are you sure you want to close Tabby? You can disable this prompt in Settings -> Window.')
            }
        }
        window.addEventListener('beforeunload', unloadHandler)
    }

    reload (): void {
        location.reload()
    }

    setTitle (title?: string): void {
        document.title = title ?? 'Tabby'
    }

    toggleFullscreen (): void {
        if (document.fullscreenElement) {
            document.exitFullscreen().catch(() => null)
        } else {
            document.body.requestFullscreen({ navigationUI: 'hide' }).catch(() => null)
        }
    }

    /** A browser page can't be minimized or maximized (`supportsWindowControls` is false) */
    minimize (): void { }

    toggleMaximize (): void { }

    close (): void {
        window.close()
    }
}
