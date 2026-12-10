#!/usr/bin/env node
// Builds the browser SSH client, tabby's crates/tabby-ssh-web, into ./ssh-wasm: cargo for
// wasm32-unknown-unknown, wasm-bindgen (the CLI version must match the crate's), then wasm-opt
// when it is on PATH. Needs clang with the wasm32 target, for ring. `--dev` skips wasm-opt.
// With TABBY_SSH_WASM=<dir> (a prebuilt one, as in the Docker image) it only checks that.
import { execFileSync, spawnSync } from 'node:child_process'
import { existsSync, readFileSync, rmSync } from 'node:fs'
import { dirname, join, resolve } from 'node:path'
import { fileURLToPath } from 'node:url'

const webapp = resolve(dirname(fileURLToPath(import.meta.url)), '..')
const ENTRY = 'tabby_ssh_web.js'

if (process.env.TABBY_SSH_WASM) {
    if (!existsSync(join(process.env.TABBY_SSH_WASM, ENTRY))) {
        console.error(`TABBY_SSH_WASM=${process.env.TABBY_SSH_WASM} has no ${ENTRY}`)
        process.exit(1)
    }
    process.exit(0)
}

const src = resolve(webapp, process.env.TABBY_SRC ?? '../vendor/tabby')
const crate = join(src, 'crates/tabby-ssh-web')
const out = join(webapp, 'ssh-wasm')
if (!existsSync(join(crate, 'Cargo.toml'))) {
    console.error(`${src} has no crates/tabby-ssh-web: update the Tabby checkout`)
    process.exit(1)
}

function run (cmd, args, options = {}) {
    const r = spawnSync(cmd, args, { stdio: 'inherit', ...options })
    if (r.error || r.status !== 0) {
        console.error(`${cmd} ${args.join(' ')} failed${r.error ? `: ${r.error.message}` : ''}`)
        process.exit(1)
    }
}

const lock = readFileSync(join(crate, 'Cargo.lock'), 'utf8')
const wanted = /name = "wasm-bindgen"\nversion = "([^"]+)"/.exec(lock)?.[1]
let installed = null
try {
    installed = /wasm-bindgen (\S+)/.exec(execFileSync('wasm-bindgen', ['--version'], { encoding: 'utf8' }))?.[1] ?? null
} catch { /* missing */ }
if (installed !== wanted) {
    console.error(`The SSH client needs wasm-bindgen ${wanted} (found ${installed ?? 'none'}): cargo install wasm-bindgen-cli --version ${wanted} --locked`)
    process.exit(1)
}

run('cargo', ['build', '--release', '--locked', '--target', 'wasm32-unknown-unknown', '--manifest-path', join(crate, 'Cargo.toml')])
const target = process.env.CARGO_TARGET_DIR ? resolve(process.env.CARGO_TARGET_DIR) : join(crate, 'target')
rmSync(out, { recursive: true, force: true })
run('wasm-bindgen', ['--target', 'web', '--out-dir', out, '--out-name', 'tabby_ssh_web', join(target, 'wasm32-unknown-unknown/release/tabby_ssh_web.wasm')])

const wasm = join(out, 'tabby_ssh_web_bg.wasm')
if (process.argv.includes('--dev')) {
    process.exit(0)
}
if (spawnSync('wasm-opt', ['--version']).status === 0) {
    // Wasm features come from the module's target_features section
    run('wasm-opt', ['-Os', '--strip-debug', '--strip-producers', wasm, '-o', wasm])
} else {
    console.warn('wasm-opt is not on PATH: the SSH client stays unoptimized (about twice the size)')
}
