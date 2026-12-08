import { svelte } from '@sveltejs/vite-plugin-svelte'
import { svelteTesting } from '@testing-library/svelte/vite'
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
