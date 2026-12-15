/**
 * Counts, sizes, durations, shares and times as the interface writes them, for a locale and,
 * for times, a time zone. An input that is not a finite number in the range of its formatter,
 * of any type, gives the no-value text instead of a misleading number, and so does a locale or
 * time zone that `Intl` does not accept: no formatter throws.
 */

import { LOCALE, t } from './i18n/messages'

/** Size units in steps of 1000, as `Intl.NumberFormat` names them. */
const SIZE_UNITS = ['byte', 'kilobyte', 'megabyte', 'gigabyte', 'terabyte', 'petabyte'] as const
const SIZE_STEP = 1000
const SIZE_FRACTION_DIGITS = 1
const SIZE_ROUNDING = 10 ** SIZE_FRACTION_DIGITS
const MS_PER_MINUTE = 60_000
const MINUTES_PER_HOUR = 60
/** How far a `Date` reaches either side of the epoch, in milliseconds. */
const MAX_TIME_MS = 8_640_000_000_000_000
/** How many `Intl` objects of one kind are kept; past it, the one made first is dropped. */
const MAX_KEPT_FORMATTERS = 32

const COUNT_OPTIONS: Intl.NumberFormatOptions = {}
const PERCENT_OPTIONS: Intl.NumberFormatOptions = { style: 'percent', maximumFractionDigits: 0 }
const DURATION_LIST_OPTIONS: Intl.ListFormatOptions = { type: 'unit', style: 'narrow' }
const DATE_TIME_OPTIONS: Intl.DateTimeFormatOptions = {
  year: 'numeric',
  month: 'short',
  day: 'numeric',
  hour: '2-digit',
  minute: '2-digit',
  // `hourCycle`, not `hour12: false`: engines have read the latter as a clock that writes
  // midnight as 24:00.
  hourCycle: 'h23',
}

/** Where and how a time is written; the time zone defaults to the one of the system. */
export interface TimeOptions {
  readonly locale?: string
  readonly timeZone?: string
}

/**
 * `Intl` objects by the locale and settings they were made with, so a list of rows does not
 * build them again for every row. An object `make` fails to build is not kept.
 */
class FormatterCache<Settings, Formatter> {
  readonly #kept = new Map<string, Formatter>()
  readonly #make: (locale: string, settings: Settings) => Formatter

  constructor(make: (locale: string, settings: Settings) => Formatter) {
    this.#make = make
  }

  get(locale: string, settings: Settings): Formatter {
    const key = JSON.stringify([locale, settings])
    const kept = this.#kept.get(key)
    if (kept !== undefined) return kept
    const made = this.#make(locale, settings)
    if (this.#kept.size >= MAX_KEPT_FORMATTERS) {
      const [oldest] = this.#kept.keys()
      this.#kept.delete(oldest)
    }
    this.#kept.set(key, made)
    return made
  }
}

const numberFormats = new FormatterCache(
  (locale, options: Intl.NumberFormatOptions) => new Intl.NumberFormat(locale, options),
)
const listFormats = new FormatterCache((locale, options: Intl.ListFormatOptions) => new Intl.ListFormat(locale, options))
// Keyed by the locale and the time zone; `undefined` stands for the time zone of the system.
const dateTimeFormats = new FormatterCache(
  (locale, timeZone: string | undefined) => new Intl.DateTimeFormat(locale, { ...DATE_TIME_OPTIONS, timeZone }),
)

/** A count with the grouping of the locale: `1,234`. */
export function formatCount(count: number, locale: string = LOCALE): string {
  if (!isAmount(count)) return noValue()
  return written(() => numberFormats.get(locale, COUNT_OPTIONS).format(count + 0))
}

/**
 * A size in bytes, in the largest unit of 1000 that keeps it below 1000 once rounded to one
 * decimal: `999 bytes`, `1 kB`, `12.4 MB`.
 */
export function formatBytes(bytes: number, locale: string = LOCALE): string {
  if (!isAmount(bytes)) return noValue()
  let unit = 0
  while (unit < SIZE_UNITS.length - 1 && roundSize(bytes / SIZE_STEP ** unit) >= SIZE_STEP) unit += 1
  const options: Intl.NumberFormatOptions = {
    style: 'unit',
    unit: SIZE_UNITS[unit],
    unitDisplay: unit === 0 ? 'long' : 'short',
    maximumFractionDigits: SIZE_FRACTION_DIGITS,
  }
  return written(() => numberFormats.get(locale, options).format(bytes / SIZE_STEP ** unit + 0))
}

/** A span of time in whole minutes, rounded down: `under 1 min`, `12 min`, `1 hr 12 min`. */
export function formatDuration(ms: number, locale: string = LOCALE): string {
  if (!isAmount(ms)) return noValue()
  const minutes = Math.floor(ms / MS_PER_MINUTE)
  if (minutes === 0) return t('format.underOneMinute')
  const hours = Math.floor(minutes / MINUTES_PER_HOUR)
  return written(() => {
    const parts = [unitAmount(hours, 'hour', locale), unitAmount(minutes % MINUTES_PER_HOUR, 'minute', locale)]
    return listFormats
      .get(locale, DURATION_LIST_OPTIONS)
      .format(parts.filter((part): part is string => part !== null))
  })
}

/** A share from 0 to 1 as a whole percentage: `42%`. */
export function formatPercent(ratio: number, locale: string = LOCALE): string {
  if (!isNumberWithin(ratio, 0, 1)) return noValue()
  return written(() => numberFormats.get(locale, PERCENT_OPTIONS).format(ratio + 0))
}

/** A time in milliseconds since the epoch, with a 24-hour clock: `Dec 14, 2026, 14:02`. */
export function formatDateTime(ms: number, { locale = LOCALE, timeZone }: TimeOptions = {}): string {
  if (!isNumberWithin(ms, -MAX_TIME_MS, MAX_TIME_MS)) return noValue()
  return written(() => dateTimeFormats.get(locale, timeZone).format(ms))
}

/** A whole, safe and not negative number. `-0` is one; adding zero writes it as `0`. */
function isAmount(value: unknown): value is number {
  return isNumberWithin(value, 0, Number.MAX_SAFE_INTEGER) && Number.isInteger(value)
}

/**
 * The one input check of every formatter: a finite number from `min` to `max`. A value of any
 * other type is not one, even when a comparison would coerce it (`null >= 0` holds).
 */
function isNumberWithin(value: unknown, min: number, max: number): value is number {
  return typeof value === 'number' && Number.isFinite(value) && value >= min && value <= max
}

// `Intl` throws for a locale or time zone it does not accept; the text then says no value.
function written(write: () => string): string {
  try {
    return write()
  } catch {
    return noValue()
  }
}

function roundSize(value: number): number {
  return Math.round(value * SIZE_ROUNDING) / SIZE_ROUNDING
}

function unitAmount(amount: number, unit: 'hour' | 'minute', locale: string): string | null {
  if (amount === 0) return null
  return numberFormats.get(locale, { style: 'unit', unit, unitDisplay: 'short' }).format(amount)
}

function noValue(): string {
  return t('format.noValue')
}
