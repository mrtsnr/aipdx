import { describe, expect, it } from 'vitest'
import { isRenderRequest, parseWorkerMessage } from './protocol'

describe('isRenderRequest', () => {
  it('accepts a render request', () => {
    expect(isRenderRequest({ type: 'render', id: 1, markdown: '# a' })).toBe(true)
  })

  it.each([null, 'render', [], Object.assign([], { type: 'render', id: 1, markdown: 'a' }), { type: 'render', id: 1.5, markdown: '' }, { type: 'render', id: 1 }, { type: 'x', id: 1, markdown: '' }])(
    'rejects %j',
    (data) => {
      expect(isRenderRequest(data)).toBe(false)
    },
  )
})

describe('parseWorkerMessage', () => {
  it('accepts the known shapes and copies only known fields', () => {
    expect(parseWorkerMessage({ type: 'ready', highlighting: true, extra: 1 })).toEqual({ type: 'ready', highlighting: true })
    expect(parseWorkerMessage({ type: 'failed', id: 2, message: 'secret' })).toEqual({ type: 'failed', id: 2 })
    expect(
      parseWorkerMessage({ type: 'result', id: 3, html: '<p>a</p>', css: '', errors: ['highlight_failed'], stack: 'secret' }),
    ).toEqual({ type: 'result', id: 3, html: '<p>a</p>', css: '', errors: ['highlight_failed'] })
  })

  it.each([
    null,
    'ready',
    { type: 'ready' },
    { type: 'ready', highlighting: 'yes' },
    { type: 'failed', id: '2' },
    { type: 'result', id: 3, html: 1, css: '', errors: [] },
    { type: 'result', id: 3, html: '', css: null, errors: [] },
    { type: 'result', id: 3, html: '', css: '', errors: 'highlight_failed' },
    { type: 'result', id: 3, html: '', css: '', errors: ['tokenizer failed on: secret'] },
    { type: 'error', message: 'secret' },
    { type: 'result', id: 3, html: '', css: '', errors: ['highlight_failed', 'highlight_failed'] },
    Object.assign([], { type: 'ready', highlighting: true }),
    Object.assign([], { type: 'result', id: 3, html: '', css: '', errors: [] }),
  ])('rejects %j', (data) => {
    expect(parseWorkerMessage(data)).toBeNull()
  })
})
