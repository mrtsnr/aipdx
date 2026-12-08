import { afterEach, describe, expect, it, vi } from 'vitest'
import { DEFAULT_ROUTE, formatRoute, HashRouter, parseHash, type NavigableRoute } from './router.svelte'

const SESSION_ID = '0b6f2c1e-4d3a-4f7b-9c2d-1a2b3c4d5e6f'
const MESSAGE_ID = 'f1e2d3c4-b5a6-4978-8a6b-5c4d3e2f1a0b'
const NOT_FOUND = { name: 'notFound' }

describe('parseHash', () => {
  it.each(['', '#', '#/', '/'])('treats %j as the default page', (hash) => {
    expect(parseHash(hash)).toEqual(DEFAULT_ROUTE)
  })

  it.each(['days', 'projects', 'search', 'usage', 'settings'])('recognises #/%s', (name) => {
    expect(parseHash(`#/${name}`)).toEqual({ name })
  })

  it('reads a session address with and without a message anchor', () => {
    expect(parseHash(`#/session/${SESSION_ID}`)).toEqual({
      name: 'session',
      sessionId: SESSION_ID,
      messageId: null,
    })
    expect(parseHash(`#/session/${SESSION_ID}?msg=${MESSAGE_ID}`)).toEqual({
      name: 'session',
      sessionId: SESSION_ID,
      messageId: MESSAGE_ID,
    })
  })

  it.each([
    ['an unknown page', '#/nope'],
    ['a page in another case', '#/DAYS'],
    ['a trailing slash', '#/days/'],
    ['an extra segment', '#/days/extra'],
    ['a missing leading slash', '#days'],
    ['a session without an id', '#/session'],
    ['a session id that is not a UUID', '#/session/not-a-uuid'],
    ['a session with an extra segment', `#/session/${SESSION_ID}/more`],
    ['a message anchor that is not a UUID', `#/session/${SESSION_ID}?msg=<b>x</b>`],
    ['an empty message anchor', `#/session/${SESSION_ID}?msg=`],
    ['broken percent-encoding', '#/%C3%28'],
    ['a percent-encoded page name', '#/d%61ys'],
    ['the bare session prefix', '#/session/'],
    ['an upper-case session id', `#/session/${SESSION_ID.toUpperCase()}`],
    ['an upper-case message anchor', `#/session/${SESSION_ID}?msg=${MESSAGE_ID.toUpperCase()}`],
    ['a session id with a suffix', `#/session/${SESSION_ID}junk`],
    ['a message anchor with a suffix', `#/session/${SESSION_ID}?msg=${MESSAGE_ID}junk`],
    ['a message anchor with a prefix', `#/session/${SESSION_ID}?msg=junk${MESSAGE_ID}`],
    ['a message anchor with a trailing newline', `#/session/${SESSION_ID}?msg=${MESSAGE_ID}%0A`],
    ['a repeated message anchor', `#/session/${SESSION_ID}?msg=${MESSAGE_ID}&msg=${MESSAGE_ID}`],
    ['a valid anchor followed by another', `#/session/${SESSION_ID}?msg=${MESSAGE_ID}&msg=evil`],
    ['another anchor followed by a valid one', `#/session/${SESSION_ID}?msg=evil&msg=${MESSAGE_ID}`],
    ['a bare message parameter', `#/session/${SESSION_ID}?msg`],
    ['a percent-encoded message anchor', `#/session/${SESSION_ID}?msg=${MESSAGE_ID.replace('-', '%2D')}`],
  ])('maps %s to notFound', (_case, hash) => {
    expect(parseHash(hash)).toEqual(NOT_FOUND)
  })

  it.each(['?x=1', '?msg=<b>x</b>', `?msg=${MESSAGE_ID}`])('opens the page and ignores the query %s', (query) => {
    expect(parseHash(`#/days${query}`)).toEqual({ name: 'days' })
  })

  it('ignores session parameters other than msg, including a percent-encoded msg', () => {
    const session = { name: 'session', sessionId: SESSION_ID, messageId: null }
    expect(parseHash(`#/session/${SESSION_ID}?q=<img>`)).toEqual(session)
    expect(parseHash(`#/session/${SESSION_ID}?%6Dsg=${MESSAGE_ID}`)).toEqual(session)
    expect(parseHash(`#/session/${SESSION_ID}?q=1&msg=${MESSAGE_ID}`)).toEqual({ ...session, messageId: MESSAGE_ID })
  })

  it.each(['constructor', '__proto__', 'toString', 'hasOwnProperty', 'valueOf'])(
    'does not match the prototype key #/%s',
    (key) => {
      expect(parseHash(`#/${key}`)).toEqual(NOT_FOUND)
    },
  )
})

describe('formatRoute', () => {
  const routes: NavigableRoute[] = [
    { name: 'days' },
    { name: 'projects' },
    { name: 'search' },
    { name: 'usage' },
    { name: 'settings' },
    { name: 'session', sessionId: SESSION_ID, messageId: null },
    { name: 'session', sessionId: SESSION_ID, messageId: MESSAGE_ID },
  ]

  it.each(routes)('round-trips %j through parseHash', (route) => {
    expect(parseHash(formatRoute(route))).toEqual(route)
  })

  it('encodes ids that are not UUIDs, so they cannot add path segments or parameters', () => {
    const hash = formatRoute({ name: 'session', sessionId: '../x?msg=1', messageId: 'a&msg=b' })
    expect(hash).toBe('#/session/..%2Fx%3Fmsg%3D1?msg=a%26msg%3Db')
    expect(parseHash(hash)).toEqual(NOT_FOUND)
  })

  it('writes the documented address forms', () => {
    expect(formatRoute({ name: 'usage' })).toBe('#/usage')
    expect(formatRoute({ name: 'session', sessionId: SESSION_ID, messageId: MESSAGE_ID })).toBe(
      `#/session/${SESSION_ID}?msg=${MESSAGE_ID}`,
    )
  })
})

describe('HashRouter', () => {
  const stops: Array<() => void> = []
  const startRouter = (hash: string): HashRouter => {
    window.history.replaceState(null, '', hash === '' ? window.location.pathname : hash)
    const router = new HashRouter(window)
    stops.push(router.start())
    return router
  }

  afterEach(() => {
    stops.splice(0).forEach((stop) => stop())
  })

  it('writes the default page into an empty address without a new history entry', () => {
    const entries = window.history.length
    const router = startRouter('')
    expect(window.location.hash).toBe('#/projects')
    expect(window.history.length).toBe(entries)
    expect(router.current).toEqual(DEFAULT_ROUTE)
  })

  it('leaves an unknown address as it is and reports notFound', () => {
    const router = startRouter('#/nope')
    expect(window.location.hash).toBe('#/nope')
    expect(router.current).toEqual(NOT_FOUND)
  })

  it('follows hashchange events', () => {
    const router = startRouter('#/days')
    window.history.replaceState(null, '', '#/usage')
    window.dispatchEvent(new HashChangeEvent('hashchange'))
    expect(router.current).toEqual({ name: 'usage' })
  })

  it('navigates by changing the address', () => {
    const router = startRouter('#/days')
    router.navigate({ name: 'session', sessionId: SESSION_ID, messageId: MESSAGE_ID })
    expect(window.location.hash).toBe(`#/session/${SESSION_ID}?msg=${MESSAGE_ID}`)
    expect(router.current).toEqual({ name: 'session', sessionId: SESSION_ID, messageId: MESSAGE_ID })
  })

  it('stops following the address after the stop function runs', () => {
    const router = startRouter('#/days')
    stops.splice(0).forEach((stop) => stop())
    window.history.replaceState(null, '', '#/usage')
    window.dispatchEvent(new HashChangeEvent('hashchange'))
    expect(router.current).toEqual({ name: 'days' })
  })
})

describe('the smoke page address', () => {
  afterEach(() => {
    vi.unstubAllEnvs()
    vi.resetModules()
  })

  it('opens the smoke page in development and debug builds', () => {
    expect(parseHash('#/__smoke')).toEqual({ name: 'smoke' })
    expect(formatRoute({ name: 'smoke' })).toBe('#/__smoke')
    expect(parseHash('#/smoke')).toEqual(NOT_FOUND)
  })

  it('is not found in a release build', async () => {
    vi.stubEnv('DEV', false)
    vi.stubEnv('TAURI_ENV_DEBUG', 'false')
    vi.resetModules()
    const release = await import('./router.svelte')
    expect(release.SMOKE_PAGE_ENABLED).toBe(false)
    expect(release.parseHash('#/__smoke')).toEqual(NOT_FOUND)
  })

  it('exists in a debug build of the app', async () => {
    vi.stubEnv('DEV', false)
    vi.stubEnv('TAURI_ENV_DEBUG', 'true')
    vi.resetModules()
    const debug = await import('./router.svelte')
    expect(debug.parseHash('#/__smoke')).toEqual({ name: 'smoke' })
  })
})
