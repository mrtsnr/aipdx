/**
 * Messages between the main thread and the Markdown worker. Worker output is
 * untrusted, so the main thread checks every message against these shapes.
 * Messages carry error codes only, never error text (it can quote transcript content).
 */

export const WORKER_ERROR_CODES = ['highlight_failed', 'language_load_failed'] as const

export type WorkerErrorCode = (typeof WORKER_ERROR_CODES)[number]

/** Most language names one message may carry. */
export const MAX_LANGUAGES_PER_MESSAGE = 32

// Code block language names as the worker reads them: lower case, at most this long.
const LANGUAGE_NAME = /^[0-9a-z_#+.-]{1,64}$/u

export interface RenderRequest {
  type: 'render'
  id: number
  markdown: string
  /** Grammars to load before rendering; empty for an ordinary block. */
  languages: string[]
}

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
  /** Bundled languages left plain because their grammar is not loaded. */
  missingLanguages: string[]
}

export interface FailedMessage {
  type: 'failed'
  id: number
}

/** The worker hit an error outside a render; the main thread restarts it. */
export interface CrashedMessage {
  type: 'crashed'
}

export type WorkerMessage = ReadyMessage | ResultMessage | FailedMessage | CrashedMessage

export function isRenderRequest(data: unknown): data is RenderRequest {
  return (
    isRecord(data) &&
    data.type === 'render' &&
    Number.isSafeInteger(data.id) &&
    typeof data.markdown === 'string' &&
    isLanguageList(data.languages)
  )
}

/** True for a name the worker could report as a code block language. */
export function isLanguageName(value: unknown): value is string {
  return typeof value === 'string' && LANGUAGE_NAME.test(value)
}

/** Returns the message when it has exactly a known shape, otherwise null. */
export function parseWorkerMessage(data: unknown): WorkerMessage | null {
  if (!isRecord(data)) return null
  switch (data.type) {
    case 'ready':
      return typeof data.highlighting === 'boolean' ? { type: 'ready', highlighting: data.highlighting } : null
    case 'failed':
      return Number.isSafeInteger(data.id) ? { type: 'failed', id: data.id as number } : null
    case 'crashed':
      return { type: 'crashed' }
    case 'result':
      return parseResult(data)
    default:
      return null
  }
}

function parseResult(data: Record<string, unknown>): ResultMessage | null {
  const { id, html, css, errors, missingLanguages } = data
  if (!Number.isSafeInteger(id) || typeof html !== 'string' || typeof css !== 'string') return null
  if (!isErrorList(errors) || !isLanguageList(missingLanguages)) return null
  return { type: 'result', id: id as number, html, css, errors: [...errors], missingLanguages: [...missingLanguages] }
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
