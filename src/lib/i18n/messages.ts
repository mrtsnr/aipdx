/**
 * The single home of user-facing text. Components never contain literal text;
 * they look strings up here by key, so a missing or misspelled key is a type error.
 * Only English ships for now; another locale has to provide every key of `en`.
 */

export const LOCALE = 'en'

/** Plural variants keyed by `Intl.PluralRules` category; `other` is always required. */
export type PluralForms = { readonly other: string } & {
  readonly [category in Exclude<Intl.LDMLPluralRule, 'other'>]?: string
}

export type Dictionary = Readonly<Record<string, string | PluralForms>>

/** Values substituted for `{name}` placeholders. Numbers are formatted for the locale. */
export type MessageParams = Readonly<Record<string, string | number>>

type TextKey<D extends Dictionary> = {
  [K in keyof D]: D[K] extends string ? K : never
}[keyof D] &
  string

type PluralKey<D extends Dictionary> = {
  [K in keyof D]: D[K] extends PluralForms ? K : never
}[keyof D] &
  string

export const en = {
  'route.days': 'Days',
  'route.projects': 'Projects',
  'route.session': 'Session',
  'route.search': 'Search',
  'route.usage': 'Usage',
  'route.settings': 'Settings',
  'route.notFound': 'Page not found',
  'status.label': 'Index status',
  'status.phase.starting': 'Opening the index…',
  'status.phase.scanning': 'Looking for transcripts…',
  'status.phase.indexing': 'Indexing transcripts',
  'status.phase.ready': 'Index ready',
  'status.phase.failed': 'Indexing stopped: {reason}',
  'status.phase.failedPlain': 'Indexing stopped',
  'status.partial': 'Showing what was read so far.',
  'status.progress.label': 'Indexing progress',
  'status.progress.files': {
    one: '{done} of {count} transcript in this run',
    other: '{done} of {count} transcripts in this run',
  },
  'status.readFiles': { one: 'Read {count} transcript in this run', other: 'Read {count} transcripts in this run' },
  'status.dbSize': 'Index size {size}',
  'status.badLines': { one: '{count} line could not be read', other: '{count} lines could not be read' },
  'status.readonly': 'Read-only',
  'status.readonly.hint': 'Another AIPDX window is updating the index; this one only reads it.',
  'status.devBuild': 'Development build',
  'status.unavailable': 'Index status is not available: {reason}',
  'error.kind.index_unavailable': 'the index is still opening',
  'error.kind.index_missing': 'the index has not been created yet',
  'error.kind.index_not_ready': 'another AIPDX window is still preparing the index',
  'error.kind.index_newer_schema': 'the index was made by a newer AIPDX version',
  'error.kind.index_unusable': 'the index cannot be opened',
  'error.kind.index_busy': 'the index is busy; try again in a moment',
  'error.kind.index_corrupt': 'the index file is damaged',
  'error.kind.index_failed': 'reading or writing the index failed',
  'error.kind.index_setup_failed': 'the transcript folders could not be prepared for reading',
  'error.kind.index_crashed': 'indexing hit an unexpected error',
  'error.kind.query_invalid_cursor': 'the list changed while loading; reload it',
  'error.kind.query_invalid_argument': 'the request was not valid',
  'error.kind.query_not_found': 'this session is no longer in the index',
  'error.kind.internal': 'something unexpected went wrong',
  'error.kind.ipc_command_not_found': 'this build does not have that feature yet',
  'error.kind.ipc_not_allowed': 'the app did not allow this request',
  'error.kind.unknown': 'something went wrong',
  'markdown.image.remote': 'Remote image blocked: {host}',
  'markdown.image.embedded': 'Embedded image',
  'markdown.image.unsupported': 'Embedded image not shown: unsupported type or too large',
  'markdown.image.outside': 'Image not shown: it is not part of the transcript',
  'markdown.image.described': '{status}: {description}',
  'format.noValue': 'unknown',
  'format.underOneMinute': 'under 1 min',
} as const satisfies Dictionary

export type MessageKey = TextKey<typeof en>

export type PluralMessageKey = PluralKey<typeof en>

/**
 * Text of the debug smoke page. Only that page imports it, and the page exists only in debug
 * builds, so none of this text ships in a release build.
 */
export const smokeEn = {
  'smoke.title': 'Smoke checks',
  'smoke.running': 'Running checks…',
  'smoke.summary':
    '{pass} passed, {fail} failed, {notRun} not run, {unavailable} unavailable, {info} for information, of {expected} checks.',
  'smoke.verdict.clean': 'Every check ran and none failed.',
  'smoke.verdict.incomplete': 'Not every check passed: see the rows marked FAIL, NOT RUN or UNAVAILABLE.',
  'smoke.column.check': 'Check',
  'smoke.column.status': 'Result',
  'smoke.column.facts': 'Measured',
  'smoke.status.pass': 'PASS',
  'smoke.status.fail': 'FAIL',
  'smoke.status.info': 'INFO',
  'smoke.status.unavailable': 'UNAVAILABLE',
  'smoke.status.notRun': 'NOT RUN',
  'smoke.check.identity': 'Debug identity and data directory (smoke_info)',
  'smoke.check.webkit-version': 'Web engine version',
  'smoke.check.ipc-custom-protocol': 'Commands use the IPC protocol, no postMessage fallback',
  'smoke.check.css-supports': 'CSS feature support (@supports)',
  'smoke.check.markdown-highlight': 'Code is highlighted under the policy, class style sheet applied',
  'smoke.check.markdown-lazy-language': 'A grammar outside the startup set loads later and the block is updated highlighted',
  'smoke.check.markdown-startup-languages': 'Every startup language ends highlighted, with no worker restart',
  'smoke.check.markdown-ready-once': 'Markdown worker says ready and answers each request once, also after a grammar chunk loads',
  'smoke.check.markdown-first-highlight': 'The first TypeScript block comes back plain, its grammar prepares and the block renders highlighted, each within its budget',
  'smoke.check.markdown-language-budgets': 'Every startup language prepares within the language budget and renders again within the block budget',
  'smoke.check.markdown-2000-lines': 'A 2,000-line code block renders highlighted within the block budget',
  'smoke.check.markdown-highlight-limit':
    'Code up to the highlight limit renders highlighted within half the block budget in TypeScript, C++, Rust, Python and JSON',
  'smoke.check.markdown-large-block': 'The first part of a 2,000-line code block is shown at once, plain for its size, with no worker restart',
  'smoke.check.markdown-cancel': 'A cancelled render delivers nothing after the content changes',
  'smoke.check.markdown-reports': 'Markdown checks left no error reports',
  'smoke.check.markdown-long-block-fallback':
    'A long block highlighted on request stays readable past the budget, restarts the worker at most once, and short blocks of its language stay highlighted',
  'smoke.check.page-fetch': 'Page: fetch is refused by the policy',
  'smoke.check.page-xhr': 'Page: XMLHttpRequest is refused by the policy',
  'smoke.check.page-websocket': 'Page: WebSocket is refused by the policy',
  'smoke.check.page-eventsource': 'Page: EventSource is refused by the policy',
  'smoke.check.page-import': 'Page: remote import() is refused by the policy',
  'smoke.check.page-beacon': 'Page: sendBeacon is refused by the policy',
  'smoke.check.page-image': 'Page: remote image is refused by the policy',
  'smoke.check.page-stylesheet': 'Page: remote style sheet is refused by the policy',
  'smoke.check.page-font': 'Page: remote font is refused by the policy',
  'smoke.check.worker-fetch': 'Worker: fetch of a data: and a blob: address is refused by the policy',
  'smoke.check.worker-xhr': 'Worker: XMLHttpRequest of a data: and a blob: address is refused by the policy',
  'smoke.check.worker-websocket':
    'Worker: WebSocket to the closed loopback port is refused by the policy (SecurityError, not a network error)',
  'smoke.check.worker-eventsource':
    'Worker: EventSource of a blob: address and the closed loopback port is refused by the policy (SecurityError)',
  'smoke.check.worker-import': 'Worker: import() of a data: and a blob: module is refused by the policy',
  'smoke.check.worker-nested-worker': 'Worker: a blob: worker started from the worker is refused by the policy',
  'smoke.check.inline-script': 'Inline script does not run',
  'smoke.check.inline-handler': 'Inline event handler does not run',
  'smoke.check.eval': 'eval is refused',
  'smoke.check.function-constructor': 'new Function is refused',
  'smoke.check.sanitizer-mxss': 'Mutation XSS candidates stay inert in the live document',
  'smoke.check.sanitizer-links': 'Link targets end up as in-page fragments or https addresses',
  'smoke.check.virtual-list-fps': 'A 10,000-row virtual list scrolls at 55 frames per second or more',
  'smoke.check.worker-budget-restart': 'A worker past the block budget is terminated and started again',
  'smoke.check.window-open': 'A new window asked for from a real click is refused (needs the button below the title)',
  'smoke.check.cross-origin-navigation': 'Navigation away from the app (about:blank) is refused and the page stays',
  'smoke.manual.title': 'Checks that need a click',
  'smoke.manual.hint': 'Click the button once. The app must refuse the window: the row passes when no window opens.',
  'smoke.manual.windowOpen': 'Ask for a new window',
  'smoke.shortcuts.title': 'Keyboard shortcut conflicts (this engine)',
  'smoke.shortcuts.hint': 'Press each shortcut while this page has focus.',
  'smoke.column.shortcut': 'Shortcut',
  'smoke.column.observed': 'Observed',
  'smoke.shortcut.waiting': 'Not pressed yet',
  'smoke.shortcut.received': 'Reaches the page',
  'smoke.shortcut.conflict': 'Engine acted on it',
  'smoke.list.title': 'Virtual list used by the frame rate check',
} as const satisfies Dictionary

export type SmokeMessageKey = TextKey<typeof smokeEn>

const PLACEHOLDER = /\{(\w+)\}/g

export interface Translator<D extends Dictionary> {
  /** Text for `key` with its placeholders filled from `params`. */
  t(key: TextKey<D>, params?: MessageParams): string
  /** Plural variant of `key` for `count`; `{count}` is filled with the formatted number. */
  plural(key: PluralKey<D>, count: number, params?: MessageParams): string
}

/** Builds lookups bound to one dictionary and locale. */
export function createTranslator<D extends Dictionary>(dictionary: D, locale: string): Translator<D> {
  const pluralRules = new Intl.PluralRules(locale)
  const numberFormat = new Intl.NumberFormat(locale)
  const fill = (template: string, params: MessageParams): string =>
    template.replace(PLACEHOLDER, (placeholder, name: string) => {
      if (!Object.hasOwn(params, name)) return placeholder
      const value = params[name]
      return typeof value === 'number' ? numberFormat.format(value) : value
    })
  // Own-property lookup only: a key such as "constructor" must not reach Object.prototype.
  const entry = (key: string): string | PluralForms | undefined =>
    Object.hasOwn(dictionary, key) ? dictionary[key] : undefined

  return {
    t(key, params = {}) {
      const value = entry(key)
      return typeof value === 'string' ? fill(value, params) : key
    },
    plural(key, count, params = {}) {
      const value = entry(key)
      if (value === undefined || typeof value === 'string') return key
      const form = value[pluralRules.select(count)] ?? value.other
      return fill(form, { ...params, count })
    },
  }
}

export const { t, plural } = createTranslator(en, LOCALE)
