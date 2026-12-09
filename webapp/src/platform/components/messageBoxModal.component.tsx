import { For, Show, onCleanup } from 'solid-js'
import { autofocus, useActiveModal } from 'tabby-core'
import type { MessageBoxOptions } from 'tabby-core'

export interface MessageBoxModalProps {
    options: MessageBoxOptions
}

/**
 * `PlatformService.showMessageBox()` in the browser. Closes with the index of
 * the pressed button; Enter picks the default button.
 */
export function MessageBoxModal (props: MessageBoxModalProps) {
    const modal = useActiveModal<number>()

    const onKeyDown = (event: KeyboardEvent) => {
        if (event.key === 'Enter' && props.options.defaultId !== undefined) {
            event.preventDefault()
            event.stopPropagation()
            modal.close(props.options.defaultId)
        }
    }
    document.addEventListener('keydown', onKeyDown, true)
    onCleanup(() => document.removeEventListener('keydown', onKeyDown, true))

    return <>
        <div class='modal-body'>
            <div>{props.options.message}</div>
            <Show when={props.options.detail}>
                <small>{props.options.detail}</small>
            </Show>
        </div>
        <div class='modal-footer'>
            <div class='ms-auto' />
            <For each={props.options.buttons}>
                {(button, i) => <button
                    class={['btn', i() === props.options.defaultId ? 'btn-primary' : 'btn-secondary']}
                    ref={i() === props.options.defaultId ? autofocus : undefined}
                    onClick={() => modal.close(i())}
                >{button}</button>}
            </For>
        </div>
    </>
}
