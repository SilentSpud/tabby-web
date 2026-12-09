import { For, Show, onCleanup, onSettled } from 'solid-js'
import { render } from '@solidjs/web'
import type { MenuItemOptions } from 'tabby-core'
import './contextMenu.component.scss'

export interface ContextMenuProps {
    items: MenuItemOptions[]
    x: number
    y: number
    onClose: () => void
}

const ITEM_SELECTOR = ':scope > .dropdown-item:not(.disabled), :scope > .context-submenu > .dropdown-item:not(.disabled)'

/** Keeps a fixed-position menu inside the viewport; submenus open to the left if needed */
function fitIntoViewport (menu: HTMLElement, x: number, y: number) {
    const rect = menu.getBoundingClientRect()
    const maxX = window.innerWidth - rect.width - 4
    const maxY = window.innerHeight - rect.height - 4
    menu.style.left = `${Math.max(0, Math.min(x, maxX))}px`
    menu.style.top = `${Math.max(0, Math.min(y, maxY))}px`
}

function placeSubmenu (item: HTMLElement) {
    const submenu = item.querySelector<HTMLElement>(':scope > .dropdown-menu')
    if (!submenu) {
        return
    }
    const anchor = item.getBoundingClientRect()
    submenu.classList.add('show')
    const rect = submenu.getBoundingClientRect()
    const left = anchor.right + rect.width > window.innerWidth ? anchor.left - rect.width : anchor.right
    const top = Math.max(0, Math.min(anchor.top - 4, window.innerHeight - rect.height - 4))
    submenu.style.left = `${Math.max(0, left)}px`
    submenu.style.top = `${top}px`
}

function hideSubmenus (menu: HTMLElement) {
    for (const submenu of menu.querySelectorAll<HTMLElement>(':scope > .context-submenu > .dropdown-menu')) {
        submenu.classList.remove('show')
        hideSubmenus(submenu)
    }
}

function MenuItems (props: { items: MenuItemOptions[], onPick: (item: MenuItemOptions) => void }) {
    return <For each={props.items}>
        {item => item.type === 'separator'
            ? <div class='dropdown-divider' role='separator' />
            : item.submenu?.length
                ? <div
                    class='context-submenu'
                    onMouseEnter={e => {
                        hideSubmenus(e.currentTarget.parentElement!)
                        placeSubmenu(e.currentTarget)
                    }}
                >
                    <button
                        type='button'
                        class={['dropdown-item', { disabled: item.enabled === false }]}
                        role='menuitem'
                        aria-haspopup='menu'
                        disabled={item.enabled === false}
                        onClick={e => placeSubmenu(e.currentTarget.parentElement!)}
                    >
                        <span class='label'>{item.label}</span>
                        <i class='fas fa-fw fa-caret-right ms-auto' />
                    </button>
                    <div class='dropdown-menu context-menu' role='menu'>
                        <MenuItems items={item.submenu} onPick={props.onPick} />
                    </div>
                </div>
                : <button
                    type='button'
                    class={['dropdown-item', { disabled: item.enabled === false }]}
                    role={item.type === 'checkbox' || item.type === 'radio' ? 'menuitemcheckbox' : 'menuitem'}
                    aria-checked={item.checked === undefined ? undefined : item.checked ? 'true' : 'false'}
                    disabled={item.enabled === false}
                    onMouseEnter={e => hideSubmenus(e.currentTarget.parentElement!)}
                    onClick={() => props.onPick(item)}
                >
                    <Show when={item.checked !== undefined}>
                        <i class={['fas', 'fa-fw', item.checked ? 'fa-check' : '']} />
                    </Show>
                    <span class='label'>{item.label}</span>
                    <Show when={item.sublabel}>
                        <small class='sublabel ms-auto'>{item.sublabel}</small>
                    </Show>
                </button>
        }
    </For>
}

/**
 * A popup menu at a point, for `PlatformService.popupContextMenu()` in the
 * browser (replaces `vaadin-context-menu`). Bootstrap dropdown styles.
 */
export function ContextMenu (props: ContextMenuProps) {
    let menu!: HTMLDivElement

    const pick = (item: MenuItemOptions) => {
        props.onClose()
        item.click?.()
    }

    const focusables = (container: HTMLElement) => [...container.querySelectorAll<HTMLElement>(ITEM_SELECTOR)]

    const onKeyDown = (event: KeyboardEvent) => {
        const current = document.activeElement as HTMLElement|null
        const container = current?.closest<HTMLElement>('.dropdown-menu') ?? menu
        const items = focusables(container)
        const index = current ? items.indexOf(current) : -1
        if (event.key === 'Escape') {
            props.onClose()
        } else if (event.key === 'ArrowDown') {
            items[(index + 1) % items.length]?.focus()
        } else if (event.key === 'ArrowUp') {
            items[(index - 1 + items.length) % items.length]?.focus()
        } else if (event.key === 'ArrowRight' && current?.parentElement?.classList.contains('context-submenu')) {
            placeSubmenu(current.parentElement)
            const submenu = current.parentElement.querySelector<HTMLElement>(':scope > .dropdown-menu')
            if (submenu) {
                focusables(submenu)[0]?.focus()
            }
        } else if (event.key === 'ArrowLeft' && container !== menu) {
            container.classList.remove('show')
            container.parentElement?.querySelector<HTMLElement>(':scope > .dropdown-item')?.focus()
        } else {
            return
        }
        event.preventDefault()
        event.stopPropagation()
    }
    const onPointerDown = (event: Event) => {
        if (!menu.contains(event.target as Node)) {
            props.onClose()
        }
    }
    const close = () => props.onClose()

    document.addEventListener('keydown', onKeyDown, true)
    document.addEventListener('mousedown', onPointerDown, true)
    window.addEventListener('blur', close)
    window.addEventListener('resize', close)
    onCleanup(() => {
        document.removeEventListener('keydown', onKeyDown, true)
        document.removeEventListener('mousedown', onPointerDown, true)
        window.removeEventListener('blur', close)
        window.removeEventListener('resize', close)
    })

    onSettled(() => {
        fitIntoViewport(menu, props.x, props.y)
        menu.focus()
    })

    return <div
        ref={menu}
        class='dropdown-menu context-menu show'
        role='menu'
        tabindex='-1'
        style={{ left: `${props.x}px`, top: `${props.y}px` }}
        onContextMenu={e => e.preventDefault()}
    >
        <MenuItems items={props.items} onPick={pick} />
    </div>
}

let closeCurrent: (() => void)|null = null

/** Shows a context menu at a point (the mouse position by default); returns a function that closes it */
export function showContextMenu (items: MenuItemOptions[], at?: { x: number, y: number }): () => void {
    closeCurrent?.()
    const container = document.createElement('div')
    container.className = 'context-menu-host'
    document.body.append(container)
    let dispose: (() => void)|null = null
    const close = () => {
        if (closeCurrent === close) {
            closeCurrent = null
        }
        // not while Solid is rendering or running a handler of this menu
        queueMicrotask(() => {
            dispose?.()
            dispose = null
            container.remove()
        })
    }
    closeCurrent = close
    const position = at ?? { x: window.innerWidth / 2, y: window.innerHeight / 3 }
    dispose = render(() => <ContextMenu items={items} x={position.x} y={position.y} onClose={close} />, container)
    return close
}

/** Closes the open context menu, if any */
export function closeContextMenu (): void {
    closeCurrent?.()
}
