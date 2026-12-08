/**
 * Puts the window theme reported by Tauri (on Linux the desktop portal setting) on the root
 * element as `data-theme`. Until the window answers, or when it cannot, the attribute stays
 * unset and `tokens.css` follows `prefers-color-scheme` on its own.
 */

import { getCurrentWindow, type Theme } from '@tauri-apps/api/window'
import { reportError, type ErrorCode, type ErrorComponent } from '../ipc'

export interface ThemeSource {
  /** The current window theme; `null` when the platform does not report one. */
  readonly windowTheme: () => Promise<Theme | null>
  readonly onWindowThemeChanged: (handler: (theme: Theme) => void) => Promise<() => void>
}

export const THEME_ATTRIBUTE = 'data-theme'
export const THEME_UNAVAILABLE = 'theme.window_unavailable' satisfies ErrorCode

const THEME_COMPONENT = 'theme' satisfies ErrorComponent

/** Starts following the window theme; returns the function that stops it. */
export function startThemeSync(root: HTMLElement, source: ThemeSource = tauriThemeSource()): () => void {
  let stopped = false
  let unlisten: (() => void) | null = null

  const apply = (theme: Theme | null): void => {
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

function tauriThemeSource(): ThemeSource {
  return {
    windowTheme: () => getCurrentWindow().theme(),
    onWindowThemeChanged: (handler) =>
      getCurrentWindow().onThemeChanged(({ payload }) => handler(payload)),
  }
}
