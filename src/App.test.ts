import { render, screen } from '@testing-library/svelte'
import { flushSync } from 'svelte'
import { describe, expect, it, vi } from 'vitest'
import App from './App.svelte'
import { t } from './lib/i18n/messages'
import { router } from './lib/router.svelte'

const showAddress = (hash: string): void => {
  window.history.replaceState(null, '', hash === '' ? window.location.pathname : hash)
}

const heading = (): string | null => screen.getByRole('heading', { level: 1 }).textContent

describe('App', () => {
  it('opens the default page for an empty address', () => {
    showAddress('')
    render(App)
    expect(heading()).toBe(t('route.projects'))
    expect(window.location.hash).toBe('#/projects')
  })

  it('shows the page named by the address', () => {
    showAddress('#/usage')
    render(App)
    expect(heading()).toBe(t('route.usage'))
  })

  it('shows the not-found page for an unknown address', () => {
    showAddress('#/no-such-page')
    render(App)
    expect(heading()).toBe(t('route.notFound'))
  })

  it('updates when the address changes', () => {
    showAddress('#/days')
    render(App)
    router.navigate({ name: 'settings' })
    flushSync()
    expect(heading()).toBe(t('route.settings'))
    showAddress('#/search')
    window.dispatchEvent(new HashChangeEvent('hashchange'))
    flushSync()
    expect(heading()).toBe(t('route.search'))
  })

  it('stops following the address when it is removed', () => {
    const added = vi.spyOn(window, 'addEventListener')
    const removed = vi.spyOn(window, 'removeEventListener')
    const hashListeners = (spy: typeof added) =>
      spy.mock.calls.filter(([type]) => type === 'hashchange').map(([, listener]) => listener)
    showAddress('#/days')
    const { unmount } = render(App)
    expect(hashListeners(added)).toHaveLength(1)
    unmount()
    expect(hashListeners(removed)).toEqual(hashListeners(added))
  })
})
