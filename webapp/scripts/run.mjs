#!/usr/bin/env node
// Runs a tool from the linked Tabby checkout's node_modules/.bin (see setup.mjs).
import { spawnSync } from 'node:child_process'
import { dirname, join, resolve } from 'node:path'
import { fileURLToPath } from 'node:url'

const webapp = resolve(dirname(fileURLToPath(import.meta.url)), '..')
const [tool, ...args] = process.argv.slice(2)
const result = spawnSync(join(webapp, 'node_modules/.bin', tool), args, { cwd: webapp, stdio: 'inherit' })
process.exit(result.status ?? 1)
