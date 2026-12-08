/**
 * Main-thread side of the Markdown pipeline. Blocks wait in a queue here and go to the worker one
 * at a time. A block that runs past its budget becomes plain text; the worker is terminated,
 * started again and the queue continues.
 *
 * A block is rendered with the grammars the worker has prepared; code in any other bundled
 * language comes back plain.
 */
import { reportError, type ErrorCode, type ErrorComponent } from '../ipc'
import {
  parseWorkerMessage,
  type FailedMessage,
  type PreparedMessage,
  type ResultMessage,
  type WorkerErrorCode,
  type WorkerRequest,
} from './protocol'
import { sanitizeMarkdownHtml, type SanitizedHtml } from './sanitize'
import { ShikiStyleSheet } from './styles'

/** Time one render of a block may take in the worker. */
export const BLOCK_BUDGET_MS = 500
/** Time a fresh worker may take to load Shiki and the startup grammars. */
export const WORKER_START_BUDGET_MS = 5_000
/** Worker starts that may fail in a row before every block is shown as plain text. */
export const MAX_FAILED_STARTS = 3
/**
 * Longest worker HTML cleaned on this thread, in UTF-16 code units (string length, not bytes); a
 * longer block is shown as text. Highlighting makes code many times longer, about ten times for
 * ordinary TypeScript or JSON and over twenty for dense short lines, so a 64 KB block of dense
 * code is over this limit (measured in the renderer tests).
 */
export const MAX_WORKER_HTML_LENGTH = 1_048_576
/** Longest class CSS taken from one result, in UTF-16 code units; Shiki writes a few hundred per block. */
export const MAX_WORKER_CSS_LENGTH = 65_536

const MARKDOWN_COMPONENT = 'markdown' satisfies ErrorComponent

export const MARKDOWN_ERRORS = {
  budgetExceeded: 'markdown.budget_exceeded',
  workerFailed: 'markdown.worker_failed',
  renderFailed: 'markdown.render_failed',
  unexpectedMessage: 'markdown.unexpected_message',
  styleRejected: 'markdown.style_rejected',
  highlighterUnavailable: 'markdown.highlighter_unavailable',
  highlightFailed: 'markdown.highlight_failed',
  outputTooLarge: 'markdown.output_too_large',
} as const satisfies Record<string, ErrorCode>

const WORKER_ERRORS: Record<WorkerErrorCode, ErrorCode> = {
  highlight_failed: MARKDOWN_ERRORS.highlightFailed,
}

/** Sanitized HTML for `{@html}`, or the source to show as text (`textContent`). */
export type RenderedMarkdown = { kind: 'html'; html: SanitizedHtml } | { kind: 'text'; text: string }

/** The part of `Worker` the client uses. */
export interface MarkdownWorker {
  postMessage(message: WorkerRequest): void
  terminate(): void
  addEventListener(type: 'message', listener: (event: MessageEvent<unknown>) => void): void
  addEventListener(type: 'error' | 'messageerror', listener: (event: Event) => void): void
}

export interface MarkdownClientOptions {
  createWorker?: () => MarkdownWorker
  styles?: ShikiStyleSheet
}

/** A block to render. */
interface BlockJob {
  readonly markdown: string
  readonly deliver: (result: RenderedMarkdown) => void
}

type Answer = ResultMessage | PreparedMessage | FailedMessage

export class MarkdownClient {
  readonly #createWorker: () => MarkdownWorker
  readonly #styles: ShikiStyleSheet
  readonly #blocks: BlockJob[] = []
  #worker: MarkdownWorker | null = null
  #ready = false
  #current: { id: number; job: BlockJob } | null = null
  #timer: ReturnType<typeof setTimeout> | undefined
  #failedStarts = 0
  #disabled = false
  #nextId = 1

  constructor(options: MarkdownClientOptions = {}) {
    this.#createWorker = options.createWorker ?? startModuleWorker
    this.#styles = options.styles ?? new ShikiStyleSheet()
  }

  /** Renders one Markdown block; never rejects. */
  render(markdown: string): Promise<RenderedMarkdown> {
    return new Promise((resolve) => {
      if (this.#disabled) {
        resolve(asText(markdown))
        return
      }
      this.#blocks.push({ markdown, deliver: resolve })
      this.#pump()
    })
  }

  /** Starts the worker ahead of the first block so Shiki is loaded by then. */
  warmUp(): void {
    this.#ensureWorker()
  }

  /** Stops the worker; pending and later blocks are returned as plain text. */
  dispose(): void {
    this.#disable()
  }

  #pump(): void {
    this.#ensureWorker()
    if (this.#worker === null || !this.#ready || this.#current !== null) return
    const job = this.#blocks.shift()
    if (job === undefined) return
    const id = this.#nextId++
    this.#current = { id, job }
    this.#worker.postMessage({ type: 'render', id, markdown: job.markdown })
    this.#timer = setTimeout(() => this.#onBudgetExceeded(), BLOCK_BUDGET_MS)
  }

  #ensureWorker(): void {
    if (this.#worker !== null || this.#disabled) return
    let worker: MarkdownWorker
    try {
      worker = this.#createWorker()
    } catch {
      this.#onWorkerFailed()
      return
    }
    this.#worker = worker
    this.#ready = false
    worker.addEventListener('message', (event) => {
      if (this.#worker === worker) this.#onMessage(event.data)
    })
    const onFailure = (event: Event) => {
      // The error event can quote transcript text; keep it out of the console.
      event.preventDefault()
      if (this.#worker === worker) this.#onWorkerFailed()
    }
    worker.addEventListener('error', onFailure)
    worker.addEventListener('messageerror', onFailure)
    this.#timer = setTimeout(() => this.#onWorkerFailed(), WORKER_START_BUDGET_MS)
  }

  #onMessage(data: unknown): void {
    const message = parseWorkerMessage(data)
    if (message === null) {
      report(MARKDOWN_ERRORS.unexpectedMessage)
      return
    }
    if (message.type === 'ready') {
      this.#onReady(message.highlighting)
      return
    }
    if (message.type === 'crashed') {
      this.#onWorkerFailed()
      return
    }
    const current = this.#current
    if (current === null || message.id !== current.id) {
      report(MARKDOWN_ERRORS.unexpectedMessage)
      return
    }
    this.#finishCurrent()
    this.#onAnswer(current.job, message)
    this.#pump()
  }

  #onAnswer(job: BlockJob, message: Answer): void {
    if (message.type === 'failed') {
      report(MARKDOWN_ERRORS.renderFailed)
      this.#drop(job)
    } else if (message.type === 'result') {
      job.deliver(this.#accept(message) ?? asText(job.markdown))
    } else {
      report(MARKDOWN_ERRORS.unexpectedMessage)
      this.#drop(job)
    }
  }

  #onReady(highlighting: boolean): void {
    if (this.#ready) {
      report(MARKDOWN_ERRORS.unexpectedMessage)
      return
    }
    clearTimeout(this.#timer)
    this.#ready = true
    this.#failedStarts = 0
    if (!highlighting) report(MARKDOWN_ERRORS.highlighterUnavailable)
    this.#pump()
  }

  /** The cleaned HTML of a result; null when it is too long to clean on this thread. */
  #accept(message: ResultMessage): RenderedMarkdown | null {
    for (const code of message.errors) report(WORKER_ERRORS[code])
    if (message.html.length > MAX_WORKER_HTML_LENGTH) {
      report(MARKDOWN_ERRORS.outputTooLarge)
      return null
    }
    if (message.css.length > MAX_WORKER_CSS_LENGTH || !this.#styles.add(message.css)) {
      report(MARKDOWN_ERRORS.styleRejected)
    }
    return { kind: 'html', html: sanitizeMarkdownHtml(message.html) }
  }

  #onBudgetExceeded(): void {
    report(MARKDOWN_ERRORS.budgetExceeded)
    this.#restart()
  }

  #onWorkerFailed(): void {
    report(MARKDOWN_ERRORS.workerFailed)
    this.#failedStarts += 1
    if (this.#failedStarts >= MAX_FAILED_STARTS) {
      this.#disable()
    } else {
      this.#restart()
    }
  }

  #restart(): void {
    this.#stopWorker()
    const current = this.#finishCurrent()
    if (current !== null) this.#drop(current.job)
    this.#pump()
  }

  #disable(): void {
    this.#disabled = true
    this.#stopWorker()
    const pending = [this.#finishCurrent()?.job, ...this.#blocks.splice(0)]
    for (const job of pending) if (job !== undefined) this.#drop(job)
  }

  /** Ends a block that got no result: it shows as text. */
  #drop(job: BlockJob): void {
    job.deliver(asText(job.markdown))
  }

  #finishCurrent(): { id: number; job: BlockJob } | null {
    clearTimeout(this.#timer)
    const current = this.#current
    this.#current = null
    return current
  }

  #stopWorker(): void {
    this.#worker?.terminate()
    this.#worker = null
    this.#ready = false
  }
}

let shared: MarkdownClient | null = null

/** The app-wide client (one worker for all views). */
export function markdownClient(): MarkdownClient {
  shared ??= new MarkdownClient()
  return shared
}

function startModuleWorker(): MarkdownWorker {
  return new Worker(new URL('./worker.ts', import.meta.url), { type: 'module' })
}

function asText(markdown: string): RenderedMarkdown {
  return { kind: 'text', text: markdown }
}

function report(code: ErrorCode): void {
  reportError({ code, component: MARKDOWN_COMPONENT })
}
