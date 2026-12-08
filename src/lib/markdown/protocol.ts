/**
 * Messages between the main thread and the Markdown worker. Worker output is
 * untrusted, so the main thread checks every message against these shapes.
 * Messages carry error codes only, never error text (it can quote transcript content).
 */

export const WORKER_ERROR_CODES = ['highlight_failed', 'language_load_failed'] as const

export type WorkerErrorCode = (typeof WORKER_ERROR_CODES)[number]

export interface RenderRequest {
  type: 'render'
  id: number
  markdown: string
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
}

export interface FailedMessage {
  type: 'failed'
  id: number
}

export type WorkerMessage = ReadyMessage | ResultMessage | FailedMessage

export function isRenderRequest(data: unknown): data is RenderRequest {
  return (
    isRecord(data) &&
    data.type === 'render' &&
    Number.isSafeInteger(data.id) &&
    typeof data.markdown === 'string'
  )
}

/** Returns the message when it has exactly a known shape, otherwise null. */
export function parseWorkerMessage(data: unknown): WorkerMessage | null {
  if (!isRecord(data)) return null
  switch (data.type) {
    case 'ready':
      return typeof data.highlighting === 'boolean' ? { type: 'ready', highlighting: data.highlighting } : null
    case 'failed':
      return Number.isSafeInteger(data.id) ? { type: 'failed', id: data.id as number } : null
    case 'result':
      return parseResult(data)
    default:
      return null
  }
}

function parseResult(data: Record<string, unknown>): ResultMessage | null {
  const { id, html, css, errors } = data
  if (!Number.isSafeInteger(id) || typeof html !== 'string' || typeof css !== 'string') return null
  if (!isErrorList(errors)) return null
  return { type: 'result', id: id as number, html, css, errors: [...errors] }
}

// Each code at most once, so one message cannot flood the error reports.
function isErrorList(value: unknown): value is WorkerErrorCode[] {
  return Array.isArray(value) && value.every(isWorkerErrorCode) && new Set(value).size === value.length
}

function isWorkerErrorCode(value: unknown): value is WorkerErrorCode {
  return (WORKER_ERROR_CODES as readonly unknown[]).includes(value)
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value)
}
