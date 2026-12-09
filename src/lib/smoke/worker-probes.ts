/** The probe worker: network attempts from inside a worker, under the policy of worker responses. */
import { ATTEMPT_TIMEOUT_MS } from './attempts'
import type { CheckId } from './check-ids'
import type { CheckResult } from './checks'
import { parseProbeResult, PROBE_REQUEST, type ProbeResult } from './probe-protocol'
import {
  REFUSAL_RULES,
  WORKER_ATTEMPT_KINDS,
  WORKER_ATTEMPTS,
  workerAttemptStatus,
  type WorkerAttemptKind,
  type WorkerAttemptOutcome,
} from './worker-attempts'

// Every attempt may run to its timeout; one more for starting the worker.
const PROBE_TIMEOUT_MS = (WORKER_ATTEMPTS.length + 1) * ATTEMPT_TIMEOUT_MS
const NO_ANSWER = 'noAnswer'
const LIST_SEPARATOR = ','
const PAIR_SEPARATOR = ':'

const WORKER_ATTEMPT_IDS = {
  fetch: 'worker-fetch',
  xhr: 'worker-xhr',
  websocket: 'worker-websocket',
  eventsource: 'worker-eventsource',
  import: 'worker-import',
  worker: 'worker-nested-worker',
} as const satisfies Record<WorkerAttemptKind, CheckId>

/** Rows of the attempts made inside the probe worker. */
export const WORKER_NETWORK_IDS: readonly CheckId[] = Object.values(WORKER_ATTEMPT_IDS)

/** The parts of a worker the probe uses. */
export type ProbeWorker = Pick<Worker, 'postMessage' | 'terminate' | 'addEventListener'>

/** Starts a probe worker; it also speaks the Markdown worker protocol but never finishes a block. */
export function startProbeWorker(): Worker {
  return new Worker(new URL('./probe-worker.ts', import.meta.url), { type: 'module' })
}

/**
 * Makes the worker try every planned attempt and turns its answer into one row per kind. A worker
 * that does not answer, or answers with a result that is not exactly the plan, fails every row.
 */
export async function workerNetworkChecks(start: () => ProbeWorker = startProbeWorker): Promise<CheckResult[]> {
  const worker = start()
  let timer: ReturnType<typeof setTimeout> | undefined
  const answer = await new Promise<ProbeResult | null>((resolve) => {
    timer = setTimeout(() => resolve(null), PROBE_TIMEOUT_MS)
    worker.addEventListener('message', (event: MessageEvent<unknown>) => {
      const result = parseProbeResult(event.data)
      if (result !== null) resolve(result)
    })
    worker.postMessage(PROBE_REQUEST)
  })
  clearTimeout(timer)
  worker.terminate()
  if (answer === null) {
    return WORKER_ATTEMPT_KINDS.map((kind) => ({ id: WORKER_ATTEMPT_IDS[kind], status: 'fail', facts: { ending: NO_ANSWER } }))
  }
  return workerRows(answer.outcomes)
}

/** One row per kind: its status by the kind's refusal rule, the ending of each target as facts. */
export function workerRows(outcomes: readonly WorkerAttemptOutcome[]): CheckResult[] {
  return WORKER_ATTEMPT_KINDS.map((kind) => {
    const own = outcomes.filter((outcome) => outcome.kind === kind)
    return {
      id: WORKER_ATTEMPT_IDS[kind],
      status: workerAttemptStatus(kind, own),
      facts: {
        rule: REFUSAL_RULES[kind],
        endings: own.map((outcome) => `${outcome.target}${PAIR_SEPARATOR}${outcome.ending}`).join(LIST_SEPARATOR),
      },
    }
  })
}
