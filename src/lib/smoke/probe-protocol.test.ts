import { describe, expect, it } from 'vitest'
import { isProbeRequest, parseProbeResult, PROBE_REQUEST } from './probe-protocol'
import { WORKER_ATTEMPTS } from './worker-attempts'

const outcomes = WORKER_ATTEMPTS.map((attempt) => ({ ...attempt, failed: true, ending: 'TypeError' }))

describe('probe protocol', () => {
  it('recognises the probe request only', () => {
    expect(isProbeRequest(PROBE_REQUEST)).toBe(true)
    expect(isProbeRequest({ type: 'render', id: 1, markdown: '', languages: [] })).toBe(false)
    expect(isProbeRequest(null)).toBe(false)
  })

  it('parses a result with one outcome for each planned attempt, in any order', () => {
    const result = { type: 'probe-result', outcomes: [...outcomes].reverse() }
    expect(parseProbeResult(result)).toEqual(result)
  })

  it('rejects a result that leaves out, repeats or adds an attempt', () => {
    expect(parseProbeResult({ type: 'probe-result', outcomes: [] })).toBeNull()
    expect(parseProbeResult({ type: 'probe-result', outcomes: outcomes.slice(1) })).toBeNull()
    expect(parseProbeResult({ type: 'probe-result', outcomes: [...outcomes.slice(1), outcomes[1]] })).toBeNull()
    expect(parseProbeResult({ type: 'probe-result', outcomes: [...outcomes, { ...outcomes[0], target: 'loopback' }] })).toBeNull()
    const unplanned = { ...outcomes[0], kind: 'beacon' }
    expect(parseProbeResult({ type: 'probe-result', outcomes: [unplanned, ...outcomes.slice(1)] })).toBeNull()
  })

  it('rejects results with a missing or malformed field', () => {
    expect(parseProbeResult({ type: 'probe-result' })).toBeNull()
    const malformed = [{ ...outcomes[0], failed: 'yes' }, ...outcomes.slice(1)]
    expect(parseProbeResult({ type: 'probe-result', outcomes: malformed })).toBeNull()
    const noEnding = [{ kind: 'fetch', target: 'data', failed: true }, ...outcomes.slice(1)]
    expect(parseProbeResult({ type: 'probe-result', outcomes: noEnding })).toBeNull()
    expect(parseProbeResult({ type: 'ready', highlighting: true })).toBeNull()
    expect(parseProbeResult(outcomes)).toBeNull()
  })
})
