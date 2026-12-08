import { describe, expect, it } from 'vitest'
import {
  isLanguageName,
  MAX_LANGUAGES_PER_MESSAGE,
  NO_HIGHLIGHT_LIMIT,
  parseWorkerMessage,
  parseWorkerRequest,
} from './protocol'

const LIMIT = { lines: 100, length: 1500 }

describe('parseWorkerRequest', () => {
  it('accepts a render and a prepare request and copies only known fields', () => {
    expect(
      parseWorkerRequest({ type: 'render', id: 1, markdown: '# a', languages: ['zig'], highlightLimit: { ...LIMIT, x: 1 } }),
    ).toEqual({ type: 'render', id: 1, markdown: '# a', highlightLimit: LIMIT })
    expect(parseWorkerRequest({ type: 'render', id: 3, markdown: '', highlightLimit: NO_HIGHLIGHT_LIMIT })).toEqual({
      type: 'render',
      id: 3,
      markdown: '',
      highlightLimit: NO_HIGHLIGHT_LIMIT,
    })
    expect(parseWorkerRequest({ type: 'render', id: 4, markdown: 'a', highlightLimit: { lines: 0, length: 0 } })).toMatchObject({
      highlightLimit: { lines: 0, length: 0 },
    })
    expect(parseWorkerRequest({ type: 'prepare', id: 2, language: 'c++', extra: 1 })).toEqual({
      type: 'prepare',
      id: 2,
      language: 'c++',
    })
  })

  const render = { type: 'render', id: 1, markdown: 'a', highlightLimit: LIMIT }
  const prepare = { type: 'prepare', id: 2, language: 'zig' }

  it.each([
    null,
    'render',
    [],
    Object.assign([], render),
    Object.assign([], prepare),
    { ...render, id: 1.5 },
    { ...render, id: '1' },
    { ...render, type: 'x' },
    { ...render, markdown: undefined },
    { ...render, highlightLimit: undefined },
    { ...render, highlightLimit: [100, 1500] },
    { ...render, highlightLimit: { lines: 100 } },
    { ...render, highlightLimit: { ...LIMIT, lines: -1 } },
    { ...render, highlightLimit: { ...LIMIT, length: 1.5 } },
    { ...render, highlightLimit: { ...LIMIT, length: '1500' } },
    { ...render, highlightLimit: { ...LIMIT, lines: Infinity } },
    { ...prepare, id: undefined },
    { ...prepare, language: undefined },
    { ...prepare, language: ['zig'] },
    { ...prepare, language: 'Zig' },
    { ...prepare, language: '../x' },
    { ...prepare, language: 'x'.repeat(65) },
    { ...prepare, type: 'render' },
  ])('rejects %j', (data) => {
    expect(parseWorkerRequest(data)).toBeNull()
  })
})

describe('parseWorkerMessage', () => {
  it('accepts the known shapes and copies only known fields', () => {
    expect(parseWorkerMessage({ type: 'ready', highlighting: true, extra: 1 })).toEqual({ type: 'ready', highlighting: true })
    expect(parseWorkerMessage({ type: 'failed', id: 2, message: 'secret' })).toEqual({ type: 'failed', id: 2 })
    expect(parseWorkerMessage({ type: 'crashed', message: 'secret', stack: 'secret' })).toEqual({ type: 'crashed' })
    expect(parseWorkerMessage({ type: 'prepared', id: 4, ready: false, language: 'secret' })).toEqual({
      type: 'prepared',
      id: 4,
      ready: false,
    })
    expect(
      parseWorkerMessage({
        type: 'result',
        id: 3,
        html: '<p>a</p>',
        css: '',
        errors: ['highlight_failed'],
        missingLanguages: ['zig'],
        oversizedCode: 2,
        stack: 'secret',
      }),
    ).toEqual({
      type: 'result',
      id: 3,
      html: '<p>a</p>',
      css: '',
      errors: ['highlight_failed'],
      missingLanguages: ['zig'],
      oversizedCode: 2,
    })
  })

  it.each([
    null,
    'ready',
    { type: 'ready' },
    { type: 'ready', highlighting: 'yes' },
    { type: 'failed', id: '2' },
    { type: 'prepared', id: 4 },
    { type: 'prepared', id: 4, ready: 'yes' },
    { type: 'prepared', id: 1.5, ready: true },
    { type: 'result', id: 3, html: '', css: '', errors: ['language_load_failed'], missingLanguages: [], oversizedCode: 0 },
    { type: 'result', id: 3, html: 1, css: '', errors: [], missingLanguages: [], oversizedCode: 0 },
    { type: 'result', id: 3, html: '', css: null, errors: [], missingLanguages: [], oversizedCode: 0 },
    { type: 'result', id: 3, html: '', css: '', errors: 'highlight_failed', missingLanguages: [], oversizedCode: 0 },
    { type: 'result', id: 3, html: '', css: '', errors: ['tokenizer failed on: secret'], missingLanguages: [], oversizedCode: 0 },
    { type: 'error', message: 'secret' },
    { type: 'result', id: 3, html: '', css: '', errors: ['highlight_failed', 'highlight_failed'], missingLanguages: [], oversizedCode: 0 },
    { type: 'result', id: 3, html: '', css: '', errors: [] },
    { type: 'result', id: 3, html: '', css: '', errors: [], missingLanguages: ['secret transcript text'], oversizedCode: 0 },
    { type: 'result', id: 3, html: '', css: '', errors: [], missingLanguages: ['x'.repeat(65)], oversizedCode: 0 },
    {
      type: 'result',
      id: 3,
      html: '',
      css: '',
      errors: [],
      missingLanguages: Array.from({ length: MAX_LANGUAGES_PER_MESSAGE + 1 }, (_, index) => `l${index}`),
      oversizedCode: 0,
    },
    { type: 'result', id: 3, html: '', css: '', errors: [], missingLanguages: [] },
    { type: 'result', id: 3, html: '', css: '', errors: [], missingLanguages: [], oversizedCode: -1 },
    { type: 'result', id: 3, html: '', css: '', errors: [], missingLanguages: [], oversizedCode: 0.5 },
    { type: 'result', id: 3, html: '', css: '', errors: [], missingLanguages: [], oversizedCode: '1' },
    { type: 'result', id: 3, html: '', css: '', errors: [], missingLanguages: ['zig', 'zig'], oversizedCode: 0 },
    Object.assign([], { type: 'ready', highlighting: true }),
    Object.assign([], { type: 'result', id: 3, html: '', css: '', errors: [], missingLanguages: [], oversizedCode: 0 }),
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
