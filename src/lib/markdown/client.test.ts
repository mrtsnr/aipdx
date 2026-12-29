import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { reportError } from '../ipc'
import {
  BLOCK_BUDGET_MS,
  DEFAULT_HIGHLIGHT_LIMIT,
  LANGUAGE_BUDGET_MS,
  MARKDOWN_ERRORS,
  MAX_FAILED_STARTS,
  MAX_RENDERED_SOURCE,
  MAX_SESSION_OVERRUNS,
  MAX_WORKER_CSS_LENGTH,
  MAX_WORKER_HTML_LENGTH,
  MAX_WORKER_TAGS,
  MarkdownClient,
  NO_HIGHLIGHT_LIMIT,
  WORKER_START_BUDGET_MS,
  type MarkdownWorker,
  type RenderedMarkdown,
} from './client'
import { createShikiHighlighter, type CodeHighlighter } from './highlighter'
import type { WorkerRequest } from './protocol'
import { createMarkdownRenderer } from './renderer'
import { ShikiStyleSheet, type StyleSheetHost } from './styles'

vi.mock('../ipc', async (importOriginal) => ({
  ...(await importOriginal<typeof import('../ipc')>()),
  reportError: vi.fn(),
}))

const CANARY = 'canary-transcript-text-7f3a'
/** The limit on the source every request carries. */
const sourceLimit = MAX_RENDERED_SOURCE
/** The fields of a result that covers its whole source. */
const WHOLE = { restStart: null, restPrefix: '' }

/** Worker HTML the sanitizer throws on, as DOMPurify can when a node cannot be removed; other HTML is cleaned. */
const UNCLEANABLE = vi.hoisted(() => '<p>uncleanable</p>')

vi.mock('./sanitize', async (importOriginal) => {
  const actual = await importOriginal<typeof import('./sanitize')>()
  return {
    ...actual,
    sanitizeMarkdown: (html: string) => {
      if (html === UNCLEANABLE) throw new Error(CANARY)
      return actual.sanitizeMarkdown(html)
    },
  }
})

type Listener = (event: Event) => void

class FakeWorker implements MarkdownWorker {
  readonly posted: WorkerRequest[] = []
  terminated = false
  readonly #listeners = new Map<string, Listener[]>()

  postMessage(message: WorkerRequest): void {
    this.posted.push(message)
  }

  terminate(): void {
    this.terminated = true
  }

  addEventListener(type: 'message', listener: (event: MessageEvent<unknown>) => void): void
  addEventListener(type: 'error' | 'messageerror', listener: Listener): void
  addEventListener(type: string, listener: Listener | ((event: MessageEvent<unknown>) => void)): void {
    this.#listeners.set(type, [...(this.#listeners.get(type) ?? []), listener as Listener])
  }

  send(data: unknown): void {
    this.#dispatch('message', new MessageEvent('message', { data }))
  }

  ready(highlighting = true): void {
    this.send({ type: 'ready', highlighting })
  }

  /** Answers the last request with a render result. */
  answer(html: string, css = '', errors: string[] = [], missingLanguages: string[] = [], oversizedCode = 0): void {
    this.send({ type: 'result', ...WHOLE, id: this.posted.at(-1)?.id, html, css, errors, missingLanguages, oversizedCode })
  }

  /** Answers the last request with the HTML of the source up to `restStart`. */
  answerPart(html: string, restStart: number, restPrefix = '', missingLanguages: string[] = []): void {
    this.send({ type: 'result', id: this.posted.at(-1)?.id, html, css: '', errors: [], missingLanguages, oversizedCode: 0, restStart, restPrefix })
  }

  /** Answers the last request as a preparation. */
  prepared(ready = true): void {
    this.send({ type: 'prepared', id: this.posted.at(-1)?.id, ready })
  }

  crash(): ErrorEvent {
    const event = new ErrorEvent('error', { message: `Uncaught Error: ${CANARY}`, cancelable: true })
    this.#dispatch('error', event)
    return event
  }

  #dispatch(type: string, event: Event): void {
    for (const listener of this.#listeners.get(type) ?? []) listener(event)
  }
}

/** The requests a worker got, in short form: `render <markdown>` or `prepare <language>`. */
function requests(worker: FakeWorker): string[] {
  return worker.posted.map((request) =>
    request.type === 'render' ? `render ${request.markdown}` : `prepare ${request.language}`,
  )
}

let workers: FakeWorker[]
let host: StyleSheetHost

function createClient(): MarkdownClient {
  return new MarkdownClient({
    createWorker: () => {
      const worker = new FakeWorker()
      workers.push(worker)
      return worker
    },
    styles: new ShikiStyleSheet(host),
  })
}

function reportedCodes(): string[] {
  return vi.mocked(reportError).mock.calls.map(([report]) => report.code)
}

beforeEach(() => {
  workers = []
  host = { adoptedStyleSheets: [] }
  vi.mocked(reportError).mockClear()
  vi.useFakeTimers()
})

afterEach(() => {
  vi.useRealTimers()
})

describe('MarkdownClient: queue', () => {
  it('waits for the worker to be ready, then sends one block at a time', async () => {
    const client = createClient()
    const first = client.render('# one')
    const second = client.render('two')
    const [worker] = workers
    expect(worker.posted).toEqual([])
    worker.ready()
    expect(worker.posted).toEqual([{ type: 'render', id: 1, markdown: '# one', highlightLimit: DEFAULT_HIGHLIGHT_LIMIT, sourceLimit, lineBreaks: false }])
    worker.answer('<h1>one</h1>')
    expect(worker.posted).toHaveLength(2)
    worker.answer('<p>two</p>')
    await expect(first).resolves.toEqual({ kind: 'html', html: '<h1>one</h1>' })
    await expect(second).resolves.toEqual({ kind: 'html', html: '<p>two</p>' })
    expect(workers).toHaveLength(1)
  })

  it('sanitizes worker HTML before handing it out', async () => {
    const client = createClient()
    const result = client.render('x')
    workers[0].ready()
    workers[0].answer('<p onclick="alert(1)">x<img src="https://evil.example/x.png"><a href="javascript:alert(1)">l</a></p>')
    await expect(result).resolves.toEqual({
      kind: 'html',
      html: '<p>x<span class="markdown-image">Remote image blocked: evil.example</span><a>l</a></p>',
    })
  })

  it('adopts the class CSS of a result', async () => {
    const client = createClient()
    const result = client.render('x')
    workers[0].ready()
    workers[0].answer('<pre class="shiki" tabindex="0"></pre>', '.__shiki_a{--shiki-light:#000;--shiki-dark:#fff}')
    await result
    expect(host.adoptedStyleSheets).toHaveLength(1)
  })

  it('reports rejected CSS but still renders the block', async () => {
    const client = createClient()
    const result = client.render('x')
    workers[0].ready()
    workers[0].answer('<p>x</p>', 'body{background:url(https://evil.example/)}')
    await expect(result).resolves.toEqual({ kind: 'html', html: '<p>x</p>' })
    expect(host.adoptedStyleSheets).toHaveLength(0)
    expect(reportedCodes()).toEqual([MARKDOWN_ERRORS.styleRejected])
  })

  it('reports worker error codes with the markdown component', async () => {
    const client = createClient()
    const result = client.render('x')
    workers[0].ready(false)
    workers[0].answer('<p>x</p>', '', ['highlight_failed'])
    await result
    expect(vi.mocked(reportError).mock.calls).toEqual([
      [{ code: MARKDOWN_ERRORS.highlighterUnavailable, component: 'markdown' }],
      [{ code: MARKDOWN_ERRORS.highlightFailed, component: 'markdown' }],
    ])
  })

  it('shows a block as text when the worker could not render it', async () => {
    const client = createClient()
    const result = client.render('# a')
    workers[0].ready()
    workers[0].send({ type: 'failed', id: 1 })
    await expect(result).resolves.toEqual({ kind: 'text', text: '# a' })
    expect(reportedCodes()).toEqual([MARKDOWN_ERRORS.renderFailed])
  })

  it('ignores malformed messages and answers for another block', async () => {
    const client = createClient()
    const result = client.render('a')
    const [worker] = workers
    worker.ready()
    worker.send({ type: 'result', ...WHOLE, id: 99, html: '<p>wrong</p>', css: '', errors: [], missingLanguages: [], oversizedCode: 0 })
    worker.send({ type: 'result', ...WHOLE, id: 1, html: '<p>x</p>', css: '', errors: [CANARY], missingLanguages: [], oversizedCode: 0 })
    worker.send(CANARY)
    worker.ready()
    worker.answer('<p>right</p>')
    await expect(result).resolves.toEqual({ kind: 'html', html: '<p>right</p>' })
    expect(reportedCodes()).toEqual(Array(4).fill(MARKDOWN_ERRORS.unexpectedMessage))
  })

  it('shows a block as text when the answer to it is of the wrong kind', async () => {
    const client = createClient()
    const result = client.render('# a')
    workers[0].ready()
    workers[0].prepared()
    await expect(result).resolves.toEqual({ kind: 'text', text: '# a' })
    expect(reportedCodes()).toEqual([MARKDOWN_ERRORS.unexpectedMessage])
  })
})

describe('MarkdownClient: a block whose HTML cannot be cleaned', () => {
  const PENDING = 'pending' as const

  /** The result once every settled promise has run, or `PENDING`; a promise left hanging fails at once. */
  async function resultNow(result: Promise<RenderedMarkdown>): Promise<RenderedMarkdown | typeof PENDING> {
    await vi.advanceTimersByTimeAsync(0)
    return Promise.race([result, Promise.resolve(PENDING)])
  }

  it('shows the block as text and goes on with the next one', async () => {
    const client = createClient()
    const failing = client.render('# a')
    const next = client.render('b')
    const [worker] = workers
    worker.ready()
    expect.soft(() => worker.answer(UNCLEANABLE)).not.toThrow()
    expect.soft(await resultNow(failing)).toEqual({ kind: 'text', text: '# a' })
    expect.soft(requests(worker)).toEqual(['render # a', 'render b'])
    worker.answer('<p>b</p>')
    expect(await resultNow(next)).toEqual({ kind: 'html', html: '<p>b</p>' })
    expect(workers).toHaveLength(1)
  })

  it('reports a code and nothing of the error', async () => {
    const consoleError = vi.spyOn(console, 'error')
    const client = createClient()
    const result = client.render(CANARY)
    workers[0].ready()
    workers[0].answer(UNCLEANABLE)
    expect(await resultNow(result)).toEqual({ kind: 'text', text: CANARY })
    expect(vi.mocked(reportError).mock.calls).toEqual([[{ code: MARKDOWN_ERRORS.sanitizeFailed, component: 'markdown' }]])
    expect(consoleError).not.toHaveBeenCalled()
  })

  it('prepares no language for the block', async () => {
    const client = createClient()
    const result = client.render('code', { onUpdate: vi.fn() })
    workers[0].ready()
    workers[0].answer(UNCLEANABLE, '', [], ['zig'])
    expect(await resultNow(result)).toEqual({ kind: 'text', text: 'code' })
    expect(requests(workers[0])).toEqual(['render code'])
  })

  it('keeps the first version when only the render again cannot be cleaned, and goes on', async () => {
    const client = createClient()
    const onUpdate = vi.fn()
    const result = client.render('code', { onUpdate })
    const [worker] = workers
    worker.ready()
    worker.answer('<p>code</p>', '', [], ['zig'])
    worker.prepared()
    const next = client.render('b')
    worker.answer(UNCLEANABLE)
    expect(requests(worker)).toEqual(['render code', 'prepare zig', 'render code', 'render b'])
    worker.answer('<p>b</p>')
    expect(await resultNow(result)).toEqual({ kind: 'html', html: '<p>code</p>' })
    expect(await resultNow(next)).toEqual({ kind: 'html', html: '<p>b</p>' })
    expect(onUpdate).not.toHaveBeenCalled()
  })
})

describe('MarkdownClient: errors outside the pipeline', () => {
  const COLOURS = '.__shiki_a{--shiki-light:#000;--shiki-dark:#fff}'

  it('shows a block without colours when its style sheet throws, and goes on with the next one', async () => {
    const consoleError = vi.spyOn(console, 'error')
    const replaceSync = vi.spyOn(CSSStyleSheet.prototype, 'replaceSync').mockImplementationOnce(() => {
      throw new Error(CANARY)
    })
    const client = createClient()
    const first = client.render('a')
    const next = client.render('b')
    const [worker] = workers
    worker.ready()
    expect(() => worker.answer('<p>a</p>', COLOURS)).not.toThrow()
    expect(requests(worker)).toEqual(['render a', 'render b'])
    expect(vi.mocked(reportError).mock.calls).toEqual([[{ code: MARKDOWN_ERRORS.styleRejected, component: 'markdown' }]])
    worker.answer('<p>b</p>', COLOURS)
    await expect(first).resolves.toEqual({ kind: 'html', html: '<p>a</p>' })
    await expect(next).resolves.toEqual({ kind: 'html', html: '<p>b</p>' })
    // The rules that got lost with the error come with the next block that has them.
    expect(host.adoptedStyleSheets.flatMap((sheet) => [...sheet.cssRules])).toHaveLength(1)
    expect(reportedCodes()).toHaveLength(1)
    expect(consoleError).not.toHaveBeenCalled()
    replaceSync.mockRestore()
  })

  it('goes on with the next block when onUpdate throws, and reports only a code', async () => {
    const consoleError = vi.spyOn(console, 'error')
    const client = createClient()
    const onUpdate = vi.fn(() => {
      throw new Error(CANARY)
    })
    void client.render('code', { onUpdate })
    const [worker] = workers
    worker.ready()
    worker.answer('<p>code</p>', '', [], ['zig'])
    worker.prepared()
    const next = client.render('b')
    expect(() => worker.answer('<p>colours</p>')).not.toThrow()
    expect(onUpdate).toHaveBeenCalledOnce()
    expect(requests(worker).at(-1)).toBe('render b')
    worker.answer('<p>b</p>')
    await expect(next).resolves.toEqual({ kind: 'html', html: '<p>b</p>' })
    expect(vi.mocked(reportError).mock.calls).toEqual([[{ code: MARKDOWN_ERRORS.updateHandlerFailed, component: 'markdown' }]])
    expect(consoleError).not.toHaveBeenCalled()
  })
})

describe('MarkdownClient: output size', () => {
  const PARAGRAPH_MARKUP_LENGTH = '<p></p>'.length

  it('cleans HTML up to the limit', async () => {
    const client = createClient()
    const html = `<p>${'a'.repeat(MAX_WORKER_HTML_LENGTH - PARAGRAPH_MARKUP_LENGTH)}</p>`
    const result = client.render('a')
    workers[0].ready()
    workers[0].answer(html)
    await expect(result).resolves.toEqual({ kind: 'html', html })
  })

  it('counts UTF-16 code units, not bytes', async () => {
    const client = createClient()
    // Two bytes in UTF-8, one code unit: the limit in bytes would be exceeded, in code units it is not.
    const html = `<p>${'ğ'.repeat(MAX_WORKER_HTML_LENGTH - PARAGRAPH_MARKUP_LENGTH)}</p>`
    const result = client.render('a')
    workers[0].ready()
    workers[0].answer(html)
    await expect(result).resolves.toEqual({ kind: 'html', html })
  })

  it('shows a block as text when its HTML is too long to clean on the main thread', async () => {
    const client = createClient()
    const result = client.render('# long', { onUpdate: vi.fn() })
    workers[0].ready()
    workers[0].answer(`<p>${'a'.repeat(MAX_WORKER_HTML_LENGTH)}</p>`, '', [], ['zig'])
    await expect(result).resolves.toEqual({ kind: 'text', text: '# long' })
    expect(reportedCodes()).toEqual([MARKDOWN_ERRORS.outputTooLarge])
    expect(workers[0].posted).toHaveLength(1)
  })

  it('cleans HTML with as many tags as the limit, and shows a block with one more as text', async () => {
    const client = createClient()
    const atLimit = client.render('at the limit')
    const past = client.render('past it')
    const next = client.render('b')
    const [worker] = workers
    const html = '<p>a</p>'.repeat(MAX_WORKER_TAGS / 2)
    worker.ready()
    worker.answer(html)
    worker.answer(`${html}<br>`)
    worker.answer('<p>b</p>')
    await expect(atLimit).resolves.toEqual({ kind: 'html', html })
    await expect(past).resolves.toEqual({ kind: 'text', text: 'past it' })
    await expect(next).resolves.toEqual({ kind: 'html', html: '<p>b</p>' })
    expect(reportedCodes()).toEqual([MARKDOWN_ERRORS.outputTooLarge])
    expect(workers).toHaveLength(1)
  })

  it.each([
    ['table cells', `${'|'.repeat(200)}\n${'|-'.repeat(199)}|\n${`${'|'.repeat(200)}\n`.repeat(300)}`],
    ['list items', '- a\n'.repeat(MAX_RENDERED_SOURCE / 4)],
  ])('is reached by a source within its own limit that is made of %s', (_name, source) => {
    const { html } = createMarkdownRenderer(null)(source, undefined, { sourceLimit: MAX_RENDERED_SOURCE })
    expect(source.length).toBeLessThanOrEqual(MAX_RENDERED_SOURCE)
    expect(html.length).toBeLessThan(MAX_WORKER_HTML_LENGTH)
    expect(html.split('<').length - 1).toBeGreaterThan(MAX_WORKER_TAGS)
  })

  it('keeps the plain version when the highlighted render is too long', async () => {
    const client = createClient()
    const onUpdate = vi.fn()
    const result = client.render('code', { onUpdate })
    const [worker] = workers
    worker.ready()
    worker.answer('<pre tabindex="0"><code>x</code></pre>', '', [], ['zig'])
    worker.prepared()
    worker.answer(`<p>${'a'.repeat(MAX_WORKER_HTML_LENGTH)}</p>`)
    await expect(result).resolves.toEqual({ kind: 'html', html: '<pre tabindex="0"><code>x</code></pre>' })
    expect(requests(worker)).toEqual(['render code', 'prepare zig', 'render code'])
    expect(onUpdate).not.toHaveBeenCalled()
    expect(reportedCodes()).toEqual([MARKDOWN_ERRORS.outputTooLarge])
  })

  it('takes no class CSS beyond the limit but still renders the block', async () => {
    const rule = '.__shiki_a{--shiki-light:#000;--shiki-dark:#fff}'
    const client = createClient()
    const result = client.render('x')
    workers[0].ready()
    workers[0].answer('<p>x</p>', rule.repeat(Math.ceil(MAX_WORKER_CSS_LENGTH / rule.length) + 1))
    await expect(result).resolves.toEqual({ kind: 'html', html: '<p>x</p>' })
    expect(host.adoptedStyleSheets).toHaveLength(0)
    expect(reportedCodes()).toEqual([MARKDOWN_ERRORS.styleRejected])
  })
})

describe('MarkdownClient: limits', () => {
  it('are 65,536 code units of source and 20,000 tags', () => {
    // The other tests take the values from the client; a change here is a decision, not a refactoring.
    expect({ MAX_RENDERED_SOURCE, MAX_WORKER_TAGS }).toEqual({ MAX_RENDERED_SOURCE: 65_536, MAX_WORKER_TAGS: 20_000 })
  })
})

describe('MarkdownClient: a long source', () => {
  const LINE = 'one line of text\n'
  const LONG = LINE.repeat(2 * Math.ceil(MAX_RENDERED_SOURCE / LINE.length))
  /** Where a source of such lines is cut when no worker says where. */
  const TEXT_END = MAX_RENDERED_SOURCE - (MAX_RENDERED_SOURCE % LINE.length)

  it('hands out the part of the source the result does not show', async () => {
    const client = createClient()
    const cut = client.render('one\n\ntwo')
    const code = client.render('```ts\nlet a\nlet b\n```')
    const whole = client.render('whole')
    const [worker] = workers
    worker.ready()
    worker.answerPart('<p>one</p>', 5)
    worker.answerPart('<pre><code>let a</code></pre>', 12, '```ts\n')
    worker.answer('<p>whole</p>')
    await expect(cut).resolves.toStrictEqual({ kind: 'html', html: '<p>one</p>', rest: { markdown: 'two', start: 5 } })
    await expect(code).resolves.toMatchObject({ rest: { markdown: '```ts\nlet b\n```', start: 12 } })
    expect(await whole).not.toHaveProperty('rest')
    expect(reportedCodes()).toEqual([])
  })

  it('hands it out with the render again too', () => {
    const client = createClient()
    const onUpdate = vi.fn()
    void client.render('one\n\ntwo', { onUpdate })
    const [worker] = workers
    worker.ready()
    worker.answerPart('<p>one</p>', 5, '', ['zig'])
    worker.prepared()
    worker.answerPart('<p>ONE</p>', 5)
    expect(onUpdate).toHaveBeenCalledExactlyOnceWith({ kind: 'html', html: '<p>ONE</p>', rest: { markdown: 'two', start: 5 } })
  })

  it.each([
    ['at the end of the source', 8, ''],
    ['past the end', 9, ''],
    ['behind a prefix as long as what is shown', 4, '```\n'],
  ])('takes no rest %s', async (_name, restStart, restPrefix) => {
    const client = createClient()
    const result = client.render('12345678')
    const next = client.render('b')
    const [worker] = workers
    worker.ready()
    worker.answerPart('<p>1</p>', restStart, restPrefix)
    worker.answer('<p>b</p>')
    await expect(result).resolves.toStrictEqual({ kind: 'text', text: '12345678' })
    await expect(next).resolves.toEqual({ kind: 'html', html: '<p>b</p>' })
    expect(reportedCodes()).toEqual([MARKDOWN_ERRORS.unexpectedMessage])
  })

  it('takes a rest up to those bounds, and no prefix without one', async () => {
    const client = createClient()
    const last = client.render('12345678')
    const prefixed = client.render('12345678')
    const lone = client.render('12345678')
    const [worker] = workers
    worker.ready()
    worker.answerPart('<p>1</p>', 7)
    worker.answerPart('<p>1</p>', 5, '```\n')
    worker.send({ type: 'result', id: 3, html: '', css: '', errors: [], missingLanguages: [], oversizedCode: 0, restStart: null, restPrefix: '```\n' })
    await expect(last).resolves.toMatchObject({ kind: 'html', rest: { markdown: '8', start: 7 } })
    await expect(prefixed).resolves.toMatchObject({ kind: 'html', rest: { markdown: '```\n678', start: 5 } })
    await expect(lone).resolves.toStrictEqual({ kind: 'text', text: '12345678' })
  })

  it('cuts a block shown as text at a line too, whatever the reason', async () => {
    const shown = { kind: 'text', text: LONG.slice(0, TEXT_END), rest: { markdown: LONG.slice(TEXT_END), start: TEXT_END } }
    const client = createClient()
    const failed = client.render(LONG)
    const tooLarge = client.render(LONG)
    const slow = client.render(LONG)
    const pending = client.render(LONG)
    workers[0].ready()
    workers[0].send({ type: 'failed', id: 1 })
    workers[0].answerPart('a'.repeat(MAX_WORKER_HTML_LENGTH + 1), 17)
    vi.advanceTimersByTime(BLOCK_BUDGET_MS)
    client.dispose()
    const late = client.render(LONG)
    for (const result of [failed, tooLarge, slow, pending, late]) await expect(result).resolves.toStrictEqual(shown)
  })

  it('goes on with code as code after each part shown as text', async () => {
    const client = createClient()
    client.dispose()
    const code = '# comment\n'.repeat(MAX_RENDERED_SOURCE / 4)
    const source = `- a\n\n\`\`\`sh title="x"\n${code}\`\`\`\n\nafter`
    const first = await client.render(source)
    const start = first.rest?.start ?? 0
    expect(first.rest).toEqual({ markdown: `\`\`\`sh\n${source.slice(start)}`, start })
    const { rest } = await client.render(first.rest?.markdown ?? '')
    expect(rest?.markdown).toMatch(/^```sh\n(?:# comment\n)+```\n\nafter$/u)
    const { html } = createMarkdownRenderer(null)(rest?.markdown ?? '')
    expect(html).toMatch(/^<pre><code[^>]*>(?:# comment\n)+<\/code><\/pre>\n<p>after<\/p>\n$/u)
  })

  it('puts no opening line as long as the text shown before the rest', async () => {
    const client = createClient()
    client.dispose()
    const start = MAX_RENDERED_SOURCE
    const rest = async (source: string) => (await client.render(source)).rest
    await expect(rest(`${'~'.repeat(start)}a`)).resolves.toEqual({ markdown: 'a', start })
    // As long as the text up to its line break, then one shorter.
    await expect(rest(`${'~'.repeat(start - 1)}\na`)).resolves.toEqual({ markdown: 'a', start })
    const opening = `${'~'.repeat(start - 2)}\n`
    await expect(rest(`${opening}\na`)).resolves.toEqual({ markdown: `${opening}a`, start })
  })

  it('shows text up to the limit whole', async () => {
    const client = createClient()
    client.dispose()
    const text = 'a'.repeat(MAX_RENDERED_SOURCE)
    await expect(client.render(text)).resolves.toStrictEqual({ kind: 'text', text })
    await expect(client.render(`${text}b`)).resolves.toStrictEqual({ kind: 'text', text, rest: { markdown: 'b', start: MAX_RENDERED_SOURCE } })
  })

  it('leaves the code of every source past the limit plain once one of them ran past the budget', () => {
    const client = createClient()
    void client.render(LONG)
    workers[0].ready()
    vi.advanceTimersByTime(BLOCK_BUDGET_MS)
    const [, worker] = workers
    worker.ready()
    // Shorter than the first one, but as much of it is rendered.
    void client.render(LONG.slice(0, MAX_RENDERED_SOURCE))
    void client.render(LONG.slice(0, MAX_RENDERED_SOURCE - 1))
    worker.answer('<p>a</p>')
    expect(worker.posted.map((request) => request.type === 'render' && request.highlightLimit)).toEqual([
      { lines: 0, length: 0 },
      DEFAULT_HIGHLIGHT_LIMIT,
    ])
  })
})

describe('MarkdownClient: budget', () => {
  it('terminates a worker that runs past the budget and continues with a new one', async () => {
    const client = createClient()
    const slow = client.render('slow')
    // Shorter than the block past the budget, so it is still highlighted.
    const next = client.render('ok')
    workers[0].ready()
    vi.advanceTimersByTime(BLOCK_BUDGET_MS - 1)
    expect(workers[0].terminated).toBe(false)
    vi.advanceTimersByTime(1)
    expect(workers[0].terminated).toBe(true)
    await expect(slow).resolves.toEqual({ kind: 'text', text: 'slow' })
    expect(reportedCodes()).toEqual([MARKDOWN_ERRORS.budgetExceeded])

    expect(workers).toHaveLength(2)
    workers[1].ready()
    expect(workers[1].posted).toEqual([{ type: 'render', id: 2, markdown: 'ok', highlightLimit: DEFAULT_HIGHLIGHT_LIMIT, sourceLimit, lineBreaks: false }])
    workers[1].answer('<p>ok</p>')
    await expect(next).resolves.toEqual({ kind: 'html', html: '<p>ok</p>' })
  })

  it('ignores a late answer from the terminated worker', async () => {
    const client = createClient()
    const slow = client.render('slow')
    workers[0].ready()
    vi.advanceTimersByTime(BLOCK_BUDGET_MS)
    workers[0].answer('<p>late</p>')
    await expect(slow).resolves.toEqual({ kind: 'text', text: 'slow' })
    expect(workers[1].posted).toEqual([])
  })

  it('ignores everything a replaced worker still sends', async () => {
    const client = createClient()
    const slow = client.render('slow')
    const next = client.render('next')
    workers[0].ready()
    vi.advanceTimersByTime(BLOCK_BUDGET_MS)
    const [old, fresh] = workers
    old.ready()
    old.send({ type: 'result', ...WHOLE, id: 2, html: '<p>stale</p>', css: '', errors: [], missingLanguages: [], oversizedCode: 0 })
    old.send({ type: 'prepared', id: 2, ready: true })
    old.send({ type: 'crashed' })
    old.send('garbage')
    expect(old.crash().defaultPrevented).toBe(true)
    expect(fresh.posted).toEqual([])
    expect(fresh.terminated).toBe(false)
    expect(workers).toHaveLength(2)
    expect(reportedCodes()).toEqual([MARKDOWN_ERRORS.budgetExceeded])
    fresh.ready()
    fresh.answer('<p>next</p>')
    await expect(slow).resolves.toEqual({ kind: 'text', text: 'slow' })
    await expect(next).resolves.toEqual({ kind: 'html', html: '<p>next</p>' })
  })

  it('starts the budget only when the block is sent, not while the worker loads', async () => {
    const client = createClient()
    const result = client.render('a')
    vi.advanceTimersByTime(WORKER_START_BUDGET_MS - 1)
    workers[0].ready()
    vi.advanceTimersByTime(BLOCK_BUDGET_MS - 1)
    workers[0].answer('<p>a</p>')
    await expect(result).resolves.toEqual({ kind: 'html', html: '<p>a</p>' })
    expect(reportedCodes()).toEqual([])
  })
})

describe('MarkdownClient: grammars prepared before a block uses them', () => {
  const CPP = '```cpp\nint main() { return 0; }\n```'
  const SHORT_CPP = '```cpp\nint a;\n```'
  const PLAIN = '<pre tabindex="0"><code>int main() { return 0; }\n</code></pre>'
  const HIGHLIGHTED = '<pre class="shiki" tabindex="0"><code><span class="__shiki_a">int</span></code></pre>'
  // Compiling a large grammar on first use took 0.8 to 1 s in V8 (C++, TypeScript): longer than a block may.
  const FIRST_USE_MS = 1_000

  it('shows a block plain at once, prepares its language under its own budget, then updates it', async () => {
    const client = createClient()
    const onUpdate = vi.fn()
    const result = client.render(CPP, { onUpdate })
    const [worker] = workers
    worker.ready()
    worker.answer(PLAIN, '', [], ['cpp'])
    await expect(result).resolves.toEqual({ kind: 'html', html: PLAIN })
    expect(worker.posted.at(-1)).toEqual({ type: 'prepare', id: 2, language: 'cpp' })
    vi.advanceTimersByTime(FIRST_USE_MS)
    expect(worker.terminated).toBe(false)
    worker.prepared()
    expect(worker.posted.at(-1)).toEqual({ type: 'render', id: 3, markdown: CPP, highlightLimit: DEFAULT_HIGHLIGHT_LIMIT, sourceLimit, lineBreaks: false })
    worker.answer(HIGHLIGHTED)
    expect(onUpdate).toHaveBeenCalledExactlyOnceWith({ kind: 'html', html: HIGHLIGHTED })
    expect(workers).toHaveLength(1)
    expect(reportedCodes()).toEqual([])
  })

  it('never restarts the worker for a language that is slow on first use, block after block', async () => {
    const client = createClient()
    const updates: RenderedMarkdown[] = []
    client.warmUp()
    const [worker] = workers
    worker.ready()
    for (let block = 0; block < 4; block += 1) {
      const result = client.render(CPP, { onUpdate: (update) => updates.push(update) })
      if (block === 0) {
        worker.answer(PLAIN, '', [], ['cpp'])
        vi.advanceTimersByTime(FIRST_USE_MS)
        worker.prepared()
        worker.answer(HIGHLIGHTED)
        await expect(result).resolves.toEqual({ kind: 'html', html: PLAIN })
      } else {
        worker.answer(HIGHLIGHTED)
        await expect(result).resolves.toEqual({ kind: 'html', html: HIGHLIGHTED })
      }
    }
    expect(updates).toEqual([{ kind: 'html', html: HIGHLIGHTED }])
    expect(requests(worker).filter((request) => request === 'prepare cpp')).toHaveLength(1)
    expect(workers).toHaveLength(1)
    expect(reportedCodes()).toEqual([])
  })

  it('renders a block again under the block budget; an overrun leaves it plain but not its language', async () => {
    const client = createClient()
    const onUpdate = vi.fn()
    void client.render(CPP, { onUpdate })
    workers[0].ready()
    workers[0].answer(PLAIN, '', [], ['cpp'])
    workers[0].prepared()
    vi.advanceTimersByTime(BLOCK_BUDGET_MS - 1)
    expect(workers[0].terminated).toBe(false)
    vi.advanceTimersByTime(1)
    expect(workers[0].terminated).toBe(true)
    expect(onUpdate).not.toHaveBeenCalled()
    expect(reportedCodes()).toEqual([MARKDOWN_ERRORS.budgetExceeded])

    workers[1].ready()
    void client.render(SHORT_CPP, { onUpdate })
    workers[1].answer(PLAIN, '', [], ['cpp'])
    expect(requests(workers[1])).toEqual([`render ${SHORT_CPP}`, 'prepare cpp'])
    expect(workers[1].posted[0]).toMatchObject({ highlightLimit: DEFAULT_HIGHLIGHT_LIMIT })
  })

  it('keeps a language plain for the session when preparing it runs past its budget', async () => {
    const client = createClient()
    const onUpdate = vi.fn()
    void client.render(CPP, { onUpdate })
    workers[0].ready()
    workers[0].answer(PLAIN, '', [], ['cpp'])
    vi.advanceTimersByTime(LANGUAGE_BUDGET_MS - 1)
    expect(workers[0].terminated).toBe(false)
    vi.advanceTimersByTime(1)
    expect(workers[0].terminated).toBe(true)
    expect(reportedCodes()).toEqual([MARKDOWN_ERRORS.languageBudgetExceeded])

    workers[1].ready()
    for (let block = 0; block < 5; block += 1) {
      const next = client.render(CPP, { onUpdate })
      workers[1].answer(PLAIN, '', [], ['cpp'])
      await expect(next).resolves.toEqual({ kind: 'html', html: PLAIN })
    }
    expect(workers).toHaveLength(2)
    expect(requests(workers[1]).every((request) => request.startsWith('render'))).toBe(true)
    expect(onUpdate).not.toHaveBeenCalled()
    expect(reportedCodes()).toEqual([MARKDOWN_ERRORS.languageBudgetExceeded])
  })

  it('prepares each missing language on its own, then renders the block again once', () => {
    const client = createClient()
    const onUpdate = vi.fn()
    void client.render('two', { onUpdate })
    const [worker] = workers
    worker.ready()
    worker.answer('<p>plain</p>', '', [], ['zig', 'nim'])
    worker.prepared()
    worker.prepared()
    worker.answer('<p>highlighted</p>')
    expect(requests(worker)).toEqual(['render two', 'prepare zig', 'prepare nim', 'render two'])
    expect(onUpdate).toHaveBeenCalledExactlyOnceWith({ kind: 'html', html: '<p>highlighted</p>' })
  })

  it('prepares a language once for all the blocks that wait for it', () => {
    const client = createClient()
    void client.render('a', { onUpdate: vi.fn() })
    void client.render('b', { onUpdate: vi.fn() })
    const [worker] = workers
    worker.ready()
    worker.answer('<p>a</p>', '', [], ['zig'])
    worker.answer('<p>b</p>', '', [], ['zig'])
    worker.prepared()
    worker.answer('<p>a!</p>')
    worker.answer('<p>b!</p>')
    expect(requests(worker)).toEqual(['render a', 'render b', 'prepare zig', 'render a', 'render b'])
  })

  it('keeps a language plain when it has no grammar to prepare', () => {
    const client = createClient()
    const onUpdate = vi.fn()
    void client.render(CPP, { onUpdate })
    const [worker] = workers
    worker.ready()
    worker.answer(PLAIN, '', [], ['cpp'])
    worker.prepared(false)
    void client.render(CPP, { onUpdate })
    worker.answer(PLAIN, '', [], ['cpp'])
    expect(requests(worker)).toEqual([`render ${CPP}`, 'prepare cpp', `render ${CPP}`])
    expect(onUpdate).not.toHaveBeenCalled()
    expect(reportedCodes()).toEqual([MARKDOWN_ERRORS.languageLoadFailed])
  })

  it('keeps a language plain when preparing it fails in the worker', () => {
    const client = createClient()
    void client.render(CPP, { onUpdate: vi.fn() })
    const [worker] = workers
    worker.ready()
    worker.answer(PLAIN, '', [], ['cpp'])
    worker.send({ type: 'failed', id: 2 })
    void client.render(CPP)
    worker.answer(PLAIN, '', [], ['cpp'])
    expect(requests(worker)).toEqual([`render ${CPP}`, 'prepare cpp', `render ${CPP}`])
    expect(reportedCodes()).toEqual([MARKDOWN_ERRORS.languageLoadFailed])
  })

  it('updates with the languages that were prepared and keeps the others plain', () => {
    const client = createClient()
    const onUpdate = vi.fn()
    void client.render('two', { onUpdate })
    const [worker] = workers
    worker.ready()
    worker.answer('<p>plain</p>', '', [], ['zig', 'nim'])
    worker.prepared()
    worker.prepared(false)
    worker.answer('<p>zig only</p>')
    expect(onUpdate).toHaveBeenCalledExactlyOnceWith({ kind: 'html', html: '<p>zig only</p>' })
    void client.render('again')
    worker.answer('<p>plain</p>', '', [], ['nim'])
    expect(worker.posted).toHaveLength(5)
  })

  it('does not render a block again when none of its languages could be prepared', () => {
    const client = createClient()
    const onUpdate = vi.fn()
    void client.render(CPP, { onUpdate })
    const [worker] = workers
    worker.ready()
    worker.answer(PLAIN, '', [], ['cpp'])
    worker.prepared(false)
    expect(requests(worker)).toEqual([`render ${CPP}`, 'prepare cpp'])
    expect(onUpdate).not.toHaveBeenCalled()
  })

  it('keeps a language plain when the worker fails while preparing it', () => {
    const client = createClient()
    void client.render(CPP)
    workers[0].ready()
    workers[0].answer(PLAIN, '', [], ['cpp'])
    workers[0].crash()
    workers[1].ready()
    void client.render(CPP)
    workers[1].answer(PLAIN, '', [], ['cpp'])
    expect(workers[1].posted).toHaveLength(1)
    expect(workers).toHaveLength(2)
  })

  it('prepares without a listener but renders the block again only for one', () => {
    const client = createClient()
    void client.render(CPP)
    const [worker] = workers
    worker.ready()
    worker.answer(PLAIN, '', [], ['cpp'])
    worker.prepared()
    expect(requests(worker)).toEqual([`render ${CPP}`, 'prepare cpp'])
  })

  it('skips a render again whose languages were lost with a restarted worker', () => {
    const client = createClient()
    const onUpdate = vi.fn()
    void client.render(CPP, { onUpdate })
    const [worker] = workers
    worker.ready()
    worker.answer(PLAIN, '', [], ['cpp'])
    void client.render('slow')
    worker.prepared()
    expect(requests(worker).at(-1)).toBe('render slow')
    vi.advanceTimersByTime(BLOCK_BUDGET_MS)
    workers[1].ready()
    expect(workers[1].posted).toEqual([])
    expect(onUpdate).not.toHaveBeenCalled()
  })
})

describe('MarkdownClient: overruns', () => {
  const PLAIN_LIMIT = { lines: 0, length: 0 }
  /** A TypeScript block whose highlighted render takes longer than the budget; shorter for a larger `shorter`. */
  const long = (shorter = 0) => `\`\`\`typescript\n${'let a = 1\n'.repeat(200 - shorter)}\`\`\``
  const SHORT = '```typescript\nlet a = 1\n```'
  const HIGHLIGHTED = '<pre class="shiki" tabindex="0"><code>let a = 1</code></pre>'

  /** Answers the last request at once, unless it asks to highlight a long block: then it runs past the budget. */
  function answerOrOverrun(worker: FakeWorker): void {
    const request = worker.posted.at(-1)
    const slow = request?.type === 'render' && request.markdown !== SHORT && request.highlightLimit.length > 0
    if (slow) vi.advanceTimersByTime(BLOCK_BUDGET_MS)
    else worker.answer(HIGHLIGHTED)
  }

  it('counts the overrun of a first render too: long and short blocks in turn restart the worker once', () => {
    const client = createClient()
    let readied = 0
    /** The current worker, told it is ready when it is new. */
    const current = (): FakeWorker => {
      const worker = workers.at(-1) as FakeWorker
      if (workers.length > readied) {
        readied = workers.length
        worker.ready()
      }
      return worker
    }
    client.warmUp()
    void client.render(SHORT)
    answerOrOverrun(current())
    const ROUNDS = 6
    for (let round = 0; round < ROUNDS; round += 1) {
      void client.render(long())
      answerOrOverrun(current())
      void client.render(SHORT)
      answerOrOverrun(current())
    }
    expect(workers).toHaveLength(2)
    const longRequests = workers[1].posted.filter((request) => request.type === 'render' && request.markdown === long())
    expect(longRequests).toHaveLength(ROUNDS - 1)
    for (const request of longRequests) expect(request).toMatchObject({ highlightLimit: PLAIN_LIMIT })
    expect(reportedCodes()).toEqual([MARKDOWN_ERRORS.budgetExceeded])
  })

  it('restarts the worker for overruns a bounded number of times, then shows every block as text', async () => {
    const client = createClient()
    const shown: Promise<RenderedMarkdown>[] = []
    for (let overrun = 0; overrun < 2 * MAX_SESSION_OVERRUNS; overrun += 1) {
      // Each block is shorter than the last, so the length of an earlier overrun never keeps it plain.
      shown.push(client.render(long(overrun)))
      const worker = workers.at(-1) as FakeWorker
      worker.ready()
      answerOrOverrun(worker)
    }
    expect(workers).toHaveLength(MAX_SESSION_OVERRUNS)
    await expect(Promise.all(shown)).resolves.toEqual(Array.from({ length: shown.length }, (_, index) => ({ kind: 'text', text: long(index) })))
    expect(reportedCodes()).toEqual(Array(MAX_SESSION_OVERRUNS).fill(MARKDOWN_ERRORS.budgetExceeded))
  })

  it('counts preparations past their budget with the overruns of blocks', () => {
    const client = createClient()
    for (let overrun = 0; overrun < MAX_SESSION_OVERRUNS; overrun += 1) {
      void client.render(`\`\`\`lazy${overrun}\nx\n\`\`\``)
      const worker = workers.at(-1) as FakeWorker
      worker.ready()
      worker.answer('<pre tabindex="0"><code>x</code></pre>', '', [], [`lazy${overrun}`])
      vi.advanceTimersByTime(LANGUAGE_BUDGET_MS)
    }
    expect(workers).toHaveLength(MAX_SESSION_OVERRUNS)
    expect(reportedCodes()).toEqual(Array(MAX_SESSION_OVERRUNS).fill(MARKDOWN_ERRORS.languageBudgetExceeded))
  })

  it('keeps short blocks of a language highlighted however often its long blocks run past the budget', () => {
    const client = createClient()
    const updates: RenderedMarkdown[] = []
    for (let overrun = 0; overrun < MAX_SESSION_OVERRUNS - 1; overrun += 1) {
      void client.render(long(overrun), { onUpdate: vi.fn() })
      const worker = workers.at(-1) as FakeWorker
      worker.ready()
      worker.answer('<pre tabindex="0"><code>plain</code></pre>', '', [], ['typescript'])
      worker.prepared()
      answerOrOverrun(worker)
    }
    const worker = workers.at(-1) as FakeWorker
    worker.ready()
    void client.render(SHORT, { onUpdate: (update) => updates.push(update) })
    worker.answer('<pre tabindex="0"><code>let a = 1</code></pre>', '', [], ['typescript'])
    worker.prepared()
    worker.answer(HIGHLIGHTED)
    expect(requests(worker)).toEqual([`render ${SHORT}`, 'prepare typescript', `render ${SHORT}`])
    expect(updates).toEqual([{ kind: 'html', html: HIGHLIGHTED }])
    expect(workers).toHaveLength(MAX_SESSION_OVERRUNS)
  })

  it('sends a block at least as long as one past the budget without highlighting, whatever its limit', () => {
    const client = createClient()
    void client.render(long(1), { onUpdate: vi.fn() })
    workers[0].ready()
    answerOrOverrun(workers[0])
    const worker = workers[1]
    worker.ready()
    void client.render(long(), { highlightLimit: NO_HIGHLIGHT_LIMIT, onUpdate: vi.fn() })
    void client.render(long(2), { onUpdate: vi.fn() })
    worker.answer('<pre tabindex="0"><code>plain</code></pre>', '', [], ['typescript'])
    expect(worker.posted.map((request) => request.type === 'render' && request.highlightLimit)).toEqual([
      PLAIN_LIMIT,
      DEFAULT_HIGHLIGHT_LIMIT,
    ])
  })

  it('drops a waiting render again of a block as long as one that ran past the budget meanwhile', () => {
    const client = createClient()
    const onUpdate = vi.fn()
    void client.render(long(), { onUpdate })
    void client.render(long(1))
    const [worker] = workers
    worker.ready()
    worker.answer('<pre tabindex="0"><code>plain</code></pre>', '', [], ['typescript'])
    answerOrOverrun(worker)
    workers[1].ready()
    expect(requests(workers[1])).toEqual(['prepare typescript'])
    workers[1].prepared()
    expect(workers[1].posted).toHaveLength(1)
    expect(onUpdate).not.toHaveBeenCalled()
  })
})

describe('MarkdownClient: highlight limit', () => {
  const LONG = '```cpp\nlong\n```'
  const PLAIN_LONG = '<pre tabindex="0"><code>long\n</code></pre>'

  it('tells the caller which blocks were left plain for their size', async () => {
    const client = createClient()
    const long = client.render(LONG)
    const short = client.render('short')
    const [worker] = workers
    worker.ready()
    worker.answer(PLAIN_LONG, '', [], [], 1)
    worker.answer('<p>short</p>')
    await expect(long).resolves.toEqual({ kind: 'html', html: PLAIN_LONG, oversizedCode: 1 })
    await expect(short).resolves.toStrictEqual({ kind: 'html', html: '<p>short</p>' })
  })

  it('lets the caller raise the limit of one block, also for its render again', () => {
    const client = createClient()
    void client.render(LONG, { highlightLimit: NO_HIGHLIGHT_LIMIT, onUpdate: vi.fn() })
    void client.render('next')
    const [worker] = workers
    worker.ready()
    worker.answer(PLAIN_LONG, '', [], ['cpp'])
    worker.answer('<p>next</p>')
    worker.prepared()
    expect(worker.posted.map((request) => (request.type === 'render' ? request.highlightLimit : request.language))).toEqual([
      NO_HIGHLIGHT_LIMIT,
      DEFAULT_HIGHLIGHT_LIMIT,
      'cpp',
      NO_HIGHLIGHT_LIMIT,
    ])
  })
})

describe('MarkdownClient: line breaks', () => {
  it('are asked for only for the block whose caller wants them, also in its render again', () => {
    const client = createClient()
    void client.render('a\nb', { lineBreaks: true, onUpdate: vi.fn() })
    void client.render('c\nd')
    const [worker] = workers
    worker.ready()
    worker.answer('<p>a<br>\nb</p>', '', [], ['zig'])
    worker.answer('<p>c\nd</p>')
    worker.prepared()
    const asked = worker.posted.flatMap((request) => (request.type === 'render' ? [[request.markdown, request.lineBreaks]] : []))
    expect(asked).toEqual([['a\nb', true], ['c\nd', false], ['a\nb', true]])
  })

  it('reach the page as an element', async () => {
    vi.useRealTimers()
    const highlighter = await createShikiHighlighter()
    const client = new MarkdownClient({ createWorker: () => realWorker(highlighter), styles: new ShikiStyleSheet(host) })
    await expect(client.render('a\nb', { lineBreaks: true })).resolves.toEqual({ kind: 'html', html: '<p>a<br>\nb</p>\n' })
    await expect(client.render('a\nb')).resolves.toEqual({ kind: 'html', html: '<p>a\nb</p>\n' })
  })
})

describe('MarkdownClient: embedded images', () => {
  const GIF = 'R0lGODlhAQABAIAAAAAAAP///yH5BAEAAAAALAAAAAABAAEAAAIBRAA7'
  const IMAGE = `<img src="data:image/gif;base64,${GIF}" alt="a">`
  const PLACEHOLDER = '<span class="markdown-image markdown-image-embedded">Embedded image: a</span>'
  const images = [{ mimeType: 'image/gif', base64: GIF }]

  it('hands the images that may be shown to the caller, next to the HTML', async () => {
    const client = createClient()
    const result = client.render('image')
    const next = client.render('next')
    const [worker] = workers
    worker.ready()
    worker.answer(`<p>${IMAGE}<img src="https://example.com/a.png"></p>`)
    worker.answer('<p><img src="a.png"></p>')
    await expect(result).resolves.toStrictEqual({
      kind: 'html',
      html: `<p>${PLACEHOLDER}<span class="markdown-image">Remote image blocked: example.com</span></p>`,
      images,
    })
    const rest = await next
    expect(rest.kind).toBe('html')
    expect(rest).not.toHaveProperty('images')
  })

  it('hands them out with the count of plain code and with a render again too', async () => {
    const client = createClient()
    const onUpdate = vi.fn()
    const result = client.render('image and code', { onUpdate })
    const [worker] = workers
    worker.ready()
    worker.answer(IMAGE, '', [], ['cpp'], 1)
    await expect(result).resolves.toStrictEqual({ kind: 'html', html: PLACEHOLDER, images, oversizedCode: 1 })
    worker.prepared()
    worker.answer(`${IMAGE}<p>b</p>`)
    expect(onUpdate).toHaveBeenCalledExactlyOnceWith({ kind: 'html', html: `${PLACEHOLDER}<p>b</p>`, images })
  })
})

describe('MarkdownClient: new blocks before catching up', () => {
  it('sends a new block before preparations and renders again that were queued first', () => {
    const client = createClient()
    void client.render('a', { onUpdate: vi.fn() })
    const [worker] = workers
    worker.ready()
    worker.answer('<p>a</p>', '', [], ['zig', 'nim'])
    void client.render('b')
    worker.prepared()
    expect(requests(worker)).toEqual(['render a', 'prepare zig', 'render b'])
  })

  it('makes a new block wait at most the language budget behind a preparation', () => {
    const client = createClient()
    void client.render('a')
    workers[0].ready()
    workers[0].answer('<p>a</p>', '', [], ['zig'])
    vi.advanceTimersByTime(1)
    void client.render('b')
    vi.advanceTimersByTime(LANGUAGE_BUDGET_MS - 1)
    expect(workers).toHaveLength(2)
    workers[1].ready()
    expect(requests(workers[1])).toEqual(['render b'])
  })

  it('makes a new block wait at most the block budget behind a render again', () => {
    const client = createClient()
    void client.render('a', { onUpdate: vi.fn() })
    workers[0].ready()
    workers[0].answer('<p>a</p>', '', [], ['zig'])
    workers[0].prepared()
    expect(requests(workers[0]).at(-1)).toBe('render a')
    void client.render('b')
    vi.advanceTimersByTime(BLOCK_BUDGET_MS)
    workers[1].ready()
    expect(requests(workers[1])[0]).toBe('render b')
  })
})

describe('MarkdownClient: cancelling a render', () => {
  const ELIXIR = '```elixir\nold\n```'

  it('rejects with the reason and never sends a block cancelled while it waits', async () => {
    const client = createClient()
    const controller = new AbortController()
    void client.render('first')
    const cancelled = client.render('second', { signal: controller.signal })
    controller.abort()
    await expect(cancelled).rejects.toMatchObject({ name: 'AbortError' })
    workers[0].ready()
    workers[0].answer('<p>first</p>')
    expect(requests(workers[0])).toEqual(['render first'])
  })

  it('queues nothing for a signal that was aborted already', async () => {
    const client = createClient()
    const result = client.render('x', { signal: AbortSignal.abort() })
    await expect(result).rejects.toMatchObject({ name: 'AbortError' })
    expect(workers).toHaveLength(0)
  })

  it('ignores the answer to a block cancelled while the worker renders it', async () => {
    const client = createClient()
    const controller = new AbortController()
    const onUpdate = vi.fn()
    const result = client.render(ELIXIR, { onUpdate, signal: controller.signal })
    const [worker] = workers
    worker.ready()
    controller.abort()
    worker.answer('<pre tabindex="0"><code>old</code></pre>', '', [], ['elixir'])
    await expect(result).rejects.toMatchObject({ name: 'AbortError' })
    worker.prepared()
    expect(requests(worker)).toEqual([`render ${ELIXIR}`, 'prepare elixir'])
    expect(onUpdate).not.toHaveBeenCalled()
  })

  it('drops the queued render again and never calls onUpdate after a cancel', async () => {
    const client = createClient()
    const controller = new AbortController()
    const onUpdate = vi.fn()
    const result = client.render(ELIXIR, { onUpdate, signal: controller.signal })
    const [worker] = workers
    worker.ready()
    worker.answer('<pre tabindex="0"><code>old</code></pre>', '', [], ['elixir'])
    await expect(result).resolves.toEqual({ kind: 'html', html: '<pre tabindex="0"><code>old</code></pre>' })
    controller.abort()
    worker.prepared()
    expect(requests(worker)).toEqual([`render ${ELIXIR}`, 'prepare elixir'])
    expect(onUpdate).not.toHaveBeenCalled()
  })

  it('ignores a highlighted render cancelled while the worker renders it', () => {
    const client = createClient()
    const controller = new AbortController()
    const onUpdate = vi.fn()
    void client.render(ELIXIR, { onUpdate, signal: controller.signal })
    const [worker] = workers
    worker.ready()
    worker.answer('<pre tabindex="0"><code>old</code></pre>', '', [], ['elixir'])
    worker.prepared()
    controller.abort()
    worker.answer('<pre class="shiki" tabindex="0">old</pre>')
    expect(onUpdate).not.toHaveBeenCalled()
  })

  it('never lets a late update of old content replace the new content', async () => {
    const client = createClient()
    const shown: string[] = []
    const show = (result: RenderedMarkdown) => shown.push(result.kind === 'html' ? result.html : result.text)
    let controller = new AbortController()
    void client.render(ELIXIR, { onUpdate: show, signal: controller.signal }).then(show)
    const [worker] = workers
    worker.ready()
    worker.answer('<p>old</p>', '', [], ['elixir'])
    await Promise.resolve()
    // The content changes: the view cancels the old render and asks for the new one.
    controller.abort()
    controller = new AbortController()
    const fresh = client.render('new text', { onUpdate: show, signal: controller.signal }).then(show)
    worker.prepared()
    worker.answer('<p>new text</p>')
    await fresh
    worker.answer('<p>old-hl</p>')
    expect(shown).toEqual(['<p>old</p>', '<p>new text</p>'])
  })

  it('delivers nothing after dispose', async () => {
    const client = createClient()
    const onUpdate = vi.fn()
    const result = client.render(ELIXIR, { onUpdate })
    const [worker] = workers
    worker.ready()
    worker.answer('<p>old</p>', '', [], ['elixir'])
    await result
    client.dispose()
    worker.prepared()
    worker.answer('<p>old-hl</p>')
    expect(onUpdate).not.toHaveBeenCalled()
  })
})

describe('MarkdownClient: worker failures', () => {
  it('keeps the error text out of the console and the report', async () => {
    const consoleSpies = (['log', 'info', 'warn', 'error', 'debug'] as const).map((name) =>
      vi.spyOn(console, name).mockImplementation(() => undefined),
    )
    const client = createClient()
    const result = client.render('a')
    workers[0].ready()
    const event = workers[0].crash()
    expect(event.defaultPrevented).toBe(true)
    await expect(result).resolves.toEqual({ kind: 'text', text: 'a' })
    expect(JSON.stringify(vi.mocked(reportError).mock.calls)).not.toContain(CANARY)
    expect(reportedCodes()).toEqual([MARKDOWN_ERRORS.workerFailed])
    for (const spy of consoleSpies) expect(spy).not.toHaveBeenCalled()
    expect(workers[0].terminated).toBe(true)
    expect(workers).toHaveLength(2)
  })

  it('restarts a worker that reports an error outside a render', async () => {
    const client = createClient()
    const result = client.render('a')
    workers[0].ready()
    workers[0].send({ type: 'crashed' })
    await expect(result).resolves.toEqual({ kind: 'text', text: 'a' })
    expect(workers[0].terminated).toBe(true)
    expect(workers).toHaveLength(2)
    expect(reportedCodes()).toEqual([MARKDOWN_ERRORS.workerFailed])
  })

  it('restarts a worker that does not become ready in time', () => {
    const client = createClient()
    void client.render('a')
    vi.advanceTimersByTime(WORKER_START_BUDGET_MS)
    expect(workers[0].terminated).toBe(true)
    expect(workers).toHaveLength(2)
  })

  it('gives up after repeated failed starts and shows every block as text', async () => {
    const client = createClient()
    const pending = [client.render('a'), client.render('b')]
    for (let attempt = 0; attempt < MAX_FAILED_STARTS; attempt += 1) workers[attempt].crash()
    expect(workers).toHaveLength(MAX_FAILED_STARTS)
    await expect(Promise.all(pending)).resolves.toEqual([
      { kind: 'text', text: 'a' },
      { kind: 'text', text: 'b' },
    ])
    await expect(client.render('c')).resolves.toEqual({ kind: 'text', text: 'c' })
    expect(workers).toHaveLength(MAX_FAILED_STARTS)
  })

  it('counts only failures in a row', () => {
    const client = createClient()
    void client.render('a')
    workers[0].crash()
    workers[1].ready()
    for (let attempt = 1; attempt < MAX_FAILED_STARTS; attempt += 1) workers[attempt].crash()
    expect(workers).toHaveLength(MAX_FAILED_STARTS + 1)
  })

  it('gives up when the worker cannot be constructed', async () => {
    let attempts = 0
    const client = new MarkdownClient({
      createWorker: () => {
        attempts += 1
        throw new Error('blocked by policy')
      },
      styles: new ShikiStyleSheet(host),
    })
    await expect(client.render('a')).resolves.toEqual({ kind: 'text', text: 'a' })
    expect(attempts).toBe(MAX_FAILED_STARTS)
  })
})

describe('MarkdownClient: lifecycle', () => {
  it('warmUp starts the worker before the first block', () => {
    const client = createClient()
    client.warmUp()
    client.warmUp()
    expect(workers).toHaveLength(1)
    expect(workers[0].posted).toEqual([])
  })

  it('dispose stops the worker and turns pending blocks into text', async () => {
    const client = createClient()
    const pending = client.render('a')
    client.dispose()
    expect(workers[0].terminated).toBe(true)
    await expect(pending).resolves.toEqual({ kind: 'text', text: 'a' })
    await expect(client.render('b')).resolves.toEqual({ kind: 'text', text: 'b' })
  })
})

/** A worker that runs the real renderer and highlighter in this thread. */
function realWorker(highlighter: CodeHighlighter): MarkdownWorker {
  const render = createMarkdownRenderer(highlighter)
  const worker = new FakeWorker()
  workers.push(worker)
  const post = worker.postMessage.bind(worker)
  worker.postMessage = (request) => {
    post(request)
    if (request.type === 'render') {
      queueMicrotask(() => worker.send({ type: 'result', id: request.id, ...render(request.markdown, request.highlightLimit, request) }))
    } else {
      void highlighter
        .prepareLanguage(request.language)
        .then((ready) => worker.send({ type: 'prepared', id: request.id, ready }))
    }
  }
  queueMicrotask(() => worker.ready())
  return worker
}

/** Renders a block; resolves with its first result and its highlighted update. */
async function renderWithUpdate(client: MarkdownClient, markdown: string): Promise<[RenderedMarkdown, RenderedMarkdown]> {
  let deliverUpdate: (update: RenderedMarkdown) => void = () => undefined
  const update = new Promise<RenderedMarkdown>((resolve) => {
    deliverUpdate = resolve
  })
  const first = await client.render(markdown, { onUpdate: deliverUpdate })
  return [first, await update]
}

describe('MarkdownClient with the real renderer', () => {
  it('returns sanitized HTML: code plain first, then highlighted with its colours adopted', async () => {
    vi.useRealTimers()
    const highlighter = await createShikiHighlighter()
    const client = new MarkdownClient({ createWorker: () => realWorker(highlighter), styles: new ShikiStyleSheet(host) })
    const [first, update] = await renderWithUpdate(client, '```python\nprint("<b>")\n```\n<script>alert(1)</script>')
    expect(first).toMatchObject({ kind: 'html', html: expect.stringMatching(/^<pre tabindex="0"><code>/u) })
    expect(update.kind).toBe('html')
    const html = update.kind === 'html' ? update.html : ''
    expect(html).toMatch(/^<pre class="shiki shiki-themes github-light github-dark __shiki_[0-9a-z]+" tabindex="0"><code>/u)
    expect(html).toContain('<p>&lt;script&gt;alert(1)&lt;/script&gt;</p>')
    expect(html).not.toContain('style=')
    expect(host.adoptedStyleSheets).toHaveLength(1)
    expect(reportedCodes()).toEqual([])
  })

  it('shows a block past the default limit plain at once and never prepares a grammar for it', async () => {
    vi.useRealTimers()
    const highlighter = await createShikiHighlighter()
    const client = new MarkdownClient({ createWorker: () => realWorker(highlighter), styles: new ShikiStyleSheet(host) })
    const line = 'export const total = (a: number, b: number): number => a + b'
    const code = Array.from({ length: Math.ceil(DEFAULT_HIGHLIGHT_LIMIT.length / line.length) }, () => line).join('\n')
    const onUpdate = vi.fn()
    const result = await client.render(`\`\`\`typescript\n${code}\n\`\`\``, { onUpdate })
    expect(result).toMatchObject({ kind: 'html', oversizedCode: 1, html: expect.stringMatching(/^<pre tabindex="0"><code>/u) })
    await client.render('flush')
    expect(requests(workers[0]).filter((request) => request.startsWith('prepare'))).toEqual([])
    expect(onUpdate).not.toHaveBeenCalled()
  })

  it('shows a long source part by part, each no longer than one render, until nothing is left', async () => {
    vi.useRealTimers()
    const highlighter = await createShikiHighlighter()
    const client = new MarkdownClient({ createWorker: () => realWorker(highlighter), styles: new ShikiStyleSheet(host) })
    const PARAGRAPHS = 12_000
    const source = Array.from({ length: PARAGRAPHS }, (_, index) => `line ${index}`).join('\n\n')
    const shown: string[] = []
    let starts = 0
    for (let markdown: string | undefined = source; markdown !== undefined; ) {
      const result = await client.render(markdown)
      if (result.kind !== 'html') throw new Error('expected HTML')
      shown.push(result.html)
      starts += result.rest?.start ?? markdown.length
      markdown = result.rest?.markdown
    }
    expect(shown.length).toBe(Math.ceil(source.length / MAX_RENDERED_SOURCE))
    expect(starts).toBe(source.length)
    expect(shown.join('').match(/line \d+/gu)).toEqual(source.split('\n\n'))
  }, 30_000)

  it.each([
    ['a startup grammar slow on first use', 'cpp', 'int main() { std::vector<int> v{1, 2}; return v.size(); }'],
    ['a large lazily loaded grammar', 'emacs-lisp', "(defun f (x) (if (> x 1) (* x 2) 'nil))"],
  ])('highlights %s without a restart, then highlights the next block at once', async (_name, lang, line) => {
    vi.useRealTimers()
    const highlighter = await createShikiHighlighter()
    const client = new MarkdownClient({ createWorker: () => realWorker(highlighter), styles: new ShikiStyleSheet(host) })
    const code = Array.from({ length: 5 }, (_, index) => `${line} // ${index}`).join('\n')
    const [first, update] = await renderWithUpdate(client, `\`\`\`${lang}\n${code}\n\`\`\``)
    expect(first).toMatchObject({ kind: 'html', html: expect.stringMatching(/^<pre tabindex="0"><code>/u) })
    expect(update).toMatchObject({ kind: 'html', html: expect.stringMatching(/^<pre class="shiki /u) })
    const next = await client.render(`\`\`\`${lang}\n${line}\n\`\`\``)
    expect(next).toMatchObject({ kind: 'html', html: expect.stringMatching(/^<pre class="shiki /u) })
    expect(workers).toHaveLength(1)
    expect(workers[0].terminated).toBe(false)
    expect(reportedCodes()).toEqual([])
  }, 30_000)
})
