import { svelte } from '@sveltejs/vite-plugin-svelte'
import { svelteTesting } from '@testing-library/svelte/vite'
import type { Plugin } from 'vite'
import { defineConfig } from 'vitest/config'

// Tauri expects the dev server on a fixed port; fail instead of picking another one.
const DEV_SERVER_PORT = 1420

// Oldest engines we ship to: WebKit (Safari 16.4 / macOS 13.3) and WebView2 on Windows.
const WEBKIT_BUILD_TARGET = 'safari16.4'
const WEBVIEW2_BUILD_TARGET = 'chrome111'
const WINDOWS_PLATFORM = 'windows'

// Directories that hold Rust sources, build output or tooling, not frontend inputs.
const WATCH_IGNORED = [
  '**/src-tauri/**',
  '**/target/**',
  '**/crates/**',
  '**/plans/**',
  '**/tools/**',
  '**/xtask/**',
  '**/flatpak/**',
]

// Worker chunks. Grammar chunks share bundler helpers with the worker; left in the worker's entry
// chunk, they make every grammar chunk import the entry, and WebKit then runs the entry module a
// second time. Everything the entry imports, grammars aside, goes to a chunk of its own instead.
const GRAMMAR_MODULE = /@shikijs[\\/]langs[\\/]/
const WORKER_SHARED_CHUNK = 'worker-shared'

/** Fails the worker build when any chunk imports the worker's entry chunk. */
function workerEntryImportedByNoChunk(): Plugin {
  return {
    name: 'worker-entry-imported-by-no-chunk',
    generateBundle(_options, bundle) {
      const chunks = Object.values(bundle).filter((output) => output.type === 'chunk')
      const entries = new Set(chunks.filter((chunk) => chunk.isEntry).map((chunk) => chunk.fileName))
      const importers = chunks.filter((chunk) =>
        [...chunk.imports, ...chunk.dynamicImports].some((fileName) => entries.has(fileName)),
      )
      if (importers.length > 0) this.error(`${importers.length} worker chunks import the worker entry chunk`)
    },
  }
}

// Unit and component tests live next to the code they cover.
const TEST_FILES = ['src/**/*.test.ts']

// Vitest blanks CSS imports, raw ones included; the token and literal text tests read stylesheets.
const TEST_CSS = [/\/src\/.+\.css(\?|$)/]

export default defineConfig({
  // svelteTesting only acts under Vitest: browser build of Svelte and DOM cleanup after each test.
  plugins: [svelte(), svelteTesting()],
  clearScreen: false,
  envPrefix: ['VITE_', 'TAURI_ENV_'],
  server: {
    port: DEV_SERVER_PORT,
    strictPort: true,
    host: process.env.TAURI_DEV_HOST,
    watch: {
      ignored: WATCH_IGNORED,
    },
  },
  worker: {
    format: 'es',
    plugins: () => [workerEntryImportedByNoChunk()],
    rolldownOptions: {
      output: {
        codeSplitting: {
          groups: [
            {
              name: (id, chunking) =>
                GRAMMAR_MODULE.test(id) || chunking.getModuleInfo(id)?.isEntry === true ? null : WORKER_SHARED_CHUNK,
            },
          ],
        },
      },
    },
  },
  build: {
    target:
      process.env.TAURI_ENV_PLATFORM === WINDOWS_PLATFORM
        ? WEBVIEW2_BUILD_TARGET
        : WEBKIT_BUILD_TARGET,
  },
  test: {
    environment: 'jsdom',
    include: TEST_FILES,
    restoreMocks: true,
    css: { include: TEST_CSS },
  },
})
