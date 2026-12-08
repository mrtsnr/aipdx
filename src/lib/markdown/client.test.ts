import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { reportError } from '../ipc'
import {
  BLOCK_BUDGET_MS,
  MARKDOWN_ERRORS,
  MAX_FAILED_STARTS,
  MAX_WORKER_CSS_LENGTH,
  MAX_WORKER_HTML_LENGTH,
  MarkdownClient,
  WORKER_START_BUDGET_MS,
  type MarkdownWorker,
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
  answer(html: string, css = '', errors: string[] = [], missingLanguages: string[] = []): void {
    this.send({ type: 'result', id: this.posted.at(-1)?.id, html, css, errors, missingLanguages })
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
    expect(worker.posted).toEqual([{ type: 'render', id: 1, markdown: '# one' }])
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
    await expect(result).resolves.toEqual({ kind: 'html', html: '<p>x<a>l</a></p>' })
  })

  it('adopts the class CSS of a result', async () => {
    const client = createClient()
    const result = client.render('x')
    workers[0].ready()
    workers[0].answer('<pre class="shiki"></pre>', '.__shiki_a{--shiki-light:#000;--shiki-dark:#fff}')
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
    worker.send({ type: 'result', id: 99, html: '<p>wrong</p>', css: '', errors: [], missingLanguages: [] })
    worker.send({ type: 'result', id: 1, html: '<p>x</p>', css: '', errors: [CANARY], missingLanguages: [] })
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
    const result = client.render('# long')
    workers[0].ready()
    workers[0].answer(`<p>${'a'.repeat(MAX_WORKER_HTML_LENGTH)}</p>`, '', [], ['zig'])
    await expect(result).resolves.toEqual({ kind: 'text', text: '# long' })
    expect(reportedCodes()).toEqual([MARKDOWN_ERRORS.outputTooLarge])
    expect(workers[0].posted).toHaveLength(1)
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

describe('MarkdownClient: budget', () => {
  it('terminates a worker that runs past the budget and continues with a new one', async () => {
    const client = createClient()
    const slow = client.render('slow')
    const next = client.render('next')
    workers[0].ready()
    vi.advanceTimersByTime(BLOCK_BUDGET_MS - 1)
    expect(workers[0].terminated).toBe(false)
    vi.advanceTimersByTime(1)
    expect(workers[0].terminated).toBe(true)
    await expect(slow).resolves.toEqual({ kind: 'text', text: 'slow' })
    expect(reportedCodes()).toEqual([MARKDOWN_ERRORS.budgetExceeded])

    expect(workers).toHaveLength(2)
    workers[1].ready()
    expect(workers[1].posted).toEqual([{ type: 'render', id: 2, markdown: 'next' }])
    workers[1].answer('<p>next</p>')
    await expect(next).resolves.toEqual({ kind: 'html', html: '<p>next</p>' })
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
    old.send({ type: 'result', id: 2, html: '<p>stale</p>', css: '', errors: [], missingLanguages: [] })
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
      queueMicrotask(() => worker.send({ type: 'result', id: request.id, ...render(request.markdown) }))
    } else {
      void highlighter
        .prepareLanguage(request.language)
        .then((ready) => worker.send({ type: 'prepared', id: request.id, ready }))
    }
  }
  queueMicrotask(() => worker.ready())
  return worker
}

describe('MarkdownClient with the real renderer', () => {
  it('returns sanitized HTML with code plain while its grammar is not prepared', async () => {
    vi.useRealTimers()
    const highlighter = await createShikiHighlighter()
    const client = new MarkdownClient({ createWorker: () => realWorker(highlighter), styles: new ShikiStyleSheet(host) })
    const result = await client.render('```python\nprint("<b>")\n```\n<script>alert(1)</script>')
    expect(result).toEqual({
      kind: 'html',
      html: '<pre><code class="language-python">print("&lt;b&gt;")\n</code></pre>\n<p>&lt;script&gt;alert(1)&lt;/script&gt;</p>\n',
    })
    expect(reportedCodes()).toEqual([])
  })
})
