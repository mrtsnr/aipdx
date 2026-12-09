// @vitest-environment node
import { describe, expect, it } from 'vitest'

/*
 * Builds the frontend twice, as Tauri does for a release and for a debug binary, and looks for the
 * smoke page in the output. The page is kept out of release bundles by a build-time condition; an
 * unconditional or static import of the page, its worker or its text would bring it back, and the
 * release build would then show one of the marks below. The debug build is the positive control:
 * there every mark must show, or the search would prove nothing.
 */

// The app's type configuration has no Node types, on purpose: UI code must not see `process` or
// Node modules. This test runs in Node, so it loads the few Node functions it needs at run time
// and describes them here.
interface DirectoryEntry {
  readonly name: string
  readonly parentPath: string
  isFile(): boolean
}
interface NodeApis {
  readonly execFile: (
    file: string,
    args: readonly string[],
    options: { cwd: string; env: Record<string, string | undefined>; timeout: number },
    callback: (error: Error | null) => void,
  ) => void
  readonly readdirSync: (path: string, options: { recursive: true; withFileTypes: true }) => DirectoryEntry[]
  readonly readFileSync: (path: string, encoding: 'latin1') => string
  readonly env: Record<string, string | undefined>
  readonly execPath: string
}
interface NodeProcess {
  readonly env: Record<string, string | undefined>
  readonly execPath: string
}

const CHILD_PROCESS = 'node:child_process'
const FS = 'node:fs'
const ROOT = new URL('../../..', import.meta.url).pathname
const VITE = `${ROOT}node_modules/vite/bin/vite.js`
const OUT = `${ROOT}node_modules/.cache/aipdx-smoke-bundle/`
const BUILD_TIMEOUT_MS = 90_000
// Environment the test runner sets that would change the build (mode, debug flag).
const RUNNER_ENV = /^(NODE_ENV|VITEST.*|TAURI_ENV_.*|MODE|DEV|PROD)$/u

/** Names and text that only the smoke page, its worker and its dictionary carry. */
const FILE_MARKS = [/^Smoke-.*\.js$/u, /^probe-worker-.*\.js$/u]
const TEXT_MARKS = ['__smoke', 'smoke.check.', 'probe-result', 'Smoke checks', 'smoke_info', '39999']

async function node(): Promise<NodeApis> {
  const [childProcess, fs] = await Promise.all([import(/* @vite-ignore */ CHILD_PROCESS), import(/* @vite-ignore */ FS)])
  const { env, execPath } = (globalThis as unknown as { process: NodeProcess }).process
  return { execFile: childProcess.execFile, readdirSync: fs.readdirSync, readFileSync: fs.readFileSync, env, execPath }
}

async function build(apis: NodeApis, name: string, debug: boolean): Promise<string> {
  const outDir = `${OUT}${name}`
  const env = Object.fromEntries(Object.entries(apis.env).filter(([key]) => !RUNNER_ENV.test(key)))
  if (debug) env.TAURI_ENV_DEBUG = 'true'
  const args = [VITE, 'build', '--outDir', outDir, '--emptyOutDir', '--logLevel', 'error']
  await new Promise<void>((resolve, reject) => {
    apis.execFile(apis.execPath, args, { cwd: ROOT, env, timeout: BUILD_TIMEOUT_MS }, (error) =>
      error === null ? resolve() : reject(error),
    )
  })
  return outDir
}

/** Every mark found in the build output at `dir`. */
function marksIn(apis: NodeApis, dir: string): string[] {
  const found = new Set<string>()
  const entries = apis.readdirSync(dir, { recursive: true, withFileTypes: true }).filter((entry) => entry.isFile())
  for (const entry of entries) {
    for (const mark of FILE_MARKS) if (mark.test(entry.name)) found.add(mark.source)
    const text = apis.readFileSync(`${entry.parentPath}/${entry.name}`, 'latin1')
    for (const mark of TEXT_MARKS) if (text.includes(mark)) found.add(mark)
  }
  return [...found].sort()
}

const ALL_MARKS = [...FILE_MARKS.map((mark) => mark.source), ...TEXT_MARKS].sort()

describe('the smoke page in the frontend bundle', () => {
  it('is absent from a release build', { timeout: BUILD_TIMEOUT_MS }, async () => {
    const apis = await node()
    expect(marksIn(apis, await build(apis, 'release', false))).toEqual([])
  })

  it('is present in a debug build, so the search is not blind', { timeout: BUILD_TIMEOUT_MS }, async () => {
    const apis = await node()
    expect(marksIn(apis, await build(apis, 'debug', true))).toEqual(ALL_MARKS)
  })
})
