import { describe, expect, expectTypeOf, it } from 'vitest'
import {
  createTranslator,
  en,
  LOCALE,
  plural,
  t,
  type Dictionary,
  type MessageKey,
  type PluralForms,
  type PluralMessageKey,
} from './messages'

const fixture = {
  greeting: 'Hello, {name}!',
  total: 'Total: {amount}',
  repeated: '{name} and {name}',
  unfilled: 'Missing {nothing}',
  named: 'Open {fileName} in {dir_2}',
  sessions: { one: '{count} session', other: '{count} sessions' },
  results: { other: '{count} results for {query}' },
} as const satisfies Dictionary

const fixtureTranslator = createTranslator(fixture, LOCALE)

describe('t', () => {
  it('returns the English text for a key', () => {
    expect(t('route.usage')).toBe(en['route.usage'])
    expect(t('route.notFound')).toBe('Page not found')
  })

  it('fills every placeholder and formats numbers for the locale', () => {
    expect(fixtureTranslator.t('greeting', { name: 'Ada' })).toBe('Hello, Ada!')
    expect(fixtureTranslator.t('total', { amount: 1234567 })).toBe('Total: 1,234,567')
    expect(fixtureTranslator.t('repeated', { name: 'x' })).toBe('x and x')
  })

  it('fills placeholders whose names hold capitals, digits and underscores', () => {
    expect(fixtureTranslator.t('named', { fileName: 'a.md', dir_2: 'b' })).toBe('Open a.md in b')
  })

  it('keeps a placeholder that has no value, so the gap stays visible', () => {
    expect(fixtureTranslator.t('unfilled')).toBe('Missing {nothing}')
  })

  it('does not take placeholder values from the prototype', () => {
    expect(fixtureTranslator.t('unfilled', Object.create({ nothing: 'leak' }))).toBe('Missing {nothing}')
  })

  it('returns the key itself for a key that is not in the dictionary', () => {
    const lookup = fixtureTranslator.t as (key: string) => string
    expect(lookup('no.such.key')).toBe('no.such.key')
    expect(lookup('constructor')).toBe('constructor')
    expect(lookup('toString')).toBe('toString')
  })
})

describe('plural', () => {
  it('picks the form for the count with Intl.PluralRules', () => {
    expect(fixtureTranslator.plural('sessions', 1)).toBe('1 session')
    expect(fixtureTranslator.plural('sessions', 0)).toBe('0 sessions')
    expect(fixtureTranslator.plural('sessions', 2)).toBe('2 sessions')
    expect(fixtureTranslator.plural('sessions', 12345)).toBe('12,345 sessions')
  })

  it('fills {count} with the count even when the params hold another count', () => {
    expect(fixtureTranslator.plural('sessions', 2, { count: 99 })).toBe('2 sessions')
  })

  it('falls back to the other form when a category is missing', () => {
    expect(fixtureTranslator.plural('results', 1, { query: 'grep' })).toBe('1 results for grep')
  })

  it('returns the key itself for a plural key that is not in the dictionary', () => {
    const lookup = fixtureTranslator.plural as (key: string, count: number) => string
    expect(lookup('no.such.key', 2)).toBe('no.such.key')
    expect(lookup('constructor', 2)).toBe('constructor')
    expect(lookup('greeting', 2)).toBe('greeting')
  })

  it('uses the rules of the given locale', () => {
    const forms = { items: { one: 'one', few: 'few', many: 'many', other: 'other' } } as const
    const polish = createTranslator(forms, 'pl')
    expect([1, 3, 5, 1.5].map((count) => polish.plural('items', count))).toEqual([
      'one',
      'few',
      'many',
      'other',
    ])
  })
})

describe('en plural', () => {
  it('picks the English form for the count and fills the other placeholders', () => {
    expect(plural('status.progress.files', 1, { done: 0 })).toBe('0 of 1 transcript in this run')
    expect(plural('status.progress.files', 1234, { done: 1000 })).toBe('1,000 of 1,234 transcripts in this run')
    expect(plural('status.readFiles', 1)).toBe('Read 1 transcript in this run')
    expect(plural('status.readFiles', 0)).toBe('Read 0 transcripts in this run')
    expect(plural('status.badLines', 1)).toBe('1 line could not be read')
    expect(plural('status.badLines', 2)).toBe('2 lines could not be read')
  })

  it('keeps plural keys apart from text keys', () => {
    expectTypeOf<'status.badLines'>().toExtend<PluralMessageKey>()
    expectTypeOf<'status.badLines'>().not.toExtend<MessageKey>()
    expectTypeOf<'status.label'>().toExtend<MessageKey>()
    expectTypeOf<'status.label'>().not.toExtend<PluralMessageKey>()
  })
})

describe('en dictionary', () => {
  const isPluralForms = (value: string | PluralForms): value is PluralForms => typeof value !== 'string'
  const entries = Object.entries(en) as Array<[string, string | PluralForms]>

  it('only holds non-empty English text, in every plural form', () => {
    for (const [key, value] of entries) {
      const forms = isPluralForms(value) ? Object.values(value) : [value]
      for (const form of forms) expect(form, key).toMatch(/\S/)
    }
  })

  it('gives every plural entry an other form and only English plural categories', () => {
    const plurals = entries.filter((entry): entry is [string, PluralForms] => isPluralForms(entry[1]))
    expect(plurals.length).toBeGreaterThan(0)
    for (const [key, forms] of plurals) {
      expect(Object.hasOwn(forms, 'other'), key).toBe(true)
      expect(Object.keys(forms).sort(), key).toEqual(['one', 'other'])
    }
  })
})
