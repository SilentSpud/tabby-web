import {
    DirectoryUpload, FileDownload, HTMLFileUpload, Inject, Injectable, ModalService, PlatformService,
} from 'tabby-core'
import type {
    ClipboardContent, DirectoryDownload, FileUpload, FileUploadOptions, MenuItemOptions, MessageBoxOptions, MessageBoxResult,
} from 'tabby-core'

import { MessageBoxModal } from './components/messageBoxModal.component'
import { showContextMenu } from './components/contextMenu.component'
import { WEB_CONNECTOR, type WebConnector } from './connector'

/** Copies text without the async Clipboard API, which needs a secure context and permission (was `copy-text-to-clipboard`) */
function copyWithExecCommand (text: string): boolean {
    const element = document.createElement('textarea')
    const previouslyFocused = document.activeElement as HTMLElement|null
    element.value = text
    element.setAttribute('readonly', '')
    element.style.position = 'fixed'
    element.style.top = '0'
    element.style.opacity = '0'
    element.style.pointerEvents = 'none'
    document.body.append(element)
    element.select()
    let ok = false
    try {
        ok = document.execCommand('copy')
    } catch {
        ok = false
    }
    element.remove()
    previouslyFocused?.focus()
    return ok
}

@Injectable()
export class WebPlatformService extends PlatformService {
    private fileSelector: HTMLInputElement

    constructor (
        @Inject(WEB_CONNECTOR) private connector: WebConnector,
        private modals: ModalService,
    ) {
        super()
        this.fileSelector = document.createElement('input')
        this.fileSelector.type = 'file'
        this.fileSelector.style.display = 'none'
        document.body.appendChild(this.fileSelector)
    }

    async readClipboard (): Promise<string> {
        try {
            return await navigator.clipboard.readText()
        } catch {
            return ''
        }
    }

    setClipboard (content: ClipboardContent): void {
        if (!copyWithExecCommand(content.text)) {
            navigator.clipboard?.writeText(content.text).catch(error => {
                console.warn('Could not copy to the clipboard', error)
            })
        }
    }

    async loadConfig (): Promise<string> {
        return this.connector.loadConfig()
    }

    async saveConfig (content: string): Promise<void> {
        await this.connector.saveConfig(content)
    }

    getOSRelease (): string {
        return '1.0'
    }

    async openExternal (url: string): Promise<void> {
        // Links can come from terminal output; a javascript: URL would run in this origin, beside the session
        let parsed: URL
        try {
            parsed = new URL(url, location.href)
        } catch {
            return
        }
        if (!['http:', 'https:', 'mailto:', 'ftp:'].includes(parsed.protocol)) {
            console.warn('Not opening a link with this scheme:', parsed.protocol)
            return
        }
        window.open(parsed.href, '_blank', 'noopener')
    }

    getAppVersion (): string {
        return this.connector.getAppVersion()
    }

    async listFonts (): Promise<string[]> {
        return []
    }

    popupContextMenu (menu: MenuItemOptions[], event?: MouseEvent): void {
        showContextMenu(menu, event ? { x: event.clientX, y: event.clientY } : undefined)
    }

    async showMessageBox (options: MessageBoxOptions): Promise<MessageBoxResult> {
        const modal = this.modals.open(MessageBoxModal, { options }, { backdrop: 'static' })
        try {
            const response = await modal.result as number
            return { response }
        } catch {
            return { response: options.cancelId ?? 1 }
        }
    }

    quit (): void {
        window.close()
    }

    async startDownload (name: string, mode: number, size: number): Promise<FileDownload|null> {
        const transfer = new HTMLFileDownload(name, mode, size)
        this.fileTransferStarted.next(transfer)
        return transfer
    }

    async startDownloadDirectory (_name: string, _estimatedSize?: number): Promise<DirectoryDownload|null> {
        throw new Error('Unsupported')
    }

    startUpload (options?: FileUploadOptions): Promise<FileUpload[]> {
        return new Promise(resolve => {
            this.fileSelector.multiple = !!options?.multiple
            this.fileSelector.value = ''
            this.fileSelector.onchange = () => {
                const transfers: FileUpload[] = []
                const fileList = this.fileSelector.files ?? []
                for (const file of Array.from(fileList)) {
                    const transfer = new HTMLFileUpload(file)
                    this.fileTransferStarted.next(transfer)
                    transfers.push(transfer)
                    if (!options?.multiple) {
                        break
                    }
                }
                resolve(transfers)
            }
            this.fileSelector.click()
        })
    }

    async startUploadDirectory (_paths?: string[]): Promise<DirectoryUpload> {
        return new DirectoryUpload()
    }

    setErrorHandler (handler: (_: any) => void): void {
        window.addEventListener('error', handler)
    }

    async pickDirectory (): Promise<string> {
        throw new Error('Unsupported')
    }
}

/** Collects the bytes and hands them to the browser as a download once complete */
export class HTMLFileDownload extends FileDownload {
    private buffers: Uint8Array[] = []

    constructor (
        private name: string,
        private mode: number,
        private size: number,
    ) {
        super()
    }

    getName (): string {
        return this.name
    }

    getMode (): number {
        return this.mode
    }

    getSize (): number {
        return this.size
    }

    async write (buffer: Uint8Array): Promise<void> {
        this.buffers.push(Uint8Array.from(buffer))
        this.increaseProgress(buffer.length)
        if (this.isComplete()) {
            this.finish()
        }
    }

    finish (): void {
        const blob = new Blob(this.buffers as BlobPart[], { type: 'application/octet-stream' })
        const url = window.URL.createObjectURL(blob)
        const element = window.document.createElement('a')
        element.href = url
        element.download = this.name
        document.body.appendChild(element)
        element.click()
        document.body.removeChild(element)
        setTimeout(() => window.URL.revokeObjectURL(url), 10000)
    }

    close (): void { }
}
