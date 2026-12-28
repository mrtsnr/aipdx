/**
 * Main-thread side of the Markdown pipeline. Blocks wait in a queue here and go to the worker one
 * at a time. A block that runs past its budget becomes plain text; the worker is terminated,
 * started again and the queue continues.
 *
 * No block pays for compiling a grammar, which on first use can take longer than a block may.
 * A block is rendered with the grammars the worker has prepared; code in any other bundled
 * language comes back plain. Each such language is then prepared in a request of its own, once
 * per worker and under its own budget, and the block is rendered again, under the block budget,
 * for the caller's update. New blocks go before this catching up, so a new block waits at most
 * for the one request already running. A language whose preparation fails or runs past its
 * budget stays plain for the session.
 *
 * A block that runs past the budget says nothing about its languages, only that this much
 * Markdown was too slow: it stays plain, and so does the code of every later block at least as
 * long, in any language. Every overrun, of a block or of a preparation, counts for the session;
 * at `MAX_SESSION_OVERRUNS` the worker is stopped and blocks are shown as text, so overruns
 * restart the worker at most `MAX_SESSION_OVERRUNS - 1` times.
 *
 * Highlighting time grows with the amount of code, many times faster for some grammars than for
 * others, so a block highlights at most a fixed amount of code by default; code past it is shown
 * plain without being tokenized, and the caller can tell from the result.
 *
 * A block longer than `MAX_RENDERED_SOURCE` is cut, whether it is shown as HTML or as text, and the
 * result holds the rest for the caller to render when it is asked for.
 */
import { reportError, type ErrorCode, type ErrorComponent } from '../ipc'
import { openFencePrefix } from './fences'
import type { EmbeddedImage } from './images'
import {
  parseWorkerMessage,
  type FailedMessage,
  type HighlightLimit,
  type PreparedMessage,
  type ResultMessage,
  type WorkerErrorCode,
  type WorkerRequest,
} from './protocol'
import { sanitizeMarkdown, type SanitizedHtml, type SanitizedMarkdown } from './sanitize'
import { textPieceLength } from './split'
import { ShikiStyleSheet } from './styles'
import './markdown.css'

export { NO_HIGHLIGHT_LIMIT, type HighlightLimit } from './protocol'

/**
 * Length of the source one render shows, in UTF-16 code units (string length, not bytes). Embedded
 * images in it do not count: their payloads are not laid out. In code or in a text they are, and count.
 */
export const MAX_RENDERED_SOURCE = 65_536
/** Time one render of a block may take in the worker. */
export const BLOCK_BUDGET_MS = 500
/** Time the worker may take to load and compile one grammar. */
export const LANGUAGE_BUDGET_MS = 5_000
/** Time a fresh worker may take to load Shiki and the startup grammars. */
export const WORKER_START_BUDGET_MS = 5_000
/** Worker starts that may fail in a row before every block is shown as plain text. */
export const MAX_FAILED_STARTS = 3
/** Budget overruns in a session, of any request, before every block is shown as plain text. */
export const MAX_SESSION_OVERRUNS = 4
/**
 * Longest worker HTML cleaned on this thread, in UTF-16 code units (string length, not bytes); a
 * longer block is shown as text. Highlighting makes code many times longer, about ten times for
 * ordinary TypeScript or JSON and over twenty for dense short lines, so a 64 KB block of dense
 * code is over this limit (measured in the renderer tests).
 */
export const MAX_WORKER_HTML_LENGTH = 1_048_576
/**
 * Most tags, opening and closing, in the worker HTML cleaned on this thread; a block with more is
 * shown as text. The block budget does not cover cleaning and layout, and a few characters of
 * Markdown can make an element: 64 KB of short table cells or list items is over this limit.
 * An estimate, not measured in WebKit yet.
 */
export const MAX_WORKER_TAGS = 20_000
/** Text in worker HTML has this character escaped, so each one begins a tag. */
const TAG_START = '<'
/**
 * Code one block highlights by default, summed over its code blocks, in UTF-16 code units. In
 * WebKit, highlighting this much C++ (the slowest grammar measured) took under half the block
 * budget; TypeScript, Rust, Python and JSON took a small fraction of it.
 */
export const MAX_HIGHLIGHT_LENGTH = 1_500
/** Lines of code one block highlights by default; bounds code of many very short lines. */
export const MAX_HIGHLIGHT_LINES = 100
export const DEFAULT_HIGHLIGHT_LIMIT: Readonly<HighlightLimit> = {
  lines: MAX_HIGHLIGHT_LINES,
  length: MAX_HIGHLIGHT_LENGTH,
}
/** The limit of a block too long to try: none of its code is highlighted. */
const PLAIN_CODE_LIMIT: Readonly<HighlightLimit> = { lines: 0, length: 0 }
/** Longest class CSS taken from one result, in UTF-16 code units; Shiki writes a few hundred per block. */
export const MAX_WORKER_CSS_LENGTH = 65_536

const MARKDOWN_COMPONENT = 'markdown' satisfies ErrorComponent

export const MARKDOWN_ERRORS = {
  budgetExceeded: 'markdown.budget_exceeded',
  languageBudgetExceeded: 'markdown.language_budget_exceeded',
  workerFailed: 'markdown.worker_failed',
  renderFailed: 'markdown.render_failed',
  unexpectedMessage: 'markdown.unexpected_message',
  styleRejected: 'markdown.style_rejected',
  highlighterUnavailable: 'markdown.highlighter_unavailable',
  highlightFailed: 'markdown.highlight_failed',
  languageLoadFailed: 'markdown.language_load_failed',
  outputTooLarge: 'markdown.output_too_large',
  sanitizeFailed: 'markdown.sanitize_failed',
  updateHandlerFailed: 'markdown.update_handler_failed',
} as const satisfies Record<string, ErrorCode>

const WORKER_ERRORS: Record<WorkerErrorCode, ErrorCode> = {
  highlight_failed: MARKDOWN_ERRORS.highlightFailed,
}

/** The part of a long source its result does not show. */
export interface MarkdownRest {
  /**
   * What to render for the next part. When a code block was cut in two this begins with its opening
   * line again; the source itself goes on at `start`.
   */
  readonly markdown: string
  /** How much of the source is shown, in UTF-16 code units. */
  readonly start: number
}

/**
 * Sanitized HTML for `{@html}`, or the source to show as text (`textContent`). `oversizedCode`, set
 * only when above zero, counts the code blocks left plain because they were past the highlight limit.
 * `images`, set only when there are any, holds the images that may be shown: the nth belongs to the
 * nth `.markdown-image-embedded` in `html`. `rest`, set only when the source was cut, holds what is
 * not in the result; link targets defined in one part are not known in the other.
 */
export type RenderedMarkdown =
  | {
      kind: 'html'
      html: SanitizedHtml
      images?: readonly EmbeddedImage[]
      oversizedCode?: number
      rest?: MarkdownRest
    }
  | { kind: 'text'; text: string; rest?: MarkdownRest }

/** Receives a block rendered again once the grammars it lacked are prepared. */
export type RenderUpdate = (result: RenderedMarkdown) => void

export interface RenderOptions {
  /** Gets the block highlighted once the grammars its first render lacked are prepared. */
  onUpdate?: RenderUpdate
  /** Cancels the render: its queued work is dropped and nothing is delivered any more. */
  signal?: AbortSignal
  /**
   * Code this block may highlight instead of the default limit, for example `NO_HIGHLIGHT_LIMIT`
   * once the user asks for a long block to be highlighted. The block budget still applies, and
   * a block at least as long as one that ran past it is not highlighted whatever the limit.
   */
  highlightLimit?: HighlightLimit
  /**
   * Shows a single line break in a paragraph as one, for text whose author did not write for
   * standard Markdown, where it is a space.
   */
  lineBreaks?: boolean
}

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

/** A block to render: its first render, or a render again once languages it lacked are prepared. */
interface BlockJob {
  readonly kind: 'block'
  readonly markdown: string
  /** Empty for the first render; for a render again, the languages it waits for. */
  readonly languages: readonly string[]
  readonly highlightLimit: HighlightLimit
  readonly lineBreaks: boolean
  readonly deliver: (result: RenderedMarkdown) => void
  readonly onUpdate?: RenderUpdate
  readonly signal?: AbortSignal
}

/** A grammar to load and compile ahead of the blocks that use it. */
interface PrepareJob {
  readonly kind: 'prepare'
  readonly language: string
}

type Job = BlockJob | PrepareJob

type Answer = ResultMessage | PreparedMessage | FailedMessage

export class MarkdownClient {
  readonly #createWorker: () => MarkdownWorker
  readonly #styles: ShikiStyleSheet
  /** First renders; they go before any catching up. */
  #blocks: BlockJob[] = []
  /** Grammars to prepare and blocks to render again, in order. */
  #catchUp: Job[] = []
  /** Languages left plain for the session. */
  readonly #plainLanguages = new Set<string>()
  /** Languages prepared in the current worker. */
  readonly #prepared = new Set<string>()
  /** Languages with a preparation queued or running. */
  readonly #preparing = new Set<string>()
  /** Budget overruns so far, of blocks and preparations. */
  #overruns = 0
  /** Length of the shortest block that ran past the budget; blocks this long are not highlighted. */
  #plainFromLength = Number.POSITIVE_INFINITY
  #worker: MarkdownWorker | null = null
  #ready = false
  #current: { id: number; job: Job } | null = null
  #timer: ReturnType<typeof setTimeout> | undefined
  #failedStarts = 0
  #disabled = false
  #nextId = 1

  constructor(options: MarkdownClientOptions = {}) {
    this.#createWorker = options.createWorker ?? startModuleWorker
    this.#styles = options.styles ?? new ShikiStyleSheet()
  }

  /**
   * Renders one Markdown block. Code in a language whose grammar is not prepared yet comes back
   * plain, and `onUpdate` later gets the block highlighted. Never rejects, except with the
   * signal's reason when `signal` aborts first; after an abort neither the promise nor `onUpdate`
   * delivers anything, and the block's queued work is dropped.
   */
  render(markdown: string, options: RenderOptions = {}): Promise<RenderedMarkdown> {
    const { onUpdate, signal, highlightLimit = DEFAULT_HIGHLIGHT_LIMIT, lineBreaks = false } = options
    return new Promise((resolve, reject) => {
      if (signal?.aborted === true) {
        reject(signal.reason)
        return
      }
      if (this.#disabled) {
        resolve(asText(markdown))
        return
      }
      signal?.addEventListener('abort', () => this.#cancel(signal, reject), { once: true })
      this.#blocks.push({ kind: 'block', markdown, languages: [], highlightLimit, lineBreaks, deliver: resolve, onUpdate, signal })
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
    const job = this.#nextJob()
    if (job === undefined) return
    const id = this.#nextId++
    this.#current = { id, job }
    this.#worker.postMessage(this.#request(id, job))
    this.#timer = setTimeout(() => this.#onBudgetExceeded(), budgetOf(job))
  }

  /** The next job: new blocks first, then catching up, skipping work that no longer applies. */
  #nextJob(): Job | undefined {
    const block = this.#blocks.shift()
    if (block !== undefined) return block
    for (let job = this.#catchUp.shift(); job !== undefined; job = this.#catchUp.shift()) {
      const needed = this.#stillNeeded(job)
      if (needed !== undefined) return needed
    }
    return undefined
  }

  /** A preparation for a language kept plain meanwhile is dropped; a render again keeps the prepared languages. */
  #stillNeeded(job: Job): Job | undefined {
    if (job.kind === 'prepare') {
      if (!this.#plainLanguages.has(job.language)) return job
      this.#preparing.delete(job.language)
      return undefined
    }
    const languages = job.languages.filter((name) => this.#prepared.has(name))
    return languages.length > 0 && this.#mayHighlight(job) ? { ...job, languages } : undefined
  }

  #request(id: number, job: Job): WorkerRequest {
    if (job.kind === 'prepare') return { type: 'prepare', id, language: job.language }
    const highlightLimit = this.#mayHighlight(job) ? job.highlightLimit : PLAIN_CODE_LIMIT
    const { markdown, lineBreaks } = job
    return { type: 'render', id, markdown, highlightLimit, sourceLimit: MAX_RENDERED_SOURCE, lineBreaks }
  }

  #mayHighlight(job: BlockJob): boolean {
    return job.markdown.length < this.#plainFromLength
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

  #onAnswer(job: Job, message: Answer): void {
    if (message.type === 'failed') {
      report(job.kind === 'prepare' ? MARKDOWN_ERRORS.languageLoadFailed : MARKDOWN_ERRORS.renderFailed)
      this.#drop(job)
    } else if (message.type === 'prepared' && job.kind === 'prepare') {
      this.#onPrepared(job.language, message.ready)
    } else if (message.type === 'result' && job.kind === 'block') {
      this.#onResult(job, message)
    } else {
      report(MARKDOWN_ERRORS.unexpectedMessage)
      this.#drop(job)
    }
  }

  #onPrepared(language: string, ready: boolean): void {
    this.#preparing.delete(language)
    if (ready) {
      this.#prepared.add(language)
      return
    }
    report(MARKDOWN_ERRORS.languageLoadFailed)
    this.#plainLanguages.add(language)
  }

  #onResult(job: BlockJob, message: ResultMessage): void {
    const result = this.#accept(job.markdown, message)
    if (job.languages.length === 0) {
      this.#deliver(job, result ?? asText(job.markdown))
      if (result !== null) this.#catchUpOn(job, message.missingLanguages)
      return
    }
    if (result !== null) this.#deliver(job, result)
  }

  /** Queues the preparation of the languages a first render lacked, then the block's render again. */
  #catchUpOn(block: BlockJob, missing: readonly string[]): void {
    const languages = missing.filter((name) => !this.#plainLanguages.has(name))
    for (const language of languages) this.#queuePreparation(language)
    // Without a listener the preparations still serve later blocks; the block is not rendered again.
    if (languages.length === 0 || block.onUpdate === undefined || block.signal?.aborted === true) return
    const { markdown, highlightLimit, lineBreaks, onUpdate: deliver, signal } = block
    this.#catchUp.push({ kind: 'block', markdown, languages, highlightLimit, lineBreaks, deliver, signal })
  }

  #queuePreparation(language: string): void {
    if (this.#preparing.has(language)) return
    this.#preparing.add(language)
    this.#catchUp.push({ kind: 'prepare', language })
  }

  /** An error of the caller's `onUpdate` must not stop the queue; it can quote the content, so it is not read. */
  #deliver(job: BlockJob, result: RenderedMarkdown): void {
    if (job.signal?.aborted === true) return
    try {
      job.deliver(result)
    } catch {
      report(MARKDOWN_ERRORS.updateHandlerFailed)
    }
  }

  /** Drops the queued work of a cancelled render; a request already sent is answered and ignored. */
  #cancel(signal: AbortSignal, reject: (reason: unknown) => void): void {
    const ownedBySignal = (job: Job) => job.kind === 'block' && job.signal === signal
    this.#blocks = this.#blocks.filter((job) => !ownedBySignal(job))
    this.#catchUp = this.#catchUp.filter((job) => !ownedBySignal(job))
    reject(signal.reason)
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

  /** The cleaned HTML of a result; null when it is too much to clean on this thread, cleaning it fails or its rest is not one. */
  #accept(markdown: string, message: ResultMessage): RenderedMarkdown | null {
    for (const code of message.errors) report(WORKER_ERRORS[code])
    if (!isRestOf(markdown, message)) {
      report(MARKDOWN_ERRORS.unexpectedMessage)
      return null
    }
    if (message.html.length > MAX_WORKER_HTML_LENGTH || hasTooManyTags(message.html)) {
      report(MARKDOWN_ERRORS.outputTooLarge)
      return null
    }
    if (message.css.length > MAX_WORKER_CSS_LENGTH || !this.#addStyles(message.css)) {
      report(MARKDOWN_ERRORS.styleRejected)
    }
    const clean = cleaned(message.html)
    if (clean === null) {
      report(MARKDOWN_ERRORS.sanitizeFailed)
      return null
    }
    const { html, images } = clean
    return {
      kind: 'html',
      html,
      ...(images.length > 0 && { images }),
      ...(message.oversizedCode > 0 && { oversizedCode: message.oversizedCode }),
      ...(message.restStart !== null && { rest: restOf(markdown, message.restStart, message.restPrefix) }),
    }
  }

  /** False when the sheet refuses the rules or the engine throws; the block is then shown without its colours. */
  #addStyles(css: string): boolean {
    try {
      return this.#styles.add(css)
    } catch {
      return false
    }
  }

  #onBudgetExceeded(): void {
    const job = this.#current?.job
    if (job?.kind === 'block') {
      report(MARKDOWN_ERRORS.budgetExceeded)
      // Of two sources past the limit the longer one is not more work: as much of each is rendered.
      this.#plainFromLength = Math.min(this.#plainFromLength, job.markdown.length, MAX_RENDERED_SOURCE)
    } else {
      report(MARKDOWN_ERRORS.languageBudgetExceeded)
    }
    this.#overruns += 1
    if (this.#overruns >= MAX_SESSION_OVERRUNS) {
      this.#disable()
    } else {
      this.#restart()
    }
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
    const pending = [this.#finishCurrent()?.job, ...this.#blocks.splice(0), ...this.#catchUp.splice(0)]
    for (const job of pending) if (job !== undefined) this.#drop(job)
  }

  /** Ends a job that got no result: a first render shows as text, a render again keeps it as it was. */
  #drop(job: Job): void {
    if (job.kind === 'prepare') {
      this.#preparing.delete(job.language)
      this.#plainLanguages.add(job.language)
    } else if (job.languages.length === 0) {
      this.#deliver(job, asText(job.markdown))
    }
  }

  #finishCurrent(): { id: number; job: Job } | null {
    clearTimeout(this.#timer)
    const current = this.#current
    this.#current = null
    return current
  }

  #stopWorker(): void {
    this.#worker?.terminate()
    this.#worker = null
    this.#ready = false
    this.#prepared.clear()
  }
}

let shared: MarkdownClient | null = null

/** The app-wide client (one worker for all views). */
export function markdownClient(): MarkdownClient {
  shared ??= new MarkdownClient()
  return shared
}

/** Starts the Markdown worker module; every Markdown worker of the app comes from here. */
export function startModuleWorker(): MarkdownWorker {
  return new Worker(new URL('./worker.ts', import.meta.url), { type: 'module' })
}

function budgetOf(job: Job): number {
  return job.kind === 'prepare' ? LANGUAGE_BUDGET_MS : BLOCK_BUDGET_MS
}

function asText(markdown: string): RenderedMarkdown {
  const length = textPieceLength(markdown, MAX_RENDERED_SOURCE)
  if (length === markdown.length) return { kind: 'text', text: markdown }
  const text = markdown.slice(0, length)
  const prefix = openFencePrefix(text)
  // As for a result of the worker: a rest as long as its source would never come to an end.
  return { kind: 'text', text, rest: restOf(markdown, length, prefix.length < length ? prefix : '') }
}

function restOf(markdown: string, start: number, prefix = ''): MarkdownRest {
  return { markdown: prefix + markdown.slice(start), start }
}

/** Whether the rest a result tells is a part of the source, and shorter than it so that asking for more comes to an end. */
function isRestOf(markdown: string, { restStart, restPrefix }: ResultMessage): boolean {
  if (restStart === null) return restPrefix === ''
  return restStart < markdown.length && restPrefix.length < restStart
}

function hasTooManyTags(html: string): boolean {
  let tags = 0
  for (let at = html.indexOf(TAG_START); at !== -1; at = html.indexOf(TAG_START, at + 1)) {
    tags += 1
    if (tags > MAX_WORKER_TAGS) return true
  }
  return false
}

/** The cleaned HTML and its images, or null when the sanitizer throws; the error can quote the content, so it is not read. */
function cleaned(html: string): SanitizedMarkdown | null {
  try {
    return sanitizeMarkdown(html)
  } catch {
    return null
  }
}

function report(code: ErrorCode): void {
  reportError({ code, component: MARKDOWN_COMPONENT })
}
