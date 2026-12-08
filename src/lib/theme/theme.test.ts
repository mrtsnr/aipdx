import type { Theme } from '@tauri-apps/api/window'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { reportedErrors } from '../ipc'
import { startThemeSync, THEME_ATTRIBUTE, THEME_UNAVAILABLE, type ThemeSource } from './theme'

interface FakeWindowTheme {
  readonly source: ThemeSource
  readonly unlisten: ReturnType<typeof vi.fn>
  emit(theme: Theme): void
  resolveInitial(theme: Theme | null): void
}

function fakeSource(): FakeWindowTheme {
  const unlisten = vi.fn()
  let handler: ((theme: Theme) => void) | null = null
  let resolveInitial: (theme: Theme | null) => void = () => {}
  const initial = new Promise<Theme | null>((resolve) => {
    resolveInitial = resolve
  })
  return {
    unlisten,
    source: {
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
  const scheme = (): string | null => root.getAttribute(THEME_ATTRIBUTE)

  it('leaves the scheme to the stylesheet until the window answers', async () => {
    const fake = fakeSource()
    start(fake.source)
    await settle()
    expect(scheme()).toBeNull()
  })

  it.each(['light', 'dark'] as const)('applies the %s window theme', async (theme) => {
    const fake = fakeSource()
    start(fake.source)
    fake.resolveInitial(theme)
    await settle()
    expect(scheme()).toBe(theme)
  })

  it('leaves the scheme to the stylesheet when the window reports no theme', async () => {
    const fake = fakeSource()
    root.setAttribute(THEME_ATTRIBUTE, 'dark')
    start(fake.source)
    fake.resolveInitial(null)
    await settle()
    expect(scheme()).toBeNull()
  })

  it('follows window theme changes', async () => {
    const fake = fakeSource()
    start(fake.source)
    fake.resolveInitial('light')
    await settle()
    fake.emit('dark')
    expect(scheme()).toBe('dark')
  })

  it('keeps a change event that arrived before the initial answer', async () => {
    const fake = fakeSource()
    start(fake.source)
    await settle()
    fake.emit('dark')
    fake.resolveInitial('light')
    await settle()
    expect(scheme()).toBe('dark')
  })

  it('leaves the scheme to the stylesheet and reports the code when the window is unavailable', async () => {
    const before = reportedErrors().length
    start({
      windowTheme: () => Promise.reject(new Error('no window')),
      onWindowThemeChanged: () => {
        throw new Error('no window')
      },
    })
    await settle()
    expect(scheme()).toBeNull()
    expect(reportedErrors().slice(before)).toEqual([{ code: THEME_UNAVAILABLE, component: 'theme' }])
  })

  it('stops listening to the window', async () => {
    const fake = fakeSource()
    start(fake.source)
    fake.resolveInitial('light')
    await settle()
    stops.splice(0).forEach((stop) => stop())
    expect(fake.unlisten).toHaveBeenCalledOnce()
  })

  it('ignores the initial answer that arrives after the stop', async () => {
    const fake = fakeSource()
    start(fake.source)
    await settle()
    stops.splice(0).forEach((stop) => stop())
    fake.resolveInitial('dark')
    await settle()
    expect(scheme()).toBeNull()
  })

  it('releases the window listener that connects after the stop', async () => {
    const fake = fakeSource()
    startThemeSync(root, fake.source)()
    await settle()
    expect(fake.unlisten).toHaveBeenCalledOnce()
  })
})
