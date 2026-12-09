/// <reference types="vitest/config" />
// Tabby's own frontend config (vendor/tabby/frontend/vite.config.ts, through the `tabby` link that
// scripts/setup.mjs makes), pointed at this app's entry and the server's site root.
import { execFileSync } from 'node:child_process'
import { readFileSync } from 'node:fs'
import * as path from 'node:path'
import { fileURLToPath } from 'node:url'
import { defineConfig, mergeConfig, type ConfigEnv, type Plugin, type UserConfig } from 'vite'
import tabbyConfig from './tabby/frontend/vite.config'

const here = path.dirname(fileURLToPath(import.meta.url))

/** `version.json` beside the app: the server reports it from `/api/1/versions` and hands it to the app */
function appManifest (tabbySrc: string): Plugin {
    return {
        name: 'tabby-webapp-manifest',
        apply: 'build',
        generateBundle () {
            // The desktop app's version: [workspace.package] in its Cargo.toml
            const cargo = readFileSync(path.join(tabbySrc, 'Cargo.toml'), 'utf8')
            const version = /\[workspace\.package\][^[]*?^version\s*=\s*"([^"]+)"/m.exec(cargo)?.[1]
            if (!version) {
                this.error(`no [workspace.package] version in ${tabbySrc}/Cargo.toml`)
            }
            let commit: string|null = null
            try {
                commit = execFileSync('git', ['rev-parse', 'HEAD'], { cwd: tabbySrc, encoding: 'utf8' }).trim()
            } catch { /* not a checkout */ }
            this.emitFile({ type: 'asset', fileName: 'version.json', source: JSON.stringify({ version, commit }) + '\n' })
        },
    }
}

export default defineConfig(async (env: ConfigEnv) => {
    const base = await (typeof tabbyConfig === 'function' ? tabbyConfig(env) : tabbyConfig) as UserConfig
    // Replaced rather than merged: the desktop's test setup lists its own suites
    delete base.test
    const tabbySrc = path.dirname(base.root!)
    return mergeConfig(base, {
        root: here,
        // The server serves the build at /tabby-app/ (crates/server/src/web.rs)
        base: '/tabby-app/',
        plugins: [appManifest(tabbySrc)],
        resolve: {
            alias: [
                { find: /^@tabby\/frontend\/(.*)$/, replacement: path.join(base.root!, 'src/$1') },
            ],
        },
        server: {
            fs: {
                allow: [here, path.resolve(tabbySrc)],
            },
        },
        build: {
            outDir: path.join(here, '../public/tabby-app'),
            emptyOutDir: true,
            // Ship sourcemaps only to the debug build
            sourcemap: env.mode === 'development',
        },
        test: {
            dir: here,
            include: ['src/**/*.test.{ts,tsx}'],
            environment: 'jsdom',
            server: {
                deps: {
                    inline: [/solid-js/, /@solidjs\//, /@kobalte\//, /@solid-primitives\//, /solid-sonner/],
                },
            },
            setupFiles: [path.join(base.root!, 'src/test/setup.ts')],
            globals: false,
        },
    } satisfies UserConfig)
})
