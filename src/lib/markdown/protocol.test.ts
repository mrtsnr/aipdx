import { describe, expect, it } from 'vitest'
import { isLanguageName, isRenderRequest, MAX_LANGUAGES_PER_MESSAGE, parseWorkerMessage } from './protocol'

describe('isRenderRequest', () => {
  it('accepts a render request', () => {
    expect(isRenderRequest({ type: 'render', id: 1, markdown: '# a', languages: [] })).toBe(true)
    expect(isRenderRequest({ type: 'render', id: 1, markdown: '# a', languages: ['zig', 'c++', 'f#'] })).toBe(true)
  })

  const request = { type: 'render', id: 1, markdown: 'a', languages: [] }

  it.each([
    null,
    'render',
    [],
    Object.assign([], request),
    { ...request, id: 1.5 },
    { type: 'render', id: 1, markdown: 'a' },
    { ...request, type: 'x' },
    { ...request, markdown: undefined },
    { ...request, languages: 'zig' },
    { ...request, languages: ['Zig'] },
    { ...request, languages: ['../x'] },
    { ...request, languages: ['zig', 'zig'] },
    { ...request, languages: Array.from({ length: MAX_LANGUAGES_PER_MESSAGE + 1 }, (_, index) => `l${index}`) },
  ])(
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
    expect(parseWorkerMessage({ type: 'crashed', message: 'secret', stack: 'secret' })).toEqual({ type: 'crashed' })
    expect(
      parseWorkerMessage({
        type: 'result',
        id: 3,
        html: '<p>a</p>',
        css: '',
        errors: ['highlight_failed'],
        missingLanguages: ['zig'],
        stack: 'secret',
      }),
    ).toEqual({ type: 'result', id: 3, html: '<p>a</p>', css: '', errors: ['highlight_failed'], missingLanguages: ['zig'] })
  })

  it.each([
    null,
    'ready',
    { type: 'ready' },
    { type: 'ready', highlighting: 'yes' },
    { type: 'failed', id: '2' },
    { type: 'result', id: 3, html: 1, css: '', errors: [], missingLanguages: [] },
    { type: 'result', id: 3, html: '', css: null, errors: [], missingLanguages: [] },
    { type: 'result', id: 3, html: '', css: '', errors: 'highlight_failed', missingLanguages: [] },
    { type: 'result', id: 3, html: '', css: '', errors: ['tokenizer failed on: secret'], missingLanguages: [] },
    { type: 'error', message: 'secret' },
    { type: 'result', id: 3, html: '', css: '', errors: ['highlight_failed', 'highlight_failed'], missingLanguages: [] },
    { type: 'result', id: 3, html: '', css: '', errors: [] },
    { type: 'result', id: 3, html: '', css: '', errors: [], missingLanguages: ['secret transcript text'] },
    { type: 'result', id: 3, html: '', css: '', errors: [], missingLanguages: ['x'.repeat(65)] },
    Object.assign([], { type: 'ready', highlighting: true }),
    Object.assign([], { type: 'result', id: 3, html: '', css: '', errors: [], missingLanguages: [] }),
  ])('rejects %j', (data) => {
    expect(parseWorkerMessage(data)).toBeNull()
  })
})

describe('isLanguageName', () => {
  it.each(['zig', 'c++', 'f#', 'objective-c', '1c', 'x'.repeat(64)])('accepts %j', (name) => {
    expect(isLanguageName(name)).toBe(true)
  })

  it.each(['', 'Zig', 'a b', '../etc', 'x'.repeat(65), 'zig\n', 1, null])('rejects %j', (name) => {
    expect(isLanguageName(name)).toBe(false)
  })
})
