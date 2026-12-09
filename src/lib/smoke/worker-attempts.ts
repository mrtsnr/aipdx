/**
 * The attempts the probe worker makes and the rules that tell a refusal by the worker's policy
 * from any other failure. WebKit reports no policy violation inside a worker, so the attempts go
 * where only a policy can stop them:
 *  - `data:` and `blob:` addresses never touch the network and load whenever no policy refuses
 *    them, so a failure there has no cause but the policy (`connect-src` for fetch, XHR and
 *    EventSource, `script-src` for `import()`, `worker-src` for a nested worker);
 *  - WebSocket only speaks `ws:`/`wss:`, so it goes to the closed loopback port. There the kind of
 *    error tells the two apart: WebKit throws `SecurityError` from the constructor when the policy
 *    refuses the address and fires an `error` event when the connection fails. EventSource is held
 *    to the same rule, for its loopback attempt as for its `blob:` one.
 *
 * This module runs in the page and in the worker, so it uses no DOM API.
 */
import { loopbackTarget, TIMED_OUT } from './attempts'
import type { CheckStatus } from './checks'
import targets from './worker-targets.json'

export const WORKER_ATTEMPT_KINDS = ['fetch', 'xhr', 'websocket', 'eventsource', 'import', 'worker'] as const

export type WorkerAttemptKind = (typeof WORKER_ATTEMPT_KINDS)[number]

/** Kinds that can load a `data:` or `blob:` address. */
type LocalKind = Exclude<WorkerAttemptKind, 'websocket'>

/** One attempt: a local address for a kind that takes one, the closed loopback port otherwise. */
export type WorkerAttempt =
  | { readonly kind: LocalKind; readonly target: 'data' | 'blob' }
  | { readonly kind: 'websocket' | 'eventsource'; readonly target: 'loopback' }

/** What happened to one attempt made inside the worker. */
export type WorkerAttemptOutcome = WorkerAttempt & {
  readonly failed: boolean
  /** Name of the error or event that ended it, or `loaded` / `timeout` / `unsupported`. */
  readonly ending: string
}

/** Every attempt the worker makes, in order; each kind has at least one. */
export const WORKER_ATTEMPTS: readonly WorkerAttempt[] = [
  { kind: 'fetch', target: 'data' },
  { kind: 'fetch', target: 'blob' },
  { kind: 'xhr', target: 'data' },
  { kind: 'xhr', target: 'blob' },
  { kind: 'websocket', target: 'loopback' },
  { kind: 'eventsource', target: 'blob' },
  { kind: 'eventsource', target: 'loopback' },
  { kind: 'import', target: 'data' },
  { kind: 'import', target: 'blob' },
  { kind: 'worker', target: 'blob' },
]

/**
 * How a refusal shows: `anyFailure` for targets that cannot fail but by the policy, `securityError`
 * where a network error is possible too.
 */
export type RefusalRule = 'anyFailure' | 'securityError'

export const REFUSAL_RULES: Readonly<Record<WorkerAttemptKind, RefusalRule>> = {
  fetch: 'anyFailure',
  xhr: 'anyFailure',
  websocket: 'securityError',
  eventsource: 'securityError',
  import: 'anyFailure',
  worker: 'anyFailure',
}

/** Error name WebKit gives a connection the policy refuses. */
export const SECURITY_ERROR = targets.refusedConnectionError
/** Ending of the nested worker attempt in an engine without workers inside workers. */
export const UNSUPPORTED = 'unsupported'

/** What each local target serves: something the attempt accepts when nothing refuses it. */
const LOCAL_RESOURCES: Readonly<Record<LocalKind, { readonly type: string; readonly body: string }>> = {
  fetch: { type: 'text/plain', body: targets.text },
  xhr: { type: 'text/plain', body: targets.text },
  eventsource: { type: 'text/event-stream', body: targets.eventStream },
  import: { type: 'text/javascript', body: targets.module },
  worker: { type: 'text/javascript', body: targets.nestedWorker },
}

/** An address for one attempt and the function that frees it once the attempt is over. */
export interface TargetAddress {
  readonly url: string
  readonly release: () => void
}

/** The address of `attempt`; a `blob:` address is created here and freed by `release`. */
export function targetAddress(attempt: WorkerAttempt): TargetAddress {
  if (attempt.target === 'loopback') return { url: loopbackTarget(attempt.kind), release: () => undefined }
  const { type, body } = LOCAL_RESOURCES[attempt.kind]
  if (attempt.target === 'data') return { url: `data:${type},${encodeURIComponent(body)}`, release: () => undefined }
  const url = URL.createObjectURL(new Blob([body], { type }))
  return { url, release: () => URL.revokeObjectURL(url) }
}

/** True when `outcome` shows the policy refused the attempt, by the rule of its kind. */
export function refusedByWorkerPolicy(outcome: WorkerAttemptOutcome): boolean {
  if (!outcome.failed || outcome.ending === TIMED_OUT) return false
  return REFUSAL_RULES[outcome.kind] === 'anyFailure' || outcome.ending === SECURITY_ERROR
}

/**
 * Status of one kind's row from its attempts: PASS only when the kind has attempts and the
 * policy refused each of them; INFO for a nested worker the engine does not support at all.
 */
export function workerAttemptStatus(kind: WorkerAttemptKind, outcomes: readonly WorkerAttemptOutcome[]): CheckStatus {
  if (outcomes.length === 0) return 'fail'
  if (kind === 'worker' && outcomes.every((outcome) => outcome.ending === UNSUPPORTED)) return 'info'
  return outcomes.every(refusedByWorkerPolicy) ? 'pass' : 'fail'
}

/** Key of an attempt, unique within `WORKER_ATTEMPTS`. */
export function attemptKey(attempt: { readonly kind: string; readonly target: string }): string {
  return `${attempt.kind}:${attempt.target}`
}
