/**
 * Keeps `data-theme` on the root element in line with the system colour scheme.
 * The window theme reported by Tauri (on Linux the desktop portal setting) wins;
 * `prefers-color-scheme` is used while it is unknown or unavailable.
 */

import { getCurrentWindow, type Theme } from '@tauri-apps/api/window'
import { reportError, type ErrorCode, type ErrorComponent } from '../ipc'

export type ColorScheme = 'light' | 'dark'

/** The parts of a `MediaQueryList` the sync needs. */
export interface ColorSchemeQuery {
  readonly matches: boolean
  addEventListener(type: 'change', listener: () => void): void
  removeEventListener(type: 'change', listener: () => void): void
}

export interface ThemeSource {
  /** Matches when the engine prefers a dark scheme. */
  readonly prefersDark: ColorSchemeQuery
  readonly windowTheme: () => Promise<Theme | null>
  readonly onWindowThemeChanged: (handler: (theme: Theme) => void) => Promise<() => void>
}

export const THEME_ATTRIBUTE = 'data-theme'
export const THEME_UNAVAILABLE = 'theme.window_unavailable' satisfies ErrorCode

const THEME_COMPONENT = 'theme' satisfies ErrorComponent
const PREFERS_DARK_QUERY = '(prefers-color-scheme: dark)'

export function resolveColorScheme(windowTheme: Theme | null, prefersDark: boolean): ColorScheme {
  if (windowTheme !== null) return windowTheme
  return prefersDark ? 'dark' : 'light'
}

/** Starts following the colour scheme; returns the function that stops it. */
export function startThemeSync(root: HTMLElement, source: ThemeSource = tauriThemeSource()): () => void {
  let windowTheme: Theme | null = null
  let stopped = false
  let unlisten: (() => void) | null = null

  const apply = (): void => {
    root.setAttribute(THEME_ATTRIBUTE, resolveColorScheme(windowTheme, source.prefersDark.matches))
  }
  const onWindowTheme = (theme: Theme): void => {
    windowTheme = theme
    apply()
  }
  const connect = async (): Promise<void> => {
    let changed = false
    const stop = await source.onWindowThemeChanged((theme) => {
      changed = true
      onWindowTheme(theme)
    })
    if (stopped) return stop()
    unlisten = stop
    const initial = await source.windowTheme()
    // A change event that arrived meanwhile is newer than the initial answer.
    if (!changed && !stopped && initial !== null) onWindowTheme(initial)
  }

  apply()
  source.prefersDark.addEventListener('change', apply)
  connect().catch(() => reportError({ code: THEME_UNAVAILABLE, component: THEME_COMPONENT }))

  return () => {
    stopped = true
    source.prefersDark.removeEventListener('change', apply)
    unlisten?.()
  }
}

function tauriThemeSource(): ThemeSource {
  return {
    prefersDark: window.matchMedia(PREFERS_DARK_QUERY),
    windowTheme: () => getCurrentWindow().theme(),
    onWindowThemeChanged: (handler) =>
      getCurrentWindow().onThemeChanged(({ payload }) => handler(payload)),
  }
}
