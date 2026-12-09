/** Messages between the smoke page and its probe worker, beside the Markdown worker protocol. */
import type { AttemptOutcome } from './attempts'

export interface ProbeRequest {
  readonly type: 'probe'
}

/** One network attempt made inside the worker. */
export interface WorkerAttemptOutcome extends AttemptOutcome {
  readonly kind: string
  readonly url: string
}

export interface ProbeResult {
  readonly type: 'probe-result'
  /** The worker could not fetch the app's own file: its policy is in force. */
  readonly policyInForce: boolean
  readonly outcomes: readonly WorkerAttemptOutcome[]
}

export const PROBE_REQUEST: ProbeRequest = { type: 'probe' }

export function isProbeRequest(data: unknown): data is ProbeRequest {
  return isRecord(data) && data.type === PROBE_REQUEST.type
}

/** The probe result in `data`; null for any other message. */
export function parseProbeResult(data: unknown): ProbeResult | null {
  if (!isRecord(data) || data.type !== 'probe-result') return null
  const { policyInForce, outcomes } = data
  if (typeof policyInForce !== 'boolean' || !Array.isArray(outcomes) || !outcomes.every(isOutcome)) return null
  return { type: 'probe-result', policyInForce, outcomes }
}

function isOutcome(value: unknown): value is WorkerAttemptOutcome {
  return (
    isRecord(value) &&
    typeof value.kind === 'string' &&
    typeof value.url === 'string' &&
    typeof value.failed === 'boolean' &&
    typeof value.ending === 'string' &&
    Number.isSafeInteger(value.violations) &&
    typeof value.directive === 'string'
  )
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value)
}
