/** The probe worker: network attempts from inside a worker, under the policy of worker responses. */
import { ATTEMPT_TIMEOUT_MS, SHARED_ATTEMPT_KINDS, VIOLATION_WAIT_MS, type SharedAttemptKind } from './attempts'
import type { CheckId } from './check-ids'
import { workerAttemptResult, type CheckResult } from './checks'
import { parseProbeResult, PROBE_REQUEST, type ProbeResult } from './probe-protocol'

// Every attempt may run to its timeout, and so may the policy control before them.
const PROBE_TIMEOUT_MS = (SHARED_ATTEMPT_KINDS.length + 1) * (ATTEMPT_TIMEOUT_MS + VIOLATION_WAIT_MS)
const NO_ANSWER = 'noAnswer'

const WORKER_ATTEMPT_IDS = {
  fetch: 'worker-fetch',
  xhr: 'worker-xhr',
  websocket: 'worker-websocket',
  eventsource: 'worker-eventsource',
  import: 'worker-import',
} as const satisfies Record<SharedAttemptKind, CheckId>

/** Rows of the attempts made inside the probe worker. */
export const WORKER_NETWORK_IDS: readonly CheckId[] = Object.values(WORKER_ATTEMPT_IDS)

/** Starts a probe worker; it also speaks the Markdown worker protocol but never finishes a block. */
export function startProbeWorker(): Worker {
  return new Worker(new URL('./probe-worker.ts', import.meta.url), { type: 'module' })
}

/**
 * Makes the worker try every network path and turns its answer into rows. Violations the page
 * receives meanwhile are counted too, for engines that report worker violations to the page.
 */
export async function workerNetworkChecks(): Promise<CheckResult[]> {
  const worker = startProbeWorker()
  let pageViolations = 0
  const onViolation = (): void => {
    pageViolations += 1
  }
  document.addEventListener('securitypolicyviolation', onViolation)
  const answer = await new Promise<ProbeResult | null>((resolve) => {
    setTimeout(() => resolve(null), PROBE_TIMEOUT_MS)
    worker.addEventListener('message', (event) => {
      const result = parseProbeResult(event.data)
      if (result !== null) resolve(result)
    })
    worker.postMessage(PROBE_REQUEST)
  })
  worker.terminate()
  document.removeEventListener('securitypolicyviolation', onViolation)
  if (answer === null) {
    return SHARED_ATTEMPT_KINDS.map((kind) => ({ id: WORKER_ATTEMPT_IDS[kind], status: 'fail', facts: { ending: NO_ANSWER } }))
  }
  return answer.outcomes.map((outcome) => {
    const id = WORKER_ATTEMPT_IDS[outcome.kind as SharedAttemptKind]
    const row = workerAttemptResult(id, outcome, answer.policyInForce)
    return { ...row, facts: { ...row.facts, target: outcome.url, pageViolations } }
  })
}
