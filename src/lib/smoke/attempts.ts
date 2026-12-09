/**
 * Network attempts the smoke page and its probe worker make on purpose, and how they end. In the
 * page each one targets the closed loopback port, so it fails either way; only the policy
 * violation event the page receives for the target host tells a refusal by the content security
 * policy from a plain network error. WebKit fires no such event inside workers; the worker's
 * targets and rules are in `worker-attempts.ts`.
 *
 * This module runs in the page and in a worker, so it uses no DOM API.
 */

/** Ways to reach the network that exist in both the page and a worker. */
export const SHARED_ATTEMPT_KINDS = ['fetch', 'xhr', 'websocket', 'eventsource', 'import'] as const

export type SharedAttemptKind = (typeof SHARED_ATTEMPT_KINDS)[number]

/** What happened to one attempt. */
export interface AttemptOutcome {
  /** The attempt failed (rejected, threw or fired an error) instead of loading. */
  readonly failed: boolean
  /** Name of the error or event that ended it, or `loaded` / `timeout`. */
  readonly ending: string
  /** Policy violations reported for the target host while it ran. */
  readonly violations: number
  /** The directive the first violation names, or an empty string. */
  readonly directive: string
}

/** Longest wait for an attempt to end; a hung attempt counts as not failed. */
export const ATTEMPT_TIMEOUT_MS = 3_000
/** Longest wait after a failure for the violation report, which the engine queues as a task. */
export const VIOLATION_WAIT_MS = 500

export const LOADED = 'loaded'
export const TIMED_OUT = 'timeout'
const UNNAMED_ERROR = 'error'

/**
 * Loopback with a port no service is expected on. Not port 9 or another port on the browsers'
 * blocked list: WebKit fails those before it even asks the policy, which would hide the check.
 */
const LOOPBACK_TARGET_BASE = 'http://127.0.0.1:39999/smoke/'
const LOOPBACK_WEBSOCKET_BASE = 'ws://127.0.0.1:39999/smoke/'

/** The closed loopback port, in the scheme an attempt kind speaks. */
export function loopbackTarget(kind: string): string {
  return kind === 'websocket' ? `${LOOPBACK_WEBSOCKET_BASE}${kind}` : `${LOOPBACK_TARGET_BASE}${kind}`
}

/** Something that reports policy violations: the document or a worker scope. */
export interface ViolationSource {
  addEventListener(type: 'securitypolicyviolation', listener: (event: SecurityPolicyViolationEvent) => void): void
  removeEventListener(type: 'securitypolicyviolation', listener: (event: SecurityPolicyViolationEvent) => void): void
}

/** Ends with how the attempt ended: `[failed, ending]`. */
export type AttemptRunner = (url: string) => Promise<readonly [boolean, string]>

/** Runners for the attempts available in a worker as well as in the page. */
export const SHARED_RUNNERS: Readonly<Record<SharedAttemptKind, AttemptRunner>> = {
  fetch: (url) => settle(fetch(url, { cache: 'no-store' })),
  import: (url) => settle(import(/* @vite-ignore */ url)),
  xhr: (url) =>
    untilEvent((done) => {
      const request = new XMLHttpRequest()
      request.addEventListener('load', () => done(false, LOADED))
      request.addEventListener('error', (event) => done(true, event.type))
      request.open('get', url)
      request.send()
    }),
  websocket: (url) =>
    untilEvent((done) => {
      const socket = new WebSocket(url)
      socket.addEventListener('open', () => {
        socket.close()
        done(false, LOADED)
      })
      socket.addEventListener('error', (event) => done(true, event.type))
    }),
  eventsource: (url) =>
    untilEvent((done) => {
      const source = new EventSource(url)
      source.addEventListener('open', () => {
        source.close()
        done(false, LOADED)
      })
      source.addEventListener('error', (event) => {
        source.close()
        done(true, event.type)
      })
    }),
}

/** Runs `runner` against `url` and counts the violations `source` reports for its host meanwhile. */
export async function runAttempt(source: ViolationSource, url: string, runner: AttemptRunner): Promise<AttemptOutcome> {
  const seen: string[] = []
  const onViolation = (event: SecurityPolicyViolationEvent): void => {
    if (sameHost(event.blockedURI, url)) seen.push(event.effectiveDirective || event.violatedDirective)
  }
  source.addEventListener('securitypolicyviolation', onViolation)
  try {
    const [failed, ending] = await runner(url)
    if (failed) await waitFor(() => seen.length > 0, VIOLATION_WAIT_MS)
    return { failed, ending, violations: seen.length, directive: seen[0] ?? '' }
  } finally {
    source.removeEventListener('securitypolicyviolation', onViolation)
  }
}

/** True when `blocked` (a violation's `blockedURI`) names the host of `target`. */
export function sameHost(blocked: string, target: string): boolean {
  try {
    return new URL(blocked).host === new URL(target).host
  } catch {
    return false
  }
}

/** Resolves once `condition` holds or after `limitMs`, checking on every task. */
export async function waitFor(condition: () => boolean, limitMs: number): Promise<void> {
  const deadline = performance.now() + limitMs
  while (!condition() && performance.now() < deadline) await nextTask()
}

/** Runs `start` and resolves with the first `done`; a constructor that throws counts as a failure. */
export function untilEvent(start: (done: (failed: boolean, ending: string) => void) => void): Promise<readonly [boolean, string]> {
  return new Promise((resolve) => {
    const timer = setTimeout(() => resolve([false, TIMED_OUT]), ATTEMPT_TIMEOUT_MS)
    const done = (failed: boolean, ending: string): void => {
      clearTimeout(timer)
      resolve([failed, ending])
    }
    try {
      start(done)
    } catch (error) {
      done(true, errorName(error))
    }
  })
}

/** The `name` of a thrown error or DOMException (not an Error in every engine); `error` otherwise. */
export function errorName(error: unknown): string {
  if (typeof error !== 'object' || error === null || !('name' in error)) return UNNAMED_ERROR
  return typeof error.name === 'string' ? error.name : UNNAMED_ERROR
}

function nextTask(): Promise<void> {
  return new Promise((resolve) => setTimeout(resolve, 0))
}

function settle(work: Promise<unknown>): Promise<readonly [boolean, string]> {
  return untilEvent((done) => {
    work.then(
      () => done(false, LOADED),
      (error: unknown) => done(true, errorName(error)),
    )
  })
}
