import { svelte } from '@sveltejs/vite-plugin-svelte'
import { defineConfig } from 'vite'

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

export default defineConfig({
  plugins: [svelte()],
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
})
