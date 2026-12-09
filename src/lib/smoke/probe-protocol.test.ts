import { describe, expect, it } from 'vitest'
import { isProbeRequest, parseProbeResult, PROBE_REQUEST } from './probe-protocol'

const outcome = { kind: 'fetch', url: 'https://example.com/', failed: true, ending: 'TypeError', violations: 0, directive: '' }

describe('probe protocol', () => {
  it('recognises the probe request only', () => {
    expect(isProbeRequest(PROBE_REQUEST)).toBe(true)
    expect(isProbeRequest({ type: 'render', id: 1, markdown: '', languages: [] })).toBe(false)
    expect(isProbeRequest(null)).toBe(false)
  })

  it('parses a well-formed result', () => {
    const result = { type: 'probe-result', policyInForce: true, outcomes: [outcome] }
    expect(parseProbeResult(result)).toEqual(result)
  })

  it('rejects results with a missing or malformed field', () => {
    expect(parseProbeResult({ type: 'probe-result', outcomes: [outcome] })).toBeNull()
    expect(parseProbeResult({ type: 'probe-result', policyInForce: true, outcomes: [{ ...outcome, violations: 'x' }] })).toBeNull()
    expect(parseProbeResult({ type: 'ready', highlighting: true })).toBeNull()
    expect(parseProbeResult([outcome])).toBeNull()
  })
})
