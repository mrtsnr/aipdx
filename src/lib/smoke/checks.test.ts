import { describe, expect, it } from 'vitest'
import {
  allPassed,
  attemptResult,
  budgetRestartPassed,
  cancelHeld,
  caughtUpWithinBudgets,
  framesPerSecond,
  highlightPassed,
  isDebugIdentity,
  isSafeLinkTarget,
  refusedByPolicy,
  restartsBounded,
  rounded,
  scriptResult,
  scrollResult,
  summarize,
  unexpectedMarkup,
  type CheckResult,
  type CheckStatus,
} from './checks'
import { CHECK_IDS } from './check-ids'

const refused = { failed: true, ending: 'TypeError', violations: 1, directive: 'connect-src' }

const CONNECT = ['connect-src']

describe('refusedByPolicy', () => {
  it('needs a failure and a violation of a directive that governs the request', () => {
    expect(refusedByPolicy(refused, CONNECT)).toBe(true)
    expect(refusedByPolicy({ ...refused, violations: 0 }, CONNECT)).toBe(false)
    expect(refusedByPolicy({ ...refused, failed: false }, CONNECT)).toBe(false)
    expect(refusedByPolicy({ ...refused, directive: 'img-src' }, CONNECT)).toBe(false)
  })

  it('turns an attempt into a row with its facts', () => {
    expect(attemptResult('page-fetch', refused, CONNECT)).toEqual({
      id: 'page-fetch',
      status: 'pass',
      facts: { failed: true, ending: 'TypeError', violations: 1, directive: 'connect-src' },
    })
    expect(attemptResult('page-fetch', { ...refused, violations: 0 }, CONNECT).status).toBe('fail')
  })
})

describe('scriptResult', () => {
  const ELEMENT = ['script-src-elem', 'script-src']
  const blocked = { executed: false, thrown: '', directives: ['script-src-elem'] }

  it('passes a script that did not run while the policy reported a matching violation', () => {
    expect(scriptResult('inline-script', blocked, ELEMENT)).toEqual({
      id: 'inline-script',
      status: 'pass',
      facts: { executed: false, thrown: '', violations: 1, directive: 'script-src-elem' },
    })
  })

  it('fails a script that did not run without a violation, or with another directive only', () => {
    expect(scriptResult('inline-script', { ...blocked, directives: [] }, ELEMENT).status).toBe('fail')
    expect(scriptResult('inline-script', { ...blocked, directives: ['img-src'] }, ELEMENT).status).toBe('fail')
  })

  it('fails a script that ran, whatever the policy reported', () => {
    expect(scriptResult('inline-script', { ...blocked, executed: true }, ELEMENT).status).toBe('fail')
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

  it('counts rows by status and a row the page expects but lacks as not run', () => {
    const rows: CheckResult[] = [
      { id: 'identity', status: 'pass', facts: {} },
      { id: 'css-supports', status: 'pass', facts: {} },
      { id: 'eval', status: 'fail', facts: {} },
      { id: 'webkit-version', status: 'unavailable', facts: {} },
      { id: 'markdown-reports', status: 'info', facts: {} },
      { id: 'page-fetch', status: 'notRun', facts: {} },
    ]
    const absent = CHECK_IDS.length - rows.length
    expect(summarize(rows)).toEqual({
      pass: 2,
      fail: 1,
      unavailable: 1,
      info: 1,
      notRun: 1 + absent,
      expected: CHECK_IDS.length,
    })
  })
})

describe('allPassed', () => {
  const every = (status: CheckStatus): CheckResult[] => CHECK_IDS.map((id) => ({ id, status, facts: {} }))

  it('holds when every expected row passed or is for information', () => {
    const rows = every('pass').map((row, index) => (index === 0 ? { ...row, status: 'info' as const } : row))
    expect(allPassed(summarize(rows))).toBe(true)
  })

  it('does not hold for a failed, unmeasured or missing row', () => {
    for (const status of ['fail', 'notRun', 'unavailable'] as const) {
      const rows = every('pass').map((row, index) => (index === 1 ? { ...row, status } : row))
      expect(allPassed(summarize(rows)), status).toBe(false)
    }
    expect(allPassed(summarize(every('pass').slice(1)))).toBe(false)
    expect(allPassed(summarize([]))).toBe(false)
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
    expect(isSafeLinkTarget('https://127.0.0.1:39999/a')).toBe(true)
    expect(isSafeLinkTarget('http://127.0.0.1:39999/')).toBe(false)
    expect(isSafeLinkTarget('javascript:alert(1)')).toBe(false)
    expect(isSafeLinkTarget('tauri://localhost/')).toBe(false)
    expect(isSafeLinkTarget('relative/path')).toBe(false)
  })
})

describe('caughtUpWithinBudgets', () => {
  const budgets = { blockMs: 500, languageMs: 5_000 }
  const times = { firstMs: 12, firstPlain: true, prepared: true, prepareMs: 900, againMs: 80, againHighlighted: true }

  it('accepts a plain first render, a preparation and a highlighted render again, each in budget', () => {
    expect(caughtUpWithinBudgets(times, budgets)).toBe(true)
  })

  it('fails a first render that was already highlighted or slow', () => {
    expect(caughtUpWithinBudgets({ ...times, firstPlain: false }, budgets)).toBe(false)
    expect(caughtUpWithinBudgets({ ...times, firstMs: 500 }, budgets)).toBe(false)
  })

  it('fails a preparation that did not succeed or ran past its budget', () => {
    expect(caughtUpWithinBudgets({ ...times, prepared: false }, budgets)).toBe(false)
    expect(caughtUpWithinBudgets({ ...times, prepareMs: 5_000 }, budgets)).toBe(false)
  })

  it('fails a render again that stayed plain or ran past the block budget', () => {
    expect(caughtUpWithinBudgets({ ...times, againHighlighted: false }, budgets)).toBe(false)
    expect(caughtUpWithinBudgets({ ...times, againMs: 500 }, budgets)).toBe(false)
  })
})

describe('cancelHeld', () => {
  it('accepts deliveries of the new content only after the cancel', () => {
    expect(cancelHeld(['old-first', 'new-first', 'new-update'], 1, 'old', 'new')).toBe(true)
    expect(cancelHeld(['new-first'], 0, 'old', 'new')).toBe(true)
  })

  it('fails an old delivery after the cancel, wherever it lands', () => {
    expect(cancelHeld(['old-first', 'new-first', 'old-update', 'new-update'], 1, 'old', 'new')).toBe(false)
    expect(cancelHeld(['new-first', 'old-update'], 0, 'old', 'new')).toBe(false)
  })

  it('fails when the new content never arrived', () => {
    expect(cancelHeld(['old-first'], 1, 'old', 'new')).toBe(false)
    expect(cancelHeld([], 0, 'old', 'new')).toBe(false)
  })
})

describe('restartsBounded', () => {
  it('allows one start plus one restart per overrun', () => {
    expect(restartsBounded(1, 2)).toBe(true)
    expect(restartsBounded(3, 2)).toBe(true)
  })

  it('fails a restart loop and a worker that never started', () => {
    expect(restartsBounded(4, 2)).toBe(false)
    expect(restartsBounded(0, 2)).toBe(false)
  })
})

describe('scrollResult', () => {
  const frames = (fps: number): number[] => Array.from({ length: 121 }, (_, index) => (index * 1_000) / fps)

  it('passes 55 frames per second and more (60 and 56 here)', () => {
    expect(scrollResult(frames(60), 10_000)).toEqual({
      id: 'virtual-list-fps',
      status: 'pass',
      facts: { fps: 60, frames: 121, minFps: 55, rows: 10_000 },
    })
    expect(scrollResult(frames(56), 10_000).status).toBe('pass')
  })

  it('fails a frame rate below 55', () => {
    expect(scrollResult(frames(54), 10_000).status).toBe('fail')
    expect(scrollResult(frames(30), 10_000).status).toBe('fail')
    expect(scrollResult([], 10_000).status).toBe('fail')
  })
})

describe('budgetRestartPassed', () => {
  it('needs the block shown as text after exactly one restart and a wait of the budget', () => {
    expect(budgetRestartPassed('text', 2, 507, 500)).toBe(true)
  })

  it('fails without a restart, with a restart loop, before the budget or with a rendered block', () => {
    expect(budgetRestartPassed('text', 1, 507, 500)).toBe(false)
    expect(budgetRestartPassed('text', 3, 507, 500)).toBe(false)
    expect(budgetRestartPassed('text', 2, 499, 500)).toBe(false)
    expect(budgetRestartPassed('html', 2, 507, 500)).toBe(false)
  })
})

describe('highlightPassed', () => {
  it('needs more than one colour and an adopted style sheet', () => {
    expect(highlightPassed(5, 1)).toBe(true)
    expect(highlightPassed(1, 1)).toBe(false)
    expect(highlightPassed(5, 0)).toBe(false)
  })
})
