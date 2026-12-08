import type { Theme } from '@tauri-apps/api/window'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { reportedErrors } from '../ipc'
import { resolveColorScheme, startThemeSync, THEME_ATTRIBUTE, THEME_UNAVAILABLE, type ThemeSource } from './theme'

class FakeQuery extends EventTarget {
  constructor(public matches: boolean) {
    super()
  }

  set(matches: boolean): void {
    this.matches = matches
    this.dispatchEvent(new Event('change'))
  }
}

interface FakeWindowTheme {
  readonly source: ThemeSource
  readonly query: FakeQuery
  readonly unlisten: ReturnType<typeof vi.fn>
  emit(theme: Theme): void
  resolveInitial(theme: Theme | null): void
}

function fakeSource(prefersDark: boolean): FakeWindowTheme {
  const query = new FakeQuery(prefersDark)
  const unlisten = vi.fn()
  let handler: ((theme: Theme) => void) | null = null
  let resolveInitial: (theme: Theme | null) => void = () => {}
  const initial = new Promise<Theme | null>((resolve) => {
    resolveInitial = resolve
  })
  return {
    query,
    unlisten,
    source: {
      prefersDark: query,
      windowTheme: () => initial,
      onWindowThemeChanged: async (next) => {
        handler = next
        return unlisten
      },
    },
    emit: (theme) => handler?.(theme),
    resolveInitial: (theme) => resolveInitial(theme),
  }
}

const settle = () => new Promise<void>((resolve) => setTimeout(resolve))
const scheme = (root: HTMLElement) => root.getAttribute(THEME_ATTRIBUTE)

describe('resolveColorScheme', () => {
  it.each([
    ['light', false, 'light'],
    ['light', true, 'light'],
    ['dark', false, 'dark'],
    ['dark', true, 'dark'],
    [null, false, 'light'],
    [null, true, 'dark'],
  ] as const)('window %s with prefers-dark %s gives %s', (windowTheme, prefersDark, expected) => {
    expect(resolveColorScheme(windowTheme, prefersDark)).toBe(expected)
  })
})

describe('startThemeSync', () => {
  let root: HTMLElement
  const stops: Array<() => void> = []

  beforeEach(() => {
    root = document.createElement('html')
  })

  afterEach(() => {
    stops.splice(0).forEach((stop) => stop())
  })

  const start = (source: ThemeSource): void => {
    stops.push(startThemeSync(root, source))
  }

  it('applies prefers-color-scheme at once, before the window answers', () => {
    const fake = fakeSource(true)
    start(fake.source)
    expect(scheme(root)).toBe('dark')
  })

  it('lets the window theme win over prefers-color-scheme', async () => {
    const fake = fakeSource(true)
    start(fake.source)
    fake.resolveInitial('light')
    await settle()
    expect(scheme(root)).toBe('light')
    fake.query.set(false)
    fake.query.set(true)
    expect(scheme(root)).toBe('light')
  })

  it('follows prefers-color-scheme while the window theme is unknown', async () => {
    const fake = fakeSource(false)
    start(fake.source)
    fake.resolveInitial(null)
    await settle()
    expect(scheme(root)).toBe('light')
    fake.query.set(true)
    expect(scheme(root)).toBe('dark')
  })

  it('follows window theme changes', async () => {
    const fake = fakeSource(false)
    start(fake.source)
    fake.resolveInitial('light')
    await settle()
    fake.emit('dark')
    expect(scheme(root)).toBe('dark')
  })

  it('keeps a change event that arrived before the initial answer', async () => {
    const fake = fakeSource(false)
    start(fake.source)
    await settle()
    fake.emit('dark')
    fake.resolveInitial('light')
    await settle()
    expect(scheme(root)).toBe('dark')
  })

  it('falls back to prefers-color-scheme and reports the code when the window is unavailable', async () => {
    const before = reportedErrors().length
    const query = new FakeQuery(true)
    start({
      prefersDark: query,
      windowTheme: () => Promise.reject(new Error('no window')),
      onWindowThemeChanged: () => {
        throw new Error('no window')
      },
    })
    await settle()
    expect(scheme(root)).toBe('dark')
    expect(reportedErrors().slice(before)).toEqual([{ code: THEME_UNAVAILABLE, component: 'theme' }])
  })

  it('stops listening to both sources', async () => {
    const fake = fakeSource(false)
    start(fake.source)
    fake.resolveInitial(null)
    await settle()
    stops.splice(0).forEach((stop) => stop())
    expect(fake.unlisten).toHaveBeenCalledOnce()
    fake.query.set(true)
    expect(scheme(root)).toBe('light')
  })

  it('releases the window listener that connects after the stop', async () => {
    const fake = fakeSource(false)
    startThemeSync(root, fake.source)()
    await settle()
    expect(fake.unlisten).toHaveBeenCalledOnce()
  })
})
