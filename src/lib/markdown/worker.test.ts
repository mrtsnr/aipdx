import { afterEach, beforeEach, expect, it, vi } from 'vitest'
import { NO_HIGHLIGHT_LIMIT, type WorkerMessage } from './protocol'

// The worker entry talks to its global scope; stand-ins record what it does.
type MessageListener = (event: { data: unknown }) => void
type EventListener = (event: Event) => void

// The entry starts once per scope and marks the scope under this registered key.
const STARTED = Symbol.for('aipdx.markdown-worker.started')

let onMessage: MessageListener | undefined
let listenerCount: number
let scopeListeners: Map<string, EventListener>
let posted: WorkerMessage[]

// Each test talks to a worker started for it, so a grammar one test prepares is not prepared in another.
beforeEach(async () => {
  onMessage = undefined
  listenerCount = 0
  scopeListeners = new Map()
  posted = []
  vi.stubGlobal('addEventListener', (type: string, listener: MessageListener & EventListener) => {
    listenerCount += 1
    if (type === 'message') onMessage = listener
    else scopeListeners.set(type, listener)
  })
  vi.stubGlobal('postMessage', (message: WorkerMessage) => {
    posted.push(message)
  })
  vi.resetModules()
  await import('./worker')
  await vi.waitFor(() => expect(posted).toHaveLength(1))
})

afterEach(() => {
  Reflect.deleteProperty(globalThis, STARTED)
  vi.unstubAllGlobals()
})

const highlightLimit = NO_HIGHLIGHT_LIMIT
const sourceLimit = 65_536
const lineBreaks = false

function send(data: unknown): void {
  if (onMessage === undefined) throw new Error('worker did not listen for messages')
  onMessage({ data })
}

it('announces readiness once Shiki has loaded', () => {
  expect(posted[0]).toEqual({ type: 'ready', highlighting: true })
})

it('renders a language plain until it is prepared, then highlighted', async () => {
  const markdown = '**a**\n\n```json\n{"a": 1}\n```'
  send({ type: 'render', id: 7, markdown, highlightLimit, sourceLimit, lineBreaks })
  await vi.waitFor(() => expect(posted.at(-1)).toMatchObject({ id: 7 }))
  expect(posted.at(-1)).toEqual({
    type: 'result',
    id: 7,
    html: '<p><strong>a</strong></p>\n<pre><code class="language-json">{&quot;a&quot;: 1}\n</code></pre>\n',
    css: '',
    errors: [],
    missingLanguages: ['json'],
    oversizedCode: 0,
    restStart: null,
    restPrefix: '',
  })
  send({ type: 'prepare', id: 8, language: 'json' })
  await vi.waitFor(() => expect(posted.at(-1)).toEqual({ type: 'prepared', id: 8, ready: true }))
  send({ type: 'render', id: 9, markdown, highlightLimit, sourceLimit, lineBreaks })
  await vi.waitFor(() => expect(posted.at(-1)).toMatchObject({ id: 9 }))
  const answer = posted.at(-1)
  expect(answer).toMatchObject({ type: 'result', errors: [], missingLanguages: [] })
  if (answer?.type !== 'result') throw new Error('expected a result')
  expect(answer.html).toMatch(/^<p><strong>a<\/strong><\/p>\n<pre class="shiki /u)
  expect(answer.css).toMatch(/^\.__shiki_/u)
})

it('leaves code past the limit of the request plain, even in a prepared language', async () => {
  const markdown = '```json\n{"a": 1}\n```'
  send({ type: 'prepare', id: 17, language: 'json' })
  await vi.waitFor(() => expect(posted.at(-1)).toEqual({ type: 'prepared', id: 17, ready: true }))
  send({ type: 'render', id: 14, markdown, highlightLimit: { lines: 1, length: '{"a": 1}\n'.length }, sourceLimit, lineBreaks })
  await vi.waitFor(() => expect(posted.at(-1)).toMatchObject({ id: 14 }))
  expect(posted.at(-1)).toMatchObject({ type: 'result', oversizedCode: 0, html: expect.stringMatching(/^<pre class="shiki /u) })
  send({ type: 'render', id: 15, markdown, highlightLimit: { lines: 0, length: 0 }, sourceLimit, lineBreaks })
  await vi.waitFor(() => expect(posted.at(-1)).toMatchObject({ id: 15 }))
  expect(posted.at(-1)).toEqual({
    type: 'result',
    id: 15,
    html: '<pre><code class="language-json">{&quot;a&quot;: 1}\n</code></pre>\n',
    css: '',
    errors: [],
    missingLanguages: [],
    oversizedCode: 1,
    restStart: null,
    restPrefix: '',
  })
})

it('renders a source past the limit of the request in part and tells where the rest begins', async () => {
  send({ type: 'render', id: 18, markdown: 'one\n\ntwo\n\nthree', highlightLimit, sourceLimit: 10, lineBreaks })
  await vi.waitFor(() => expect(posted.at(-1)).toMatchObject({ id: 18 }))
  expect(posted.at(-1)).toMatchObject({ type: 'result', html: '<p>one</p>\n<p>two</p>\n', restStart: 10, restPrefix: '' })
  send({ type: 'render', id: 19, markdown: '~~~ts\nlet a\nlet b\n~~~', highlightLimit, sourceLimit: 14, lineBreaks })
  await vi.waitFor(() => expect(posted.at(-1)).toMatchObject({ id: 19 }))
  expect(posted.at(-1)).toMatchObject({ type: 'result', restStart: 12, restPrefix: '~~~ts\n' })
})

it('keeps single line breaks for the request that asks for them', async () => {
  send({ type: 'render', id: 21, markdown: 'a\nb', highlightLimit, sourceLimit, lineBreaks: true })
  await vi.waitFor(() => expect(posted.at(-1)).toMatchObject({ id: 21, html: '<p>a<br>\nb</p>\n' }))
  send({ type: 'render', id: 22, markdown: 'a\nb', highlightLimit, sourceLimit, lineBreaks })
  await vi.waitFor(() => expect(posted.at(-1)).toMatchObject({ id: 22, html: '<p>a\nb</p>\n' }))
})

it('prepares a lazily loaded grammar and refuses a name without one', async () => {
  send({ type: 'prepare', id: 10, language: 'zig' })
  await vi.waitFor(() => expect(posted.at(-1)).toEqual({ type: 'prepared', id: 10, ready: true }))
  send({ type: 'prepare', id: 11, language: 'no-such-language' })
  await vi.waitFor(() => expect(posted.at(-1)).toEqual({ type: 'prepared', id: 11, ready: false }))
})

it('ignores anything that is not a known request', async () => {
  const before = posted.length
  send({ type: 'render', id: 'x', markdown: 'a', highlightLimit, sourceLimit, lineBreaks })
  send({ type: 'render', id: 16, markdown: 'a', highlightLimit })
  send({ type: 'prepare', id: 12, language: 'Zig' })
  send('render')
  send({ type: 'render', id: 13, markdown: 'b', highlightLimit, sourceLimit, lineBreaks })
  await vi.waitFor(() => expect(posted).toHaveLength(before + 1))
  expect(posted.at(-1)).toMatchObject({ type: 'result', id: 13 })
})

it.each(['error', 'unhandledrejection', 'messageerror'])(
  'keeps a %s event out of the console and tells the main thread by code only',
  (type) => {
    const listener = scopeListeners.get(type)
    if (listener === undefined) throw new Error(`worker did not listen for ${type}`)
    const event = new Event(type, { cancelable: true })
    listener(event)
    expect(event.defaultPrevented).toBe(true)
    expect(posted.at(-1)).toEqual({ type: 'crashed' })
  },
)

it('starts once even when the module is evaluated again', async () => {
  const listeners = listenerCount
  const before = posted.length
  vi.resetModules()
  await import('./worker')
  send({ type: 'render', id: 20, markdown: 'again', highlightLimit, sourceLimit, lineBreaks })
  await vi.waitFor(() => expect(posted).toHaveLength(before + 1))
  expect(posted.at(-1)).toMatchObject({ type: 'result', id: 20 })
  expect(posted.filter((message) => message.type === 'ready')).toHaveLength(1)
  expect(listenerCount).toBe(listeners)
})
