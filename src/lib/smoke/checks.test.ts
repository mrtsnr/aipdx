import { describe, expect, it } from 'vitest'
import {
  attemptResult,
  framesPerSecond,
  isDebugIdentity,
  isSafeLinkTarget,
  refusedByPolicy,
  rounded,
  summarize,
  unexpectedMarkup,
  workerAttemptResult,
  type CheckResult,
} from './checks'

const refused = { failed: true, ending: 'TypeError', violations: 1, directive: 'connect-src' }

describe('refusedByPolicy', () => {
  it('needs both a failure and a violation', () => {
    expect(refusedByPolicy(refused)).toBe(true)
    expect(refusedByPolicy({ ...refused, violations: 0 })).toBe(false)
    expect(refusedByPolicy({ ...refused, failed: false })).toBe(false)
  })

  it('turns an attempt into a row with its facts', () => {
    expect(attemptResult('page-fetch', refused)).toEqual({
      id: 'page-fetch',
      status: 'pass',
      facts: { failed: true, ending: 'TypeError', violations: 1, directive: 'connect-src' },
    })
    expect(attemptResult('page-fetch', { ...refused, violations: 0 }).status).toBe('fail')
  })
})

describe('workerAttemptResult', () => {
  const noEvent = { ...refused, violations: 0, directive: '' }

  it('accepts a failure without an event when the worker policy is in force', () => {
    expect(workerAttemptResult('worker-fetch', noEvent, true).status).toBe('pass')
    expect(workerAttemptResult('worker-fetch', noEvent, true).facts.policyInForce).toBe(true)
  })

  it('fails a failure that only a network error explains', () => {
    expect(workerAttemptResult('worker-fetch', noEvent, false).status).toBe('fail')
  })

  it('fails an attempt that loaded, whatever the policy', () => {
    expect(workerAttemptResult('worker-fetch', { ...noEvent, failed: false }, true).status).toBe('fail')
  })
})

describe('isDebugIdentity', () => {
  const info = {
    webkit_version: '2.52.6',
    identifier: 'io.github.mrtsnr.aipdx.dev',
    data_dir: '/tmp/x/data/io.github.mrtsnr.aipdx.dev',
  }

  it('accepts the .dev identifier with a data directory named after it', () => {
    expect(isDebugIdentity(info)).toBe(true)
    expect(isDebugIdentity({ ...info, data_dir: `${info.data_dir}/` })).toBe(true)
    expect(isDebugIdentity({ ...info, data_dir: 'C:\\Users\\a\\AppData\\io.github.mrtsnr.aipdx.dev' })).toBe(true)
  })

  it('rejects the release identifier and a shared data directory', () => {
    expect(isDebugIdentity({ ...info, identifier: 'io.github.mrtsnr.aipdx' })).toBe(false)
    expect(isDebugIdentity({ ...info, data_dir: '/tmp/x/data/io.github.mrtsnr.aipdx' })).toBe(false)
  })
})

describe('framesPerSecond', () => {
  it('counts intervals over the elapsed time', () => {
    expect(framesPerSecond([0, 16, 32, 48])).toBeCloseTo(62.5)
    expect(framesPerSecond([0, 1000])).toBe(1)
  })

  it('is zero without two distinct frames', () => {
    expect(framesPerSecond([])).toBe(0)
    expect(framesPerSecond([5])).toBe(0)
    expect(framesPerSecond([5, 5])).toBe(0)
  })
})

describe('rounded and summarize', () => {
  it('rounds to one decimal place', () => {
    expect(rounded(60.66)).toBe(60.7)
    expect(rounded(2)).toBe(2)
  })

  it('counts rows by status', () => {
    const rows: CheckResult[] = [
      { id: 'a', status: 'pass', facts: {} },
      { id: 'b', status: 'pass', facts: {} },
      { id: 'c', status: 'fail', facts: {} },
      { id: 'd', status: 'unavailable', facts: {} },
      { id: 'e', status: 'info', facts: {} },
    ]
    expect(summarize(rows)).toEqual({ pass: 2, fail: 1, unavailable: 1, info: 1 })
  })
})

describe('unexpectedMarkup', () => {
  const tags = new Set(['p', 'a'])
  const attributes = new Set(['href'])

  it('lists elements and attributes that are not allowed', () => {
    const root = document.createElement('div')
    root.innerHTML = '<p><a href="#x" onclick="x">a</a><img src="x"></p>'
    expect(unexpectedMarkup(root, tags, attributes)).toEqual(['a@onclick', 'img', 'img@src'])
  })

  it('is empty for allowed markup only', () => {
    const root = document.createElement('div')
    root.innerHTML = '<p><a href="#x">a</a></p>'
    expect(unexpectedMarkup(root, tags, attributes)).toEqual([])
  })
})

describe('isSafeLinkTarget', () => {
  it('accepts fragments and https addresses only', () => {
    expect(isSafeLinkTarget('#frag')).toBe(true)
    expect(isSafeLinkTarget('https://example.com/a')).toBe(true)
    expect(isSafeLinkTarget('http://example.com/')).toBe(false)
    expect(isSafeLinkTarget('javascript:alert(1)')).toBe(false)
    expect(isSafeLinkTarget('tauri://localhost/')).toBe(false)
    expect(isSafeLinkTarget('relative/path')).toBe(false)
  })
})
