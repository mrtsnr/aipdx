import { describe, expect, it } from 'vitest'
import { linkCheck, mxssCheck } from './sanitizer-probes'
import samples from './samples.json'

describe('sanitizer checks', () => {
  it('pass every mutation XSS candidate through the sanitizer into the container', async () => {
    const row = await mxssCheck(document.createElement('div'))
    expect(row.status).toBe('pass')
    expect(row.facts).toMatchObject({ vectors: samples.mxss.length, failed: '', violations: 0 })
  })

  it('leave only fragment and https link targets', async () => {
    const row = await linkCheck(document.createElement('div'))
    expect(row.status).toBe('pass')
    expect(row.facts).toMatchObject({ vectors: samples.links.length, failed: '', violations: 0 })
  })
})
