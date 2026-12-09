/**
 * Puts the window theme reported by Tauri (on Linux the desktop portal setting) on the root
 * element as `data-theme`. Until the window answers, or when it cannot, the attribute stays
 * unset and `tokens.css` follows `prefers-color-scheme` on its own.
 */

import {
  onWindowThemeChanged,
  reportError,
  windowTheme,
  type ErrorCode,
  type ErrorComponent,
  type WindowTheme,
} from '../ipc'

export interface ThemeSource {
  /** The current window theme; `null` when the platform does not report one. */
  readonly windowTheme: () => Promise<WindowTheme | null>
  readonly onWindowThemeChanged: (handler: (theme: WindowTheme) => void) => Promise<() => void>
}

const WINDOW_THEME_SOURCE: ThemeSource = { windowTheme, onWindowThemeChanged }

export const THEME_ATTRIBUTE = 'data-theme'
export const THEME_UNAVAILABLE = 'theme.window_unavailable' satisfies ErrorCode

const THEME_COMPONENT = 'theme' satisfies ErrorComponent

/** Starts following the window theme; returns the function that stops it. */
export function startThemeSync(root: HTMLElement, source: ThemeSource = WINDOW_THEME_SOURCE): () => void {
  let stopped = false
  let unlisten: (() => void) | null = null

  const apply = (theme: WindowTheme | null): void => {
    if (theme === null) root.removeAttribute(THEME_ATTRIBUTE)
    else root.setAttribute(THEME_ATTRIBUTE, theme)
  }
  const connect = async (): Promise<void> => {
    let changed = false
    const stop = await source.onWindowThemeChanged((theme) => {
      changed = true
      apply(theme)
    })
    if (stopped) return stop()
    unlisten = stop
    const initial = await source.windowTheme()
    // A change event that arrived meanwhile is newer than the initial answer.
    if (!changed && !stopped) apply(initial)
  }

  connect().catch(() => reportError({ code: THEME_UNAVAILABLE, component: THEME_COMPONENT }))

  return () => {
    stopped = true
    unlisten?.()
  }
}
