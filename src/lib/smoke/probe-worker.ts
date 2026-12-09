/**
 * Probe worker of the smoke page. It is served like the Markdown worker, so it runs under the
 * policy the app adds to worker responses, and it checks two things there:
 *  - a `probe` request makes every planned attempt from inside the worker, against addresses that
 *    only the policy can refuse, and answers with the outcomes;
 *  - it speaks the Markdown worker protocol but never finishes a render, so a Markdown client
 *    driving it has to terminate it at the block budget and start a fresh one.
 */
import { LOADED, SHARED_RUNNERS, untilEvent, type AttemptRunner } from './attempts'
import { isProbeRequest, type ProbeResult } from './probe-protocol'
import {
  targetAddress,
  UNSUPPORTED,
  WORKER_ATTEMPTS,
  type WorkerAttemptKind,
  type WorkerAttemptOutcome,
} from './worker-attempts'
import type { WorkerMessage } from '../markdown/protocol'

interface ProbeScope {
  postMessage(message: WorkerMessage | ProbeResult): void
  addEventListener(type: 'message', listener: (event: MessageEvent<unknown>) => void): void
}

const scope: ProbeScope = globalThis

/** Longest time a request other than a probe keeps the worker busy. */
const HANG_LIMIT_MS = 60_000

const RUNNERS: Readonly<Record<WorkerAttemptKind, AttemptRunner>> = {
  ...SHARED_RUNNERS,
  worker: startNestedWorker,
}

scope.addEventListener('message', (event) => {
  if (isProbeRequest(event.data)) {
    void probeNetwork()
  } else {
    hangLikeAPathologicalBlock()
  }
})

scope.postMessage({ type: 'ready', highlighting: true })

async function probeNetwork(): Promise<void> {
  const outcomes: WorkerAttemptOutcome[] = []
  for (const attempt of WORKER_ATTEMPTS) {
    const address = targetAddress(attempt)
    const [failed, ending] = await RUNNERS[attempt.kind](address.url)
    address.release()
    outcomes.push({ ...attempt, failed, ending })
  }
  scope.postMessage({ type: 'probe-result', outcomes })
}

/** A worker started from this worker; it loaded when its first message arrives. */
function startNestedWorker(url: string): Promise<readonly [boolean, string]> {
  return untilEvent((done) => {
    if (typeof Worker !== 'function') {
      done(true, UNSUPPORTED)
      return
    }
    const nested = new Worker(url)
    nested.addEventListener('message', () => {
      nested.terminate()
      done(false, LOADED)
    })
    nested.addEventListener('error', (event) => {
      nested.terminate()
      done(true, event.type)
    })
  })
}

/**
 * Blocks the worker as a render that never ends would, until it is terminated. The loop still
 * gives up after `HANG_LIMIT_MS`, far past the block budget, so a client that failed to terminate
 * it does not leave a core spinning for good; it never answers either way.
 */
function hangLikeAPathologicalBlock(): void {
  const giveUpAt = performance.now() + HANG_LIMIT_MS
  while (performance.now() < giveUpAt) {
    // Busy on purpose.
  }
}
