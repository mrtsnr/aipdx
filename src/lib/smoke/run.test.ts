import { describe, expect, it } from 'vitest'
import { CHECK_IDS, type CheckId } from './check-ids'
import type { CheckResult } from './checks'
import { MANUAL_CHECK_IDS, mergeRows, notRunRows, runStep, smokeSteps, type SmokeStep } from './run'
import { smokeEn } from '../i18n/messages'

const ENV = { scratch: document.createElement('div'), scroll: () => undefined }
const SHORT_TIMEOUT_MS = 20

function passRow(id: CheckId): CheckResult {
  return { id, status: 'pass', facts: {} }
}

function step(ids: readonly CheckId[], run: SmokeStep['run']): SmokeStep {
  return { name: 'under-test', ids, run }
}

describe('the rows of the page', () => {
  it('are declared by exactly one step each, or answered by a click', () => {
    const declared = [...smokeSteps(ENV).flatMap((entry) => entry.ids), ...MANUAL_CHECK_IDS]
    expect([...declared].sort()).toEqual([...CHECK_IDS].sort())
  })

  it('all have a label', () => {
    const missing = CHECK_IDS.filter((id) => !Object.hasOwn(smokeEn, `smoke.check.${id}`))
    expect(missing).toEqual([])
  })

  it('start as not run, one per id', () => {
    expect(notRunRows().map(({ id, status }) => [id, status])).toEqual(CHECK_IDS.map((id) => [id, 'notRun']))
  })
})

describe('runStep', () => {
  it('passes on the rows of a step that answered for each of them once', async () => {
    const rows = await runStep(step(['eval', 'inline-script'], () => [passRow('inline-script'), passRow('eval')]))
    expect(rows).toEqual([passRow('eval'), passRow('inline-script')])
  })

  it('fails every row of a step that threw', async () => {
    const rows = await runStep(
      step(['eval', 'inline-script'], () => {
        throw new TypeError('broken')
      }),
    )
    expect(rows).toEqual([
      { id: 'eval', status: 'fail', facts: { step: 'under-test', threw: 'TypeError' } },
      { id: 'inline-script', status: 'fail', facts: { step: 'under-test', threw: 'TypeError' } },
    ])
  })

  it('fails every row of a step that never settles', async () => {
    const rows = await runStep(step(['eval'], () => new Promise<never>(() => undefined)), SHORT_TIMEOUT_MS)
    expect(rows).toEqual([{ id: 'eval', status: 'fail', facts: { step: 'under-test', timedOutAfterMs: SHORT_TIMEOUT_MS } }])
  })

  it('fails a row the step did not return, or returned twice', async () => {
    const rows = await runStep(step(['eval', 'inline-script'], () => [passRow('eval'), passRow('eval')]))
    expect(rows).toEqual([
      { id: 'eval', status: 'fail', facts: { step: 'under-test', answers: 2 } },
      { id: 'inline-script', status: 'fail', facts: { step: 'under-test', answers: 0 } },
    ])
    expect((await runStep(step(['eval'], () => []))).map((row) => row.status)).toEqual(['fail'])
  })

  it('fails every row of a step that returned a row it does not declare', async () => {
    const rows = await runStep(step(['eval'], () => [passRow('eval'), passRow('identity')]))
    expect(rows).toEqual([{ id: 'eval', status: 'fail', facts: { step: 'under-test', undeclaredRows: 'identity' } }])
  })
})

describe('mergeRows', () => {
  it('replaces the rows a step answered and keeps the order of the table', () => {
    const merged = mergeRows(notRunRows(), [passRow('eval')])
    expect(merged.map((row) => row.id)).toEqual([...CHECK_IDS])
    expect(merged.filter((row) => row.status === 'pass').map((row) => row.id)).toEqual(['eval'])
  })
})
