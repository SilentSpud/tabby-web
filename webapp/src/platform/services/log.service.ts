import { ConsoleLogger, Injectable, LogService, Logger } from 'tabby-core'

@Injectable()
export class ConsoleLogService extends LogService {
    create (name: string): Logger {
        return new ConsoleLogger(name)
    }
}
