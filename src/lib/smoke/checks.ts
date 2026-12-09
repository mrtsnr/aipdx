/**
 * Results of the smoke page and the pure rules that turn measurements into PASS or FAIL.
 * Every check reports facts (numbers, names, flags) that show why it passed or failed; the
 * page prints them and puts them in `data-*` attributes for headless runs.
 */
import type { SmokeInfo } from '../gen/SmokeInfo'
import type { AttemptOutcome } from './attempts'
import { CHECK_IDS, type CheckId } from './check-ids'

/**
 * `info` rows record a measurement that has no pass mark of its own; `unavailable` rows could not
 * be measured in this build (for example a debug-only command that is not registered); `notRun`
 * rows have no answer yet, or never got one.
 */
export type CheckStatus = 'pass' | 'fail' | 'info' | 'unavailable' | 'notRun'

export type Facts = Readonly<Record<string, string | number | boolean>>

export interface CheckResult {
  readonly id: CheckId
  readonly status: CheckStatus
  readonly facts: Facts
}

export interface Summary {
  readonly pass: number
  readonly fail: number
  readonly unavailable: number
  readonly info: number
  readonly notRun: number
  /** Rows the page has to show, whether or not they have an answer. */
  readonly expected: number
}

/** One block in a language the worker had not prepared: its first render, the preparation, the render again. */
export interface CatchUpTimes {
  readonly firstMs: number
  /** The first render came back plain and named the language as missing. */
  readonly firstPlain: boolean
  readonly prepared: boolean
  readonly prepareMs: number
  readonly againMs: number
  readonly againHighlighted: boolean
}

export interface MarkdownBudgets {
  /** Time one render of a block may take. */
  readonly blockMs: number
  /** Time preparing one grammar may take. */
  readonly languageMs: number
}

/** Lowest frame rate the virtual list has to hold while it scrolls. */
export const MIN_SCROLL_FPS = 55

/** Suffix of the debug identifier; debug builds keep their data apart from release builds. */
export const DEBUG_IDENTIFIER_SUFFIX = '.dev'

const PATH_SEPARATORS = /[/\\]/u
const MS_PER_SECOND = 1_000
/** Measurements are shown to one decimal place. */
const DISPLAY_SCALE = 10

export function passIf(condition: boolean): CheckStatus {
  return condition ? 'pass' : 'fail'
}

/**
 * The flow for a language not prepared yet: the block first comes back plain within the block
 * budget, the language prepares within its own budget, and the block then renders highlighted
 * within the block budget.
 */
export function caughtUpWithinBudgets(times: CatchUpTimes, budgets: MarkdownBudgets): boolean {
  return (
    times.firstPlain &&
    times.firstMs < budgets.blockMs &&
    times.prepared &&
    times.prepareMs < budgets.languageMs &&
    times.againHighlighted &&
    times.againMs < budgets.blockMs
  )
}

/**
 * True when nothing of a cancelled render arrived after the cancel (`cancelledAt` deliveries had
 * been seen by then) and the last delivery belongs to the content that replaced it.
 */
export function cancelHeld(deliveries: readonly string[], cancelledAt: number, staleTag: string, freshTag: string): boolean {
  const afterCancel = deliveries.slice(cancelledAt)
  return afterCancel.every((tag) => !tag.startsWith(staleTag)) && (afterCancel.at(-1)?.startsWith(freshTag) ?? false)
}

/** True when a block past the budget restarted the worker at most once per allowed overrun. */
export function restartsBounded(workerStarts: number, maxOverruns: number): boolean {
  return workerStarts >= 1 && workerStarts <= 1 + maxOverruns
}

/**
 * Refused by the policy: the attempt failed and the engine reported a violation for its host,
 * naming one of the `directives` that govern this kind of request. A failure without such a
 * violation is a network error, which the closed loopback target produces either way.
 */
export function refusedByPolicy(outcome: AttemptOutcome, directives: readonly string[]): boolean {
  return outcome.failed && outcome.violations > 0 && directives.includes(outcome.directive)
}

/** The check row of one network attempt, governed by `directives`. */
export function attemptResult(id: CheckId, outcome: AttemptOutcome, directives: readonly string[]): CheckResult {
  return {
    id,
    status: passIf(refusedByPolicy(outcome, directives)),
    facts: {
      failed: outcome.failed,
      ending: outcome.ending,
      violations: outcome.violations,
      directive: outcome.directive,
    },
  }
}

/** What one script check saw: whether its canary ran, what it threw and the violations meanwhile. */
export interface ScriptRun {
  readonly executed: boolean
  readonly thrown: string
  readonly directives: readonly string[]
}

/**
 * The row of a script check: PASS only when the script did not run and the policy reported a
 * violation of one of the `expected` directives, so a script that failed for any other reason
 * does not read as refused.
 */
export function scriptResult(id: CheckId, run: ScriptRun, expected: readonly string[]): CheckResult {
  const directive = run.directives.find((name) => expected.includes(name)) ?? run.directives[0] ?? ''
  return {
    id,
    status: passIf(!run.executed && run.directives.some((name) => expected.includes(name))),
    facts: { executed: run.executed, thrown: run.thrown, violations: run.directives.length, directive },
  }
}

/** True for the debug identity: identifier ends in `.dev` and the data directory is named after it. */
export function isDebugIdentity(info: SmokeInfo): boolean {
  const lastSegment = info.data_dir.split(PATH_SEPARATORS).filter((part) => part !== '').at(-1)
  return info.identifier.endsWith(DEBUG_IDENTIFIER_SUFFIX) && lastSegment === info.identifier
}

/** Frames per second over the frame timestamps (milliseconds); 0 with fewer than two frames. */
export function framesPerSecond(timestamps: readonly number[]): number {
  if (timestamps.length < 2) return 0
  const elapsed = timestamps[timestamps.length - 1] - timestamps[0]
  return elapsed > 0 ? ((timestamps.length - 1) * MS_PER_SECOND) / elapsed : 0
}

/** The frame rate row from the frame timestamps of a scroll through a list of `rows` rows. */
export function scrollResult(timestamps: readonly number[], rows: number): CheckResult {
  const fps = framesPerSecond(timestamps)
  return {
    id: 'virtual-list-fps',
    status: passIf(fps >= MIN_SCROLL_FPS),
    facts: { fps: rounded(fps), frames: timestamps.length, minFps: MIN_SCROLL_FPS, rows },
  }
}

/**
 * A worker that never finishes a block passed the restart check when the client showed the block
 * as text, started exactly one more worker, and waited at least the block budget for it.
 */
export function budgetRestartPassed(shownAs: string, starts: number, elapsedMs: number, budgetMs: number): boolean {
  return shownAs === 'text' && starts === 2 && elapsedMs >= budgetMs
}

/** Highlighting shows under the policy: more than one token colour and the adopted class style sheet. */
export function highlightPassed(distinctColours: number, adoptedSheets: number): boolean {
  return distinctColours > 1 && adoptedSheets > 0
}

/** Rounds a measurement to one decimal place for display. */
export function rounded(value: number): number {
  return Math.round(value * DISPLAY_SCALE) / DISPLAY_SCALE
}

/** Counts the rows by status. A row the page expects but `results` lacks counts as not run. */
export function summarize(results: readonly CheckResult[]): Summary {
  const count = (status: CheckStatus): number => results.filter((result) => result.status === status).length
  const present = new Set(results.map((result) => result.id))
  const absent = CHECK_IDS.filter((id) => !present.has(id)).length
  return {
    pass: count('pass'),
    fail: count('fail'),
    unavailable: count('unavailable'),
    info: count('info'),
    notRun: count('notRun') + absent,
    expected: CHECK_IDS.length,
  }
}

/** True only when every expected row has an answer and none failed or could not be measured. */
export function allPassed(summary: Summary): boolean {
  return (
    summary.fail === 0 &&
    summary.notRun === 0 &&
    summary.unavailable === 0 &&
    summary.pass + summary.info === summary.expected
  )
}

/**
 * Element and attribute names under `root` that are not on the allow lists. Used after sanitized
 * HTML has been parsed again by the live document, which is where mutation XSS would show.
 */
export function unexpectedMarkup(
  root: ParentNode,
  allowedTags: ReadonlySet<string>,
  allowedAttributes: ReadonlySet<string>,
): string[] {
  const found: string[] = []
  for (const element of root.querySelectorAll('*')) {
    const tag = element.localName
    if (!allowedTags.has(tag)) found.push(tag)
    for (const attribute of element.attributes) {
      if (!allowedAttributes.has(attribute.name)) found.push(`${tag}@${attribute.name}`)
    }
  }
  return found
}

/** True when `href` is an in-page fragment or an `https:` address. */
export function isSafeLinkTarget(href: string): boolean {
  if (href.startsWith('#')) return true
  try {
    return new URL(href).protocol === 'https:'
  } catch {
    return false
  }
}
