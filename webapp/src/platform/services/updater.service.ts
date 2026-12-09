import { Injectable, UpdaterService } from 'tabby-core'

/** tabby-web serves the app version it was deployed with; there is nothing to update */
@Injectable()
export class NullUpdaterService extends UpdaterService {
    async check (): Promise<boolean> {
        return false
    }

    async update (): Promise<void> { }
}
