/** Messages between the smoke page and its probe worker, beside the Markdown worker protocol. */
import { attemptKey, WORKER_ATTEMPTS, type WorkerAttemptOutcome } from './worker-attempts'

export interface ProbeRequest {
  readonly type: 'probe'
}

export interface ProbeResult {
  readonly type: 'probe-result'
  /** One outcome for each planned attempt, in any order. */
  readonly outcomes: readonly WorkerAttemptOutcome[]
}

export const PROBE_REQUEST: ProbeRequest = { type: 'probe' }

const PLANNED: ReadonlySet<string> = new Set(WORKER_ATTEMPTS.map(attemptKey))

export function isProbeRequest(data: unknown): data is ProbeRequest {
  return isRecord(data) && data.type === PROBE_REQUEST.type
}

/**
 * The probe result in `data`; null for any other message, and for a result that leaves out a
 * planned attempt, repeats one or adds one that was not planned.
 */
export function parseProbeResult(data: unknown): ProbeResult | null {
  if (!isRecord(data) || data.type !== 'probe-result') return null
  const { outcomes } = data
  if (!Array.isArray(outcomes) || !outcomes.every(isOutcome)) return null
  const keys = new Set(outcomes.map(attemptKey))
  if (keys.size !== outcomes.length || keys.size !== PLANNED.size) return null
  return { type: 'probe-result', outcomes }
}

function isOutcome(value: unknown): value is WorkerAttemptOutcome {
  if (!isRecord(value) || typeof value.kind !== 'string' || typeof value.target !== 'string') return false
  return (
    PLANNED.has(attemptKey({ kind: value.kind, target: value.target })) &&
    typeof value.failed === 'boolean' &&
    typeof value.ending === 'string'
  )
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value)
}
