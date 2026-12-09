/**
 * Probe worker of the smoke page. It is served like the Markdown worker, so it runs under the
 * policy the app adds to worker responses, and it checks two things there:
 *  - a `probe` request first checks that the policy is in force (the app's own file is refused),
 *    then makes every network attempt from inside the worker and answers with the outcomes;
 *  - it speaks the Markdown worker protocol but never finishes a render, so a Markdown client
 *    driving it has to terminate it at the block budget and start a fresh one.
 */
import {
  policyRefusesOwnFiles,
  runAttempt,
  SHARED_ATTEMPT_KINDS,
  SHARED_RUNNERS,
  WORKER_TARGETS,
  type ViolationSource,
} from './attempts'
import { isProbeRequest, type ProbeResult, type WorkerAttemptOutcome } from './probe-protocol'
import type { WorkerMessage } from '../markdown/protocol'

interface ProbeScope extends ViolationSource {
  postMessage(message: WorkerMessage | ProbeResult): void
  addEventListener(type: 'message', listener: (event: MessageEvent<unknown>) => void): void
  addEventListener(type: 'securitypolicyviolation', listener: (event: SecurityPolicyViolationEvent) => void): void
}

const scope: ProbeScope = globalThis

scope.addEventListener('message', (event) => {
  if (isProbeRequest(event.data)) {
    void probeNetwork()
  } else {
    hangLikeAPathologicalBlock()
  }
})

scope.postMessage({ type: 'ready', highlighting: true })

async function probeNetwork(): Promise<void> {
  const policyInForce = await policyRefusesOwnFiles()
  const outcomes: WorkerAttemptOutcome[] = []
  for (const kind of SHARED_ATTEMPT_KINDS) {
    const url = WORKER_TARGETS[kind]
    outcomes.push({ kind, url, ...(await runAttempt(scope, url, SHARED_RUNNERS[kind])) })
  }
  scope.postMessage({ type: 'probe-result', policyInForce, outcomes })
}

// Blocks the worker until it is terminated, as a render that never ends would.
function hangLikeAPathologicalBlock(): void {
  for (;;) {
    // Busy on purpose; only terminate() ends this loop.
  }
}
