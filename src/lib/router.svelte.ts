/**
 * Hash router. The address is the only navigation state: `#/<page>` for top-level
 * pages and `#/session/<id>?msg=<uuid>` for a transcript opened at a message.
 *
 * Path segments and query parameters are both compared as written: nothing is
 * percent-decoded and `+` stays `+`. Ids are lower-case UUIDs, the form the backend uses;
 * any other spelling is not found. Page addresses ignore their query, and a session address
 * ignores parameters other than `msg`; a repeated `msg` makes the address not found.
 *
 * `#/__smoke` exists only in debug and development builds; elsewhere it is not found, and the
 * check below folds to `false` at build time so release bundles carry neither route nor page.
 */

/** Top-level pages, each reached at `#/<name>`. */
const PAGE_NAMES = ['days', 'projects', 'search', 'usage', 'settings'] as const

type PageName = (typeof PAGE_NAMES)[number]

/** True in debug builds of the app and under the development server. */
export const SMOKE_PAGE_ENABLED: boolean = import.meta.env.TAURI_ENV_DEBUG === 'true' || import.meta.env.DEV

export type Route =
  | { readonly name: PageName }
  | { readonly name: 'session'; readonly sessionId: string; readonly messageId: string | null }
  | { readonly name: 'smoke' }
  | { readonly name: 'notFound' }

export type RouteName = Route['name']

/** Routes that have an address; `notFound` only describes an address that matched nothing. */
export type NavigableRoute = Exclude<Route, { readonly name: 'notFound' }>

export const DEFAULT_ROUTE: NavigableRoute = { name: 'projects' }

const NOT_FOUND: Route = { name: 'notFound' }
const HASH_PREFIX = '#'
const PATH_SEPARATOR = '/'
const QUERY_SEPARATOR = '?'
const PARAM_SEPARATOR = '&'
const VALUE_SEPARATOR = '='
const SESSION_SEGMENT = 'session'
const SMOKE_SEGMENT = '__smoke'
const SMOKE_ROUTE: NavigableRoute = { name: 'smoke' }
const MESSAGE_PARAM = 'msg'
const UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/

// A Map, not an object literal: an address like "#/constructor" must not match a prototype key.
const PAGES: ReadonlyMap<string, NavigableRoute> = new Map(PAGE_NAMES.map((name) => [name, { name }]))

/** Maps a `location.hash` value to a route. An empty hash means the default page. */
export function parseHash(hash: string): Route {
  if (isEmptyAddress(hash)) return DEFAULT_ROUTE
  const address = stripHashPrefix(hash)
  if (!address.startsWith(PATH_SEPARATOR)) return NOT_FOUND

  const queryStart = address.indexOf(QUERY_SEPARATOR)
  const path = queryStart === -1 ? address : address.slice(0, queryStart)
  const query = queryStart === -1 ? '' : address.slice(queryStart + 1)
  const [first, ...rest] = path.slice(PATH_SEPARATOR.length).split(PATH_SEPARATOR)
  if (rest.length === 0 && SMOKE_PAGE_ENABLED && first === SMOKE_SEGMENT) return SMOKE_ROUTE
  if (rest.length === 0) return PAGES.get(first) ?? NOT_FOUND
  if (first === SESSION_SEGMENT && rest.length === 1) return parseSession(rest[0], query)
  return NOT_FOUND
}

/** The `location.hash` value that leads to `route`. */
export function formatRoute(route: NavigableRoute): string {
  if (SMOKE_PAGE_ENABLED && route.name === SMOKE_ROUTE.name) return `${HASH_PREFIX}${PATH_SEPARATOR}${SMOKE_SEGMENT}`
  if (route.name !== SESSION_SEGMENT) return `${HASH_PREFIX}${PATH_SEPARATOR}${route.name}`
  const path = `${HASH_PREFIX}${PATH_SEPARATOR}${SESSION_SEGMENT}${PATH_SEPARATOR}${encodeURIComponent(route.sessionId)}`
  if (route.messageId === null) return path
  return `${path}${QUERY_SEPARATOR}${MESSAGE_PARAM}${VALUE_SEPARATOR}${encodeURIComponent(route.messageId)}`
}

export class HashRouter {
  #route: Route = $state.raw(DEFAULT_ROUTE)
  readonly #window: Window

  constructor(win: Window) {
    this.#window = win
  }

  /** The route for the current address; reactive. */
  get current(): Route {
    return this.#route
  }

  /** Follows the address from now on; returns the function that stops following it. */
  start(): () => void {
    const onHashChange = (): void => this.#sync()
    this.#window.addEventListener('hashchange', onHashChange)
    this.#sync()
    return () => this.#window.removeEventListener('hashchange', onHashChange)
  }

  /** Moves to `route` as a new history entry. */
  navigate(route: NavigableRoute): void {
    this.#window.location.hash = formatRoute(route)
    this.#sync()
  }

  #sync(): void {
    const { hash } = this.#window.location
    // Spell out the default page in the address instead of adding a history entry for it.
    if (isEmptyAddress(hash)) {
      this.#window.history.replaceState(this.#window.history.state, '', formatRoute(DEFAULT_ROUTE))
    }
    this.#route = parseHash(hash)
  }
}

export const router = new HashRouter(window)

function stripHashPrefix(hash: string): string {
  return hash.startsWith(HASH_PREFIX) ? hash.slice(HASH_PREFIX.length) : hash
}

function isEmptyAddress(hash: string): boolean {
  const address = stripHashPrefix(hash)
  return address === '' || address === PATH_SEPARATOR
}

function parseSession(sessionId: string, query: string): Route {
  if (!UUID.test(sessionId)) return NOT_FOUND
  const anchors = paramValues(query, MESSAGE_PARAM)
  if (anchors.length > 1) return NOT_FOUND
  const messageId = anchors[0] ?? null
  if (messageId !== null && !UUID.test(messageId)) return NOT_FOUND
  return { name: SESSION_SEGMENT, sessionId, messageId }
}

/** Every value of the parameter `name` in `query`, as written; a bare name has the empty value. */
function paramValues(query: string, name: string): string[] {
  if (query === '') return []
  return query
    .split(PARAM_SEPARATOR)
    .map((param) => {
      const valueStart = param.indexOf(VALUE_SEPARATOR)
      return valueStart === -1 ? [param, ''] : [param.slice(0, valueStart), param.slice(valueStart + 1)]
    })
    .filter(([paramName]) => paramName === name)
    .map(([, value]) => value)
}
