import { HostAppService, Injectable, Injector, Platform } from 'tabby-core'

/** The OS the browser runs on, for platform-specific config defaults (was `bowser`) */
export function detectConfigPlatform (userAgent: string = navigator.userAgent): Platform {
    if (/Windows/i.test(userAgent)) {
        return Platform.Windows
    }
    if (/Mac OS X|Macintosh|iPhone|iPad/i.test(userAgent)) {
        return Platform.macOS
    }
    if (/Linux|X11|CrOS|Android/i.test(userAgent)) {
        return Platform.Linux
    }
    return Platform.Windows
}

@Injectable()
export class WebHostApp extends HostAppService {
    get platform (): Platform {
        return Platform.Web
    }

    get configPlatform (): Platform {
        return detectConfigPlatform()
    }

    // Needed for injector metadata
    constructor (
        injector: Injector,
    ) {
        super(injector)
    }

    newWindow (): void {
        // The app lives in the tabby-web page's iframe; a bare copy would have no connector
        throw new Error('Not implemented')
    }

    relaunch (): void {
        location.reload()
    }

    quit (): void {
        window.close()
    }
}
