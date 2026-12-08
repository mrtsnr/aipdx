/**
 * Planned keyboard shortcuts and the browser keys that may collide with them, for the conflict
 * table of the smoke page. The page records which of them reach it; a key the engine or GTK
 * takes first never arrives, and one whose built-in action runs despite `preventDefault`
 * shows up as a changed address or zoom.
 *
 * Keys are compared in lower case with `KeyboardEvent.key`. Symbols such as `?`, `/`, `[` and
 * `]` need Shift or AltGr on some layouts, so Shift is ignored for them; with AltGr held,
 * Ctrl and Alt are ignored (on Windows AltGr arrives as Ctrl+Alt).
 */

export interface Shortcut {
  readonly id: string
  /** `KeyboardEvent.key` in lower case. */
  readonly key: string
  readonly ctrl?: boolean
  readonly alt?: boolean
  readonly shift?: boolean
}

/** Shape of the keyboard event fields the matcher reads. */
export interface KeyPress {
  readonly key: string
  readonly ctrlKey: boolean
  readonly altKey: boolean
  readonly shiftKey: boolean
  readonly isComposing: boolean
  getModifierState(key: string): boolean
}

export const SHORTCUTS: readonly Shortcut[] = [
  { id: 'palette', key: 'k', ctrl: true },
  { id: 'view-1', key: '1', ctrl: true },
  { id: 'view-2', key: '2', ctrl: true },
  { id: 'view-3', key: '3', ctrl: true },
  { id: 'view-4', key: '4', ctrl: true },
  { id: 'next-panel', key: 'f6' },
  { id: 'previous-panel', key: 'f6', shift: true },
  { id: 'next-record', key: 'j' },
  { id: 'previous-record', key: 'k' },
  { id: 'next-prompt', key: 'j', shift: true },
  { id: 'previous-prompt', key: 'k', shift: true },
  { id: 'previous-session', key: '[' },
  { id: 'next-session', key: ']' },
  { id: 'previous-session-page', key: 'pageup', ctrl: true },
  { id: 'next-session-page', key: 'pagedown', ctrl: true },
  { id: 'fold-tools', key: 't' },
  { id: 'fold-output', key: 'o' },
  { id: 'fold-meta', key: 'm' },
  { id: 'fold-files', key: 'f' },
  { id: 'history-back', key: 'arrowleft', alt: true },
  { id: 'history-forward', key: 'arrowright', alt: true },
  { id: 'find', key: 'f', ctrl: true },
  { id: 'previous-turn', key: 'arrowup', alt: true },
  { id: 'next-turn', key: 'arrowdown', alt: true },
  { id: 'help', key: '?' },
  { id: 'find-next', key: 'g', ctrl: true },
  { id: 'search-all', key: 'f', ctrl: true, shift: true },
  { id: 'focus-search', key: '/' },
  { id: 'preferences', key: ',', ctrl: true },
  { id: 'close', key: 'escape' },
  { id: 'inspect', key: 'c', ctrl: true, shift: true },
  { id: 'reload', key: 'r', ctrl: true },
  { id: 'reload-f5', key: 'f5' },
  { id: 'print', key: 'p', ctrl: true },
  { id: 'find-f3', key: 'f3' },
  { id: 'zoom-in', key: '=', ctrl: true },
  { id: 'zoom-out', key: '-', ctrl: true },
  { id: 'devtools', key: 'f12' },
]

const SINGLE_LETTER = /^\p{L}$/u
const CHORD_JOINER = '+'

/** The shortcut a key press triggers, or null. Presses during IME composition never match. */
export function matchShortcut(press: KeyPress, shortcuts: readonly Shortcut[] = SHORTCUTS): Shortcut | null {
  if (press.isComposing) return null
  const key = press.key.toLowerCase()
  const altGraph = press.getModifierState('AltGraph')
  const ctrl = press.ctrlKey && !altGraph
  const alt = press.altKey && !altGraph
  return (
    shortcuts.find(
      (shortcut) =>
        shortcut.key === key &&
        Boolean(shortcut.ctrl) === ctrl &&
        Boolean(shortcut.alt) === alt &&
        (!shiftMatters(shortcut.key) || Boolean(shortcut.shift) === press.shiftKey),
    ) ?? null
  )
}

/** The chord as written in the table, for example `ctrl+shift+f`. */
export function chordLabel(shortcut: Shortcut): string {
  const parts = [shortcut.ctrl && 'ctrl', shortcut.alt && 'alt', shortcut.shift && 'shift', shortcut.key]
  return parts.filter((part): part is string => typeof part === 'string').join(CHORD_JOINER)
}

// Shift is part of a letter or a named key; for symbols the layout decides whether it is needed.
function shiftMatters(key: string): boolean {
  return key.length > 1 || SINGLE_LETTER.test(key)
}
