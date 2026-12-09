import { afterEach, describe, expect, it, vi } from 'vitest'
import { PROBE_REQUEST } from './probe-protocol'
import { REFUSAL_RULES, WORKER_ATTEMPTS } from './worker-attempts'
import { WORKER_NETWORK_IDS, workerNetworkChecks, workerRows, type ProbeWorker } from './worker-probes'

type MessageListener = (event: MessageEvent<unknown>) => void

/** A probe worker that answers the probe request with `answer`, or never when it is undefined. */
function fakeWorker(answer?: unknown): ProbeWorker & { readonly terminated: () => boolean } {
  const listeners: MessageListener[] = []
  let terminated = false
  const worker = {
    addEventListener: (_type: string, listener: MessageListener) => listeners.push(listener),
    postMessage: (message: unknown) => {
      if (message !== PROBE_REQUEST || answer === undefined) return
      queueMicrotask(() => listeners.forEach((listener) => listener(new MessageEvent('message', { data: answer }))))
    },
    terminate: () => {
      terminated = true
    },
    terminated: () => terminated,
  }
  return worker as unknown as ProbeWorker & { readonly terminated: () => boolean }
}

const refusedAll = WORKER_ATTEMPTS.map((attempt) => ({
  ...attempt,
  failed: true,
  ending: REFUSAL_RULES[attempt.kind] === 'securityError' ? 'SecurityError' : 'TypeError',
}))

afterEach(() => {
  vi.useRealTimers()
})

describe('workerNetworkChecks', () => {
  it('passes every row when the worker policy refused every attempt', async () => {
    const worker = fakeWorker({ type: 'probe-result', outcomes: refusedAll })
    const rows = await workerNetworkChecks(() => worker)
    expect(rows.map((row) => [row.id, row.status])).toEqual(WORKER_NETWORK_IDS.map((id) => [id, 'pass']))
    expect(rows[0].facts).toEqual({ rule: 'anyFailure', endings: 'data:TypeError,blob:TypeError' })
    expect(worker.terminated()).toBe(true)
  })

  it('fails every row when the worker never answers', async () => {
    vi.useFakeTimers()
    const worker = fakeWorker()
    const rows = workerNetworkChecks(() => worker)
    await vi.runAllTimersAsync()
    expect((await rows).map((row) => [row.id, row.status])).toEqual(WORKER_NETWORK_IDS.map((id) => [id, 'fail']))
    expect(worker.terminated()).toBe(true)
  })

  it('fails every row when the answer leaves out a planned attempt', async () => {
    vi.useFakeTimers()
    const rows = workerNetworkChecks(() => fakeWorker({ type: 'probe-result', outcomes: refusedAll.slice(1) }))
    await vi.runAllTimersAsync()
    expect((await rows).every((row) => row.status === 'fail')).toBe(true)
  })
})

describe('workerRows', () => {
  it('fails the row of a kind whose local address loaded, and only that row', () => {
    const outcomes = refusedAll.map((outcome) =>
      outcome.kind === 'import' && outcome.target === 'blob' ? { ...outcome, failed: false, ending: 'loaded' } : outcome,
    )
    const failed = workerRows(outcomes).filter((row) => row.status === 'fail')
    expect(failed.map((row) => [row.id, row.facts.endings])).toEqual([['worker-import', 'data:TypeError,blob:loaded']])
  })

  it('fails a connection that ended in a network error instead of a SecurityError', () => {
    const outcomes = refusedAll.map((outcome) => (outcome.kind === 'websocket' ? { ...outcome, ending: 'error' } : outcome))
    expect(workerRows(outcomes).find((row) => row.id === 'worker-websocket')?.status).toBe('fail')
  })
})
