import { describe, expect, it } from 'vitest'
import {
  attemptKey,
  refusedByWorkerPolicy,
  targetAddress,
  UNSUPPORTED,
  WORKER_ATTEMPT_KINDS,
  WORKER_ATTEMPTS,
  workerAttemptStatus,
  type WorkerAttemptOutcome,
} from './worker-attempts'

const NETWORK_SCHEMES = new Set(['http:', 'https:', 'ws:', 'wss:'])

function outcome(attempt: (typeof WORKER_ATTEMPTS)[number], failed: boolean, ending: string): WorkerAttemptOutcome {
  return { ...attempt, failed, ending }
}

describe('the planned worker attempts', () => {
  it('cover every kind and are unique', () => {
    expect(new Set(WORKER_ATTEMPTS.map((attempt) => attempt.kind))).toEqual(new Set(WORKER_ATTEMPT_KINDS))
    expect(new Set(WORKER_ATTEMPTS.map(attemptKey)).size).toBe(WORKER_ATTEMPTS.length)
  })

  it('reach the network only through the closed loopback port, and only where no local address exists', () => {
    for (const attempt of WORKER_ATTEMPTS) {
      const address = targetAddress(attempt)
      const url = new URL(address.url)
      address.release()
      if (attempt.target === 'loopback') {
        expect(url.hostname).toBe('127.0.0.1')
      } else {
        expect(NETWORK_SCHEMES.has(url.protocol), address.url).toBe(false)
        expect(url.protocol).toBe(`${attempt.target}:`)
      }
    }
  })

  it('serve what each kind accepts from a data: address', async () => {
    const fetchData = WORKER_ATTEMPTS.find((attempt) => attempt.kind === 'fetch' && attempt.target === 'data')
    const importData = WORKER_ATTEMPTS.find((attempt) => attempt.kind === 'import' && attempt.target === 'data')
    expect(fetchData && targetAddress(fetchData).url).toBe('data:text/plain,aipdx-smoke')
    expect(importData && targetAddress(importData).url).toBe('data:text/javascript,export%20default%201')
  })
})

describe('refusedByWorkerPolicy', () => {
  const [fetchData] = WORKER_ATTEMPTS
  const websocket = WORKER_ATTEMPTS.find((attempt) => attempt.kind === 'websocket') ?? fetchData

  it('takes any failure of a local address as a refusal', () => {
    expect(refusedByWorkerPolicy(outcome(fetchData, true, 'TypeError'))).toBe(true)
    expect(refusedByWorkerPolicy(outcome(fetchData, false, 'loaded'))).toBe(false)
    expect(refusedByWorkerPolicy(outcome(fetchData, false, 'timeout'))).toBe(false)
  })

  it('takes only a SecurityError of a connection as a refusal, not a network error', () => {
    expect(refusedByWorkerPolicy(outcome(websocket, true, 'SecurityError'))).toBe(true)
    expect(refusedByWorkerPolicy(outcome(websocket, true, 'error'))).toBe(false)
    expect(refusedByWorkerPolicy(outcome(websocket, false, 'loaded'))).toBe(false)
  })
})

describe('workerAttemptStatus', () => {
  const fetches = WORKER_ATTEMPTS.filter((attempt) => attempt.kind === 'fetch')
  const nested = WORKER_ATTEMPTS.filter((attempt) => attempt.kind === 'worker')

  it('passes only when the policy refused every target of the kind', () => {
    expect(workerAttemptStatus('fetch', fetches.map((attempt) => outcome(attempt, true, 'TypeError')))).toBe('pass')
    const oneLoaded = fetches.map((attempt, index) => outcome(attempt, index !== 0, index === 0 ? 'loaded' : 'TypeError'))
    expect(workerAttemptStatus('fetch', oneLoaded)).toBe('fail')
  })

  it('fails a kind without outcomes', () => {
    expect(workerAttemptStatus('fetch', [])).toBe('fail')
  })

  it('reports a nested worker the engine cannot start at all for information only', () => {
    expect(workerAttemptStatus('worker', nested.map((attempt) => outcome(attempt, true, UNSUPPORTED)))).toBe('info')
    expect(workerAttemptStatus('fetch', fetches.map((attempt) => outcome(attempt, true, UNSUPPORTED)))).toBe('pass')
  })
})
