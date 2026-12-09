#!/usr/bin/env node
// Links the Tabby sources this app is built from: `tabby` -> $TABBY_SRC (default: the vendor/tabby submodule)
// and `node_modules` -> its installed dependencies, so the app, its config and tsc resolve exactly what the
// desktop frontend does. Installs them first when missing.
import { execFileSync } from 'node:child_process'
import { existsSync, lstatSync, readlinkSync, rmSync, symlinkSync } from 'node:fs'
import { dirname, join, resolve } from 'node:path'
import { fileURLToPath } from 'node:url'

const webapp = resolve(dirname(fileURLToPath(import.meta.url)), '..')
const src = resolve(webapp, process.env.TABBY_SRC ?? '../vendor/tabby')

if (!existsSync(join(src, 'frontend/src/boot/boot.ts'))) {
    console.error(`No Tabby checkout at ${src}: run \`git submodule update --init\` or set TABBY_SRC`)
    process.exit(1)
}
if (!existsSync(join(src, 'node_modules/vite'))) {
    console.log(`Installing Tabby's dependencies in ${src}`)
    execFileSync('bun', ['install', '--frozen-lockfile'], { cwd: src, stdio: 'inherit' })
}

function link (name, target) {
    const path = join(webapp, name)
    try {
        if (lstatSync(path).isSymbolicLink() && readlinkSync(path) === target) {
            return
        }
        rmSync(path, { recursive: true, force: true })
    } catch { /* missing */ }
    symlinkSync(target, path, 'dir')
}

link('tabby', src)
link('node_modules', join(src, 'node_modules'))
