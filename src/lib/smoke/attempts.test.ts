import { afterEach, describe, expect, it, vi } from 'vitest'
import {
  ATTEMPT_TIMEOUT_MS,
  LOADED,
  loopbackTarget,
  runAttempt,
  sameHost,
  TIMED_OUT,
  untilEvent,
  type ViolationSource,
} from './attempts'

type Listener = (event: SecurityPolicyViolationEvent) => void

/** A violation source the test fires events on. */
function fakeSource(): ViolationSource & { fire(blockedURI: string, directive: string): void; count(): number } {
  const listeners = new Set<Listener>()
  return {
    addEventListener: (_type, listener) => listeners.add(listener),
    removeEventListener: (_type, listener) => listeners.delete(listener),
    fire: (blockedURI, directive) => {
      const event = { blockedURI, effectiveDirective: directive, violatedDirective: directive }
      for (const listener of listeners) listener(event as SecurityPolicyViolationEvent)
    },
    count: () => listeners.size,
  }
}

afterEach(() => {
  vi.useRealTimers()
})

describe('targets', () => {
  it('keep every page attempt on loopback, in the scheme of the kind', () => {
    expect(loopbackTarget('fetch')).toBe('http://127.0.0.1:39999/smoke/fetch')
    expect(loopbackTarget('websocket')).toBe('ws://127.0.0.1:39999/smoke/websocket')
  })
})

describe('sameHost', () => {
  it('compares hosts with their ports', () => {
    expect(sameHost('http://127.0.0.1:39999/a', 'ws://127.0.0.1:39999/b')).toBe(true)
    expect(sameHost('http://127.0.0.1:39998/a', 'http://127.0.0.1:39999/a')).toBe(false)
    expect(sameHost('http://127.0.0.1:39999', 'http://127.0.0.1:39999/x.js')).toBe(true)
  })

  it('is false for values that are not addresses', () => {
    expect(sameHost('inline', 'http://127.0.0.1:39999/')).toBe(false)
    expect(sameHost('eval', 'http://127.0.0.1:39999/')).toBe(false)
  })
})

describe('runAttempt', () => {
  it('counts the violations for the target host only', async () => {
    const source = fakeSource()
    const outcome = await runAttempt(source, 'http://127.0.0.1:39999/a', async () => {
      source.fire('http://127.0.0.1:39998/a', 'img-src')
      source.fire('http://127.0.0.1:39999/a', 'connect-src')
      return [true, 'TypeError']
    })
    expect(outcome).toEqual({ failed: true, ending: 'TypeError', violations: 1, directive: 'connect-src' })
    expect(source.count()).toBe(0)
  })

  it('waits for a violation reported after the failure', async () => {
    const source = fakeSource()
    const outcome = await runAttempt(source, 'http://127.0.0.1:39999/a', async () => {
      setTimeout(() => source.fire('http://127.0.0.1:39999/a', 'connect-src'), 10)
      return [true, 'error']
    })
    expect(outcome.violations).toBe(1)
  })

  it('reports a failure without a violation as such', async () => {
    const outcome = await runAttempt(fakeSource(), 'http://127.0.0.1:39999/a', async () => [true, 'TypeError'])
    expect(outcome).toEqual({ failed: true, ending: 'TypeError', violations: 0, directive: '' })
  })
})

describe('untilEvent', () => {
  it('takes the first outcome', async () => {
    await expect(
      untilEvent((done) => {
        done(false, LOADED)
        done(true, 'error')
      }),
    ).resolves.toEqual([false, LOADED])
  })

  it('turns a constructor that throws into a failure', async () => {
    await expect(
      untilEvent(() => {
        throw new DOMException('refused', 'SecurityError')
      }),
    ).resolves.toEqual([true, 'SecurityError'])
  })

  it('treats an attempt that never ends as not failed', async () => {
    vi.useFakeTimers()
    const outcome = untilEvent(() => {})
    vi.advanceTimersByTime(ATTEMPT_TIMEOUT_MS)
    await expect(outcome).resolves.toEqual([false, TIMED_OUT])
  })
})
