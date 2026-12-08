import { describe, expect, it } from 'vitest'
import { chordLabel, matchShortcut, SHORTCUTS, type KeyPress } from './shortcuts'

function press(key: string, modifiers: Partial<Omit<KeyPress, 'key' | 'getModifierState'>> = {}, altGraph = false): KeyPress {
  return {
    key,
    ctrlKey: false,
    altKey: false,
    shiftKey: false,
    isComposing: false,
    ...modifiers,
    getModifierState: (name) => name === 'AltGraph' && altGraph,
  }
}

const matched = (keyPress: KeyPress): string | undefined => matchShortcut(keyPress)?.id

describe('matchShortcut', () => {
  it('matches letters with their modifiers, in any case', () => {
    expect(matched(press('k', { ctrlKey: true }))).toBe('palette')
    expect(matched(press('K', { ctrlKey: true }))).toBe('palette')
    expect(matched(press('k'))).toBe('previous-record')
    expect(matched(press('K', { shiftKey: true }))).toBe('previous-prompt')
    expect(matched(press('F', { ctrlKey: true, shiftKey: true }))).toBe('search-all')
  })

  it('tells named keys apart by Shift', () => {
    expect(matched(press('F6'))).toBe('next-panel')
    expect(matched(press('F6', { shiftKey: true }))).toBe('previous-panel')
    expect(matched(press('ArrowLeft', { altKey: true }))).toBe('history-back')
    expect(matched(press('ArrowLeft'))).toBeUndefined()
  })

  it('ignores Shift for symbols, which some layouts need it for', () => {
    expect(matched(press('?', { shiftKey: true }))).toBe('help')
    expect(matched(press('/', { shiftKey: true }))).toBe('focus-search')
    expect(matched(press('['))).toBe('previous-session')
  })

  it('ignores Ctrl and Alt while AltGr is held', () => {
    expect(matched(press('[', { ctrlKey: true, altKey: true }, true))).toBe('previous-session')
    expect(matched(press(']', { ctrlKey: true, altKey: true }))).toBeUndefined()
  })

  it('never matches during IME composition', () => {
    expect(matched(press('k', { isComposing: true }))).toBeUndefined()
  })

  it('has one entry per chord', () => {
    const chords = SHORTCUTS.map(chordLabel)
    expect(new Set(chords).size).toBe(chords.length)
    expect(new Set(SHORTCUTS.map((shortcut) => shortcut.id)).size).toBe(SHORTCUTS.length)
  })
})

describe('chordLabel', () => {
  it('writes modifiers before the key', () => {
    expect(chordLabel({ id: 'x', key: 'f', ctrl: true, shift: true })).toBe('ctrl+shift+f')
    expect(chordLabel({ id: 'x', key: 'arrowleft', alt: true })).toBe('alt+arrowleft')
    expect(chordLabel({ id: 'x', key: '?' })).toBe('?')
  })
})
