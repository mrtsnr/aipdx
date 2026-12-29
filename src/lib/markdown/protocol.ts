/**
 * Messages between the main thread and the Markdown worker. Worker output is
 * untrusted, so the main thread checks every message against these shapes.
 * Messages carry error codes only, never error text (it can quote transcript content).
 */

export const WORKER_ERROR_CODES = ['highlight_failed'] as const

export type WorkerErrorCode = (typeof WORKER_ERROR_CODES)[number]

/** Most language names one message may carry. */
export const MAX_LANGUAGES_PER_MESSAGE = 32

// Code block language names as the worker reads them: lower case, at most this long.
const LANGUAGE_NAME = /^[0-9a-z_#+.-]{1,64}$/u

/** Smallest limit on the source of a render: a character can take two code units, and every piece shows at least one. */
export const MIN_SOURCE_LIMIT = 2

// The opening line of a code block: indent, marker and a name of bounded length, nothing that ends the line early.
const FENCE_PREFIX = /^ {0,3}(?:`{3,}|~{3,})[^\r\n`]{0,100}\n$/u

/**
 * How much code one render may highlight, summed over the block's code blocks. A code block that
 * would go past either count stays plain, without being tokenized, and is counted as oversized.
 */
export interface HighlightLimit {
  /** Lines of code. */
  lines: number
  /** Length of code in UTF-16 code units (string length). */
  length: number
}

/** A limit no block reaches: every code block in a prepared language is highlighted. */
export const NO_HIGHLIGHT_LIMIT: Readonly<HighlightLimit> = {
  lines: Number.MAX_SAFE_INTEGER,
  length: Number.MAX_SAFE_INTEGER,
}

export interface RenderRequest {
  type: 'render'
  id: number
  markdown: string
  highlightLimit: HighlightLimit
  /**
   * Length of the source to render, in UTF-16 code units, at least `MIN_SOURCE_LIMIT`. A longer
   * source is cut at a block, and the answer tells where the rest begins.
   */
  sourceLimit: number
  /** Shows a single line break in a paragraph as one; standard Markdown shows it as a space. */
  lineBreaks: boolean
}

/** Load one bundled grammar if needed and compile it, so no later render pays for that. */
export interface PrepareRequest {
  type: 'prepare'
  id: number
  language: string
}

export type WorkerRequest = RenderRequest | PrepareRequest

export interface ReadyMessage {
  type: 'ready'
  /** False when Shiki could not start; blocks then render without colours. */
  highlighting: boolean
}

export interface ResultMessage {
  type: 'result'
  id: number
  html: string
  css: string
  errors: WorkerErrorCode[]
  /** Bundled languages left plain because their grammar is not prepared yet. */
  missingLanguages: string[]
  /** Code blocks in a known language left plain because they would go past the highlight limit. */
  oversizedCode: number
  /** Where the part of the source not rendered begins, in UTF-16 code units; null when all of it was. */
  restStart: number | null
  /** What to put before that part to render it: the opening line of a code block cut in two, or nothing. */
  restPrefix: string
}

/** Answer to a prepare request; false when the language has no bundled grammar or no highlighter. */
export interface PreparedMessage {
  type: 'prepared'
  id: number
  ready: boolean
}

export interface FailedMessage {
  type: 'failed'
  id: number
}

/** The worker hit an error outside a render; the main thread restarts it. */
export interface CrashedMessage {
  type: 'crashed'
}

export type WorkerMessage = ReadyMessage | ResultMessage | PreparedMessage | FailedMessage | CrashedMessage

/** Returns the request when it has exactly a known shape, otherwise null. */
export function parseWorkerRequest(data: unknown): WorkerRequest | null {
  if (!isRecord(data) || !Number.isSafeInteger(data.id)) return null
  const id = data.id as number
  if (data.type === 'render' && typeof data.markdown === 'string') {
    const highlightLimit = parseHighlightLimit(data.highlightLimit)
    const { markdown, sourceLimit, lineBreaks } = data
    if (highlightLimit === null || !isCount(sourceLimit) || sourceLimit < MIN_SOURCE_LIMIT) return null
    if (typeof lineBreaks !== 'boolean') return null
    return { type: 'render', id, markdown, highlightLimit, sourceLimit, lineBreaks }
  }
  if (data.type === 'prepare' && isLanguageName(data.language)) return { type: 'prepare', id, language: data.language }
  return null
}

/** True for a name the worker could report as a code block language. */
export function isLanguageName(value: unknown): value is string {
  return typeof value === 'string' && LANGUAGE_NAME.test(value)
}

/** True for a line that opens a code block and does nothing else. */
export function isFencePrefix(value: string): boolean {
  return FENCE_PREFIX.test(value)
}

/** Returns the message when it has exactly a known shape, otherwise null. */
export function parseWorkerMessage(data: unknown): WorkerMessage | null {
  if (!isRecord(data)) return null
  switch (data.type) {
    case 'ready':
      return typeof data.highlighting === 'boolean' ? { type: 'ready', highlighting: data.highlighting } : null
    case 'failed':
      return Number.isSafeInteger(data.id) ? { type: 'failed', id: data.id as number } : null
    case 'prepared':
      return Number.isSafeInteger(data.id) && typeof data.ready === 'boolean'
        ? { type: 'prepared', id: data.id as number, ready: data.ready }
        : null
    case 'crashed':
      return { type: 'crashed' }
    case 'result':
      return parseResult(data)
    default:
      return null
  }
}

function parseResult(data: Record<string, unknown>): ResultMessage | null {
  const { id, html, css, errors, missingLanguages, oversizedCode, restStart, restPrefix } = data
  if (!Number.isSafeInteger(id) || typeof html !== 'string' || typeof css !== 'string') return null
  if (!isErrorList(errors) || !isLanguageList(missingLanguages) || !isCount(oversizedCode)) return null
  if (!isRestStart(restStart) || !isRestPrefix(restPrefix)) return null
  return {
    type: 'result',
    id: id as number,
    html,
    css,
    errors: [...errors],
    missingLanguages: [...missingLanguages],
    oversizedCode,
    restStart,
    restPrefix,
  }
}

function parseHighlightLimit(value: unknown): HighlightLimit | null {
  if (!isRecord(value) || !isCount(value.lines) || !isCount(value.length)) return null
  return { lines: value.lines, length: value.length }
}

function isCount(value: unknown): value is number {
  return Number.isSafeInteger(value) && (value as number) >= 0
}

// Whether it is inside the source too is for the client to check, which knows the source.
function isRestStart(value: unknown): value is number | null {
  return value === null || (isCount(value) && value > 0)
}

function isRestPrefix(value: unknown): value is string {
  return typeof value === 'string' && (value === '' || isFencePrefix(value))
}

// Each code at most once, so one message cannot flood the error reports.
function isErrorList(value: unknown): value is WorkerErrorCode[] {
  return Array.isArray(value) && value.every(isWorkerErrorCode) && new Set(value).size === value.length
}

function isLanguageList(value: unknown): value is string[] {
  return (
    Array.isArray(value) &&
    value.length <= MAX_LANGUAGES_PER_MESSAGE &&
    value.every(isLanguageName) &&
    new Set(value).size === value.length
  )
}

function isWorkerErrorCode(value: unknown): value is WorkerErrorCode {
  return (WORKER_ERROR_CODES as readonly unknown[]).includes(value)
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value)
}
