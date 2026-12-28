/**
 * Markdown worker entry: markdown-it and Shiki run here, off the main thread.
 * It answers one request at a time, a block to render or a grammar to prepare,
 * and reports failures as codes only.
 */
import { createShikiHighlighter, type CodeHighlighter } from './highlighter'
import { parseWorkerRequest, type WorkerMessage, type WorkerRequest } from './protocol'
import { createMarkdownRenderer, type MarkdownRenderer } from './renderer'

// Marks a worker scope as started. Registered by key, so a second evaluation of this module (WebKit
// ran the entry again when another chunk imported it) sees the mark of the first one.
const STARTED: unique symbol = Symbol.for('aipdx.markdown-worker.started')

interface WorkerScope {
  [STARTED]?: true
  postMessage(message: WorkerMessage): void
  addEventListener(type: 'message', listener: (event: MessageEvent<unknown>) => void): void
  addEventListener(type: 'error' | 'messageerror' | 'unhandledrejection', listener: (event: Event) => void): void
}

interface Pipeline {
  render: MarkdownRenderer
  highlighter: CodeHighlighter | null
}

const scope: WorkerScope = globalThis

if (scope[STARTED] !== true) {
  scope[STARTED] = true
  start()
}

function start(): void {
  scope.addEventListener('error', onCrash)
  scope.addEventListener('unhandledrejection', onCrash)
  scope.addEventListener('messageerror', onCrash)
  const pipeline: Promise<Pipeline> = createShikiHighlighter().then(
    (highlighter) => {
      scope.postMessage({ type: 'ready', highlighting: true })
      return { render: createMarkdownRenderer(highlighter), highlighter }
    },
    () => {
      scope.postMessage({ type: 'ready', highlighting: false })
      return { render: createMarkdownRenderer(null), highlighter: null }
    },
  )
  scope.addEventListener('message', (event) => {
    const request = parseWorkerRequest(event.data)
    if (request !== null) void answer(pipeline, request)
  })
}

// An error outside a render can quote transcript text. Handled here it never reaches a console;
// the main thread is told by code only and restarts the worker.
function onCrash(event: Event): void {
  event.preventDefault()
  scope.postMessage({ type: 'crashed' })
}

async function answer(pipeline: Promise<Pipeline>, request: WorkerRequest): Promise<void> {
  const { render, highlighter } = await pipeline
  try {
    if (request.type === 'render') {
      const { markdown, highlightLimit, sourceLimit, lineBreaks } = request
      scope.postMessage({ type: 'result', id: request.id, ...render(markdown, highlightLimit, { sourceLimit, lineBreaks }) })
    } else {
      const ready = (await highlighter?.prepareLanguage(request.language)) ?? false
      scope.postMessage({ type: 'prepared', id: request.id, ready })
    }
  } catch {
    scope.postMessage({ type: 'failed', id: request.id })
  }
}
