import { describe, expect, it, vi } from 'vitest'
import { formatBytes, formatCount, formatDateTime, formatDuration, formatPercent } from './format'

const NO_VALUE = 'unknown'
const MINUTE = 60_000
const HOUR = 60 * MINUTE
const MIB = 1024 * 1024
const DATE_LIMIT = 8_640_000_000_000_000

// Not whole, not safe or below zero: none is an amount.
const NOT_AMOUNTS: readonly number[] = [
  -1,
  -0.5,
  0.5,
  1.5,
  Number.NaN,
  Number.POSITIVE_INFINITY,
  Number.NEGATIVE_INFINITY,
  2 ** 53,
  Number.MAX_VALUE,
]

// Values a caller can pass once the type check is bypassed, and numbers that are not finite.
// A comparison would coerce several of them (`null >= 0`, `true <= 1`, `[1] <= 1`).
const NOT_FINITE_NUMBERS: ReadonlyArray<readonly [string, unknown]> = [
  ['null', null],
  ['undefined', undefined],
  ['true', true],
  ['false', false],
  ['the string 1', '1'],
  ['the string 0.5', '0.5'],
  ['an empty string', ''],
  ['NaN', Number.NaN],
  ['Infinity', Number.POSITIVE_INFINITY],
  ['-Infinity', Number.NEGATIVE_INFINITY],
  ['the bigint 1', BigInt(1)],
  ['the bigint 0', BigInt(0)],
  ['an empty object', {}],
  ['an object whose value is 1', { valueOf: () => 1 }],
  ['the array [1]', [1]],
]

// Each formatter with its input alone; the time zone is fixed so no output follows the system.
const FORMATTERS: ReadonlyArray<readonly [string, (value: number) => string]> = [
  ['formatCount', (value) => formatCount(value)],
  ['formatBytes', (value) => formatBytes(value)],
  ['formatDuration', (value) => formatDuration(value)],
  ['formatPercent', (value) => formatPercent(value)],
  ['formatDateTime', (value) => formatDateTime(value, { timeZone: 'UTC' })],
]

// Tags `Intl` rejects: not well formed, or with a part that is too long.
const BAD_LOCALES: readonly string[] = ['en_US_bad!', 'x', 'en-abcdefghi']

// Each formatter with a valid input and the given locale; a duration of a minute or more needs `Intl`.
const LOCALE_FORMATTERS: ReadonlyArray<readonly [string, (locale: string) => string]> = [
  ['formatCount', (locale) => formatCount(1234, locale)],
  ['formatBytes', (locale) => formatBytes(12_400_000, locale)],
  ['formatDuration', (locale) => formatDuration(HOUR + MINUTE, locale)],
  ['formatPercent', (locale) => formatPercent(0.5, locale)],
  ['formatDateTime', (locale) => formatDateTime(0, { locale, timeZone: 'UTC' })],
]

type FormatModule = typeof import('./format')
type FormatterName = 'formatCount' | 'formatBytes' | 'formatDuration' | 'formatPercent' | 'formatDateTime'
type IntlConstructor = 'NumberFormat' | 'ListFormat' | 'DateTimeFormat'

// Every `Intl` constructor each formatter builds.
const INTL_USES: ReadonlyArray<readonly [FormatterName, IntlConstructor]> = [
  ['formatCount', 'NumberFormat'],
  ['formatBytes', 'NumberFormat'],
  ['formatDuration', 'NumberFormat'],
  ['formatDuration', 'ListFormat'],
  ['formatPercent', 'NumberFormat'],
  ['formatDateTime', 'DateTimeFormat'],
]

// More time zones than a bounded cache keeps.
const MANY_TIME_ZONES = 100

/** The module loaded again, so no `Intl` object an earlier test built is kept. */
async function freshFormat(): Promise<FormatModule> {
  vi.resetModules()
  return import('./format')
}

function callWithValidInput(module: FormatModule, name: FormatterName): string {
  const calls: Record<FormatterName, () => string> = {
    formatCount: () => module.formatCount(1234),
    formatBytes: () => module.formatBytes(12_400_000),
    formatDuration: () => module.formatDuration(HOUR + MINUTE),
    formatPercent: () => module.formatPercent(0.5),
    formatDateTime: () => module.formatDateTime(0, { timeZone: 'UTC' }),
  }
  return calls[name]()
}

describe('every formatter', () => {
  it.each(
    FORMATTERS.flatMap(([name, format]) =>
      NOT_FINITE_NUMBERS.map(([label, value]) => [name, label, format, value] as const),
    ),
  )('%s gives the no-value text for %s', (_name, _label, format, value) => {
    expect(format(value as number)).toBe(NO_VALUE)
  })

  it.each(
    LOCALE_FORMATTERS.flatMap(([name, format]) => BAD_LOCALES.map((locale) => [name, locale, format] as const)),
  )('%s gives the no-value text for the locale %j instead of throwing', (_name, locale, format) => {
    expect(() => format(locale)).not.toThrow()
    expect(format(locale)).toBe(NO_VALUE)
  })

  it.each(INTL_USES)('%s gives the no-value text when Intl.%s cannot be built', async (name, constructor) => {
    const fresh = await freshFormat()
    vi.spyOn(Intl, constructor).mockImplementation(function refuse(): never {
      throw new RangeError('refused')
    })
    expect(callWithValidInput(fresh, name)).toBe(NO_VALUE)
  })
})

describe('formatDateTime settings', () => {
  const afternoon = Date.UTC(2026, 11, 14, 14, 2)

  it.each(['Not/AZone', 'UTC+25', ''])('gives the no-value text for the time zone %j instead of throwing', (timeZone) => {
    expect(() => formatDateTime(afternoon, { timeZone })).not.toThrow()
    expect(formatDateTime(afternoon, { timeZone })).toBe(NO_VALUE)
  })

  it('writes a valid time zone again after an invalid one', () => {
    expect(formatDateTime(afternoon, { timeZone: 'Not/AZone' })).toBe(NO_VALUE)
    expect(formatDateTime(afternoon, { timeZone: 'UTC' })).toBe('Dec 14, 2026, 14:02')
  })

  it('builds one formatter for each locale and time zone and keeps it', async () => {
    const fresh = await freshFormat()
    const built = vi.spyOn(Intl, 'DateTimeFormat')
    expect(fresh.formatDateTime(afternoon, { timeZone: 'UTC' })).toBe('Dec 14, 2026, 14:02')
    expect(fresh.formatDateTime(afternoon, { timeZone: 'UTC' })).toBe('Dec 14, 2026, 14:02')
    expect(fresh.formatDateTime(afternoon, { timeZone: 'Asia/Tokyo' })).toBe('Dec 14, 2026, 23:02')
    expect(fresh.formatDateTime(afternoon, { locale: 'en-GB', timeZone: 'UTC' })).toBe('14 Dec 2026, 14:02')
    expect(fresh.formatDateTime(afternoon, { timeZone: 'UTC' })).toBe('Dec 14, 2026, 14:02')
    expect(built).toHaveBeenCalledTimes(3)
  })

  it('keeps a bounded number of formatters, dropping the one made first', async () => {
    const fresh = await freshFormat()
    const zones = Intl.supportedValuesOf('timeZone').slice(0, MANY_TIME_ZONES)
    for (const timeZone of zones) fresh.formatDateTime(afternoon, { timeZone })
    const built = vi.spyOn(Intl, 'DateTimeFormat')
    fresh.formatDateTime(afternoon, { timeZone: zones[zones.length - 1] })
    expect(built).not.toHaveBeenCalled()
    fresh.formatDateTime(afternoon, { timeZone: zones[0] })
    expect(built).toHaveBeenCalledTimes(1)
  })
})

describe('formatCount', () => {
  it.each([
    [0, '0'],
    [1, '1'],
    [999, '999'],
    [1000, '1,000'],
    [1234, '1,234'],
    [1_234_567, '1,234,567'],
    [Number.MAX_SAFE_INTEGER, '9,007,199,254,740,991'],
  ])('writes %d as %s', (count, text) => {
    expect(formatCount(count)).toBe(text)
  })

  it('writes -0 as 0', () => {
    expect(formatCount(-0)).toBe('0')
  })

  it.each(NOT_AMOUNTS)('gives the no-value text for %d', (count) => {
    expect(formatCount(count)).toBe(NO_VALUE)
  })

  it('groups digits as the given locale does', () => {
    expect(formatCount(1234, 'de')).toBe('1.234')
  })
})

describe('formatBytes', () => {
  it.each([
    [0, '0 bytes'],
    [1, '1 byte'],
    [2, '2 bytes'],
    [999, '999 bytes'],
    [1000, '1 kB'],
    [1023, '1 kB'],
    [1024, '1 kB'],
    [1050, '1.1 kB'],
    [999_949, '999.9 kB'],
    [999_950, '1 MB'],
    [MIB - 1, '1 MB'],
    [MIB, '1 MB'],
    [MIB + 1, '1 MB'],
    [12_400_000, '12.4 MB'],
    [1_000_000_000, '1 GB'],
    [1_500_000_000_000, '1.5 TB'],
    [1_000_000_000_000_000, '1 PB'],
    [Number.MAX_SAFE_INTEGER, '9 PB'],
  ])('writes %d bytes as %s', (bytes, text) => {
    expect(formatBytes(bytes)).toBe(text)
  })

  it('writes -0 bytes as 0 bytes', () => {
    expect(formatBytes(-0)).toBe('0 bytes')
  })

  it.each(NOT_AMOUNTS)('gives the no-value text for %d', (bytes) => {
    expect(formatBytes(bytes)).toBe(NO_VALUE)
  })

  it('writes the decimal sign of the given locale', () => {
    expect(formatBytes(12_400_000, 'de')).toBe('12,4 MB')
  })
})

describe('formatDuration', () => {
  it.each([
    [0, 'under 1 min'],
    [MINUTE - 1, 'under 1 min'],
    [MINUTE, '1 min'],
    [2 * MINUTE - 1, '1 min'],
    [12 * MINUTE, '12 min'],
    [HOUR - 1, '59 min'],
    [HOUR, '1 hr'],
    [HOUR + 12 * MINUTE, '1 hr 12 min'],
    [2 * HOUR, '2 hr'],
    [25 * HOUR + MINUTE + 1, '25 hr 1 min'],
  ])('writes %d ms as %s', (ms, text) => {
    expect(formatDuration(ms)).toBe(text)
  })

  it('writes -0 ms as under a minute', () => {
    expect(formatDuration(-0)).toBe('under 1 min')
  })

  it.each([...NOT_AMOUNTS, -MINUTE])('gives the no-value text for %d', (ms) => {
    expect(formatDuration(ms)).toBe(NO_VALUE)
  })

  it('writes the units and their plural forms as the given locale does', () => {
    expect(formatDuration(HOUR + MINUTE, 'en-GB')).toBe('1 hr 1 min')
    expect(formatDuration(2 * HOUR + 5 * MINUTE, 'en-GB')).toBe('2 hrs 5 mins')
  })
})

describe('formatPercent', () => {
  it.each([
    [0, '0%'],
    [0.004, '0%'],
    [0.5, '50%'],
    [0.994, '99%'],
    [1, '100%'],
  ])('writes %d as %s', (ratio, text) => {
    expect(formatPercent(ratio)).toBe(text)
  })

  it('writes -0 as 0%', () => {
    expect(formatPercent(-0)).toBe('0%')
  })

  it.each([-0.01, 1.01, 2, Number.NaN, Number.POSITIVE_INFINITY, Number.NEGATIVE_INFINITY])(
    'gives the no-value text for %d',
    (ratio) => {
      expect(formatPercent(ratio)).toBe(NO_VALUE)
    },
  )
})

describe('formatDateTime', () => {
  const afternoon = Date.UTC(2026, 11, 14, 14, 2)
  const pastMidnight = Date.UTC(2026, 11, 14, 0, 30)

  it('writes the month name, the year and a 24-hour time', () => {
    expect(formatDateTime(afternoon, { timeZone: 'UTC' })).toBe('Dec 14, 2026, 14:02')
  })

  it('writes the hour after midnight as 00, not 24 or 12 AM', () => {
    expect(formatDateTime(pastMidnight, { timeZone: 'UTC' })).toBe('Dec 14, 2026, 00:30')
  })

  it('writes midnight itself as 00:00', () => {
    expect(formatDateTime(Date.UTC(2026, 11, 14), { timeZone: 'UTC' })).toBe('Dec 14, 2026, 00:00')
  })

  // Node writes the same text for `hour12: false`, so only the options Intl gets tell them apart.
  it('asks Intl for the h23 clock and leaves hour12 out', async () => {
    const fresh = await freshFormat()
    const built = vi.spyOn(Intl, 'DateTimeFormat')
    fresh.formatDateTime(afternoon, { timeZone: 'UTC' })
    expect(built).toHaveBeenCalledTimes(1)
    const options = built.mock.calls[0][1]
    expect(options?.hourCycle).toBe('h23')
    expect(options).not.toHaveProperty('hour12')
  })

  it('writes the time in the given time zone', () => {
    expect(formatDateTime(afternoon, { timeZone: 'Asia/Tokyo' })).toBe('Dec 14, 2026, 23:02')
    expect(formatDateTime(pastMidnight, { timeZone: 'America/New_York' })).toBe('Dec 13, 2026, 19:30')
  })

  it('uses the time zone of the system when none is given', () => {
    const systemZone = new Intl.DateTimeFormat().resolvedOptions().timeZone
    expect(formatDateTime(afternoon)).toBe(formatDateTime(afternoon, { timeZone: systemZone }))
  })

  it('writes the order of the given locale and keeps the 24-hour clock', () => {
    expect(formatDateTime(afternoon, { locale: 'en-GB', timeZone: 'UTC' })).toBe('14 Dec 2026, 14:02')
    expect(formatDateTime(afternoon, { locale: 'en-US', timeZone: 'UTC' })).toBe('Dec 14, 2026, 14:02')
  })

  it.each([
    [0, 'Jan 1, 1970, 00:00'],
    [-0, 'Jan 1, 1970, 00:00'],
    [DATE_LIMIT, 'Sep 13, 275760, 00:00'],
  ])('writes %d ms within the range of a date', (ms, text) => {
    expect(formatDateTime(ms, { timeZone: 'UTC' })).toBe(text)
  })

  it.each([Number.NaN, Number.POSITIVE_INFINITY, Number.NEGATIVE_INFINITY, DATE_LIMIT + 1, -DATE_LIMIT - 1])(
    'gives the no-value text for %d',
    (ms) => {
      expect(formatDateTime(ms, { timeZone: 'UTC' })).toBe(NO_VALUE)
    },
  )
})
