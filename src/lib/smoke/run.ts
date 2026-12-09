/**
 * Runs every smoke check in a fixed order and publishes the table after each step. The check
 * that may take the page away (leaving the origin) runs last, so a failure there cannot hide the
 * other rows; a row nothing answers stays not run. The new window check waits for a real click.
 */
import { reportedErrors } from '../ipc'
import { errorName } from './attempts'
import { CHECK_IDS, type CheckId } from './check-ids'
import { framesPerSecond, MIN_SCROLL_FPS, passIf, rounded, type CheckResult, type Facts } from './checks'
import {
  budgetRestartCheck,
  cancelCheck,
  clientChecks,
  directWorkerChecks,
  longBlockFallbackCheck,
  reportsCheck,
} from './markdown-probes'
import {
  cssSupportCheck,
  identityChecks,
  navigationCheck,
  PAGE_NETWORK_IDS,
  pageNetworkChecks,
  scriptChecks,
} from './page-probes'
import { linkCheck, mxssCheck } from './sanitizer-probes'
import { startProbeWorker, WORKER_NETWORK_IDS, workerNetworkChecks } from './worker-probes'

const LIST_SEPARATOR = ','

/** Rows of the virtual list whose scrolling is measured. */
export const LIST_ROW_COUNT = 10_000
/** Longest time one step may take; far above the slowest step, so only a hung step reaches it. */
export const STEP_TIMEOUT_MS = 120_000
const SCROLL_DURATION_MS = 2_000
const SCROLL_STEP_PX = 40

export interface SmokeEnvironment {
  /** Hidden element that inserted HTML goes into. */
  readonly scratch: HTMLElement
  /** Scrolls the virtual list to an offset in pixels. */
  readonly scroll: (offset: number) => void
}

type StepRows = CheckResult | CheckResult[]

/** One step of the run and the rows it has to answer for. */
export interface SmokeStep {
  readonly name: string
  readonly ids: readonly CheckId[]
  readonly run: () => Promise<StepRows> | StepRows
}

/**
 * Rows that need a person, or a harness, to act: the window check needs a real click, so the page
 * offers a button and fills the row from its click handler.
 */
export const MANUAL_CHECK_IDS: readonly CheckId[] = ['window-open']

/** Every row of the page, none of them run yet. */
export function notRunRows(): CheckResult[] {
  return CHECK_IDS.map((id) => ({ id, status: 'notRun', facts: {} }))
}

/** The steps of a run in their order; with the manual rows they declare every row of the page once. */
export function smokeSteps(env: SmokeEnvironment): SmokeStep[] {
  let reportsBefore = 0
  return [
    { name: 'identity', ids: ['identity', 'webkit-version', 'ipc-custom-protocol'], run: identityChecks },
    { name: 'css-supports', ids: ['css-supports'], run: cssSupportCheck },
    {
      name: 'markdown-client',
      ids: ['markdown-highlight', 'markdown-startup-languages', 'markdown-lazy-language', 'markdown-large-block'],
      run: () => {
        reportsBefore = reportedErrors().length
        return clientChecks(env.scratch)
      },
    },
    {
      name: 'markdown-direct',
      ids: [
        'markdown-first-highlight',
        'markdown-language-budgets',
        'markdown-2000-lines',
        'markdown-highlight-limit',
        'markdown-ready-once',
      ],
      run: directWorkerChecks,
    },
    { name: 'markdown-cancel', ids: ['markdown-cancel'], run: cancelCheck },
    { name: 'markdown-reports', ids: ['markdown-reports'], run: () => reportsCheck(reportsBefore) },
    // Runs after the report count: a block past the budget reports the overrun on purpose.
    { name: 'markdown-long-block-fallback', ids: ['markdown-long-block-fallback'], run: longBlockFallbackCheck },
    { name: 'page-network', ids: PAGE_NETWORK_IDS, run: pageNetworkChecks },
    { name: 'worker-network', ids: WORKER_NETWORK_IDS, run: workerNetworkChecks },
    { name: 'scripts', ids: ['inline-script', 'inline-handler', 'eval', 'function-constructor'], run: scriptChecks },
    { name: 'sanitizer-mxss', ids: ['sanitizer-mxss'], run: () => mxssCheck(env.scratch) },
    { name: 'sanitizer-links', ids: ['sanitizer-links'], run: () => linkCheck(env.scratch) },
    { name: 'virtual-list-fps', ids: ['virtual-list-fps'], run: () => scrollCheck(env.scroll) },
    { name: 'worker-budget-restart', ids: ['worker-budget-restart'], run: () => budgetRestartCheck(startProbeWorker) },
    { name: 'cross-origin-navigation', ids: ['cross-origin-navigation'], run: navigationCheck },
  ]
}

/**
 * Runs every step in order and publishes the whole table after each one. Rows start not run;
 * a step only fills the rows it declares. Never rejects.
 */
export async function runSmokeChecks(env: SmokeEnvironment, publish: (results: readonly CheckResult[]) => void): Promise<void> {
  let table = notRunRows()
  publish(table)
  for (const step of smokeSteps(env)) {
    table = mergeRows(table, await runStep(step))
    publish(table)
  }
}

/**
 * Runs one step and answers for each row it declares: the row it returned, or a FAIL row when the
 * step threw, ran past `timeoutMs`, returned a row it does not declare, or returned a declared row
 * none or several times.
 */
export async function runStep(step: SmokeStep, timeoutMs = STEP_TIMEOUT_MS): Promise<CheckResult[]> {
  const failAll = (facts: Facts): CheckResult[] =>
    step.ids.map((id) => ({ id, status: 'fail', facts: { step: step.name, ...facts } }))
  let timer: ReturnType<typeof setTimeout> | undefined
  const timedOut = new Promise<null>((resolve) => {
    timer = setTimeout(() => resolve(null), timeoutMs)
  })
  try {
    const rows = await Promise.race([Promise.resolve().then(step.run), timedOut])
    if (rows === null) return failAll({ timedOutAfterMs: timeoutMs })
    return settleRows(step, [rows].flat())
  } catch (error) {
    return failAll({ threw: errorName(error) })
  } finally {
    clearTimeout(timer)
  }
}

/** The rows of `table` with every row of `rows` put in place of the row of the same id. */
export function mergeRows(table: readonly CheckResult[], rows: readonly CheckResult[]): CheckResult[] {
  const answered = new Map(rows.map((row) => [row.id, row]))
  return table.map((row) => answered.get(row.id) ?? row)
}

function settleRows(step: SmokeStep, rows: readonly CheckResult[]): CheckResult[] {
  const declared = new Set<CheckId>(step.ids)
  const undeclared = rows.filter((row) => !declared.has(row.id)).map((row) => row.id)
  return step.ids.map((id): CheckResult => {
    if (undeclared.length > 0) {
      return { id, status: 'fail', facts: { step: step.name, undeclaredRows: undeclared.join(LIST_SEPARATOR) } }
    }
    const answers = rows.filter((row) => row.id === id)
    if (answers.length === 1) return answers[0]
    return { id, status: 'fail', facts: { step: step.name, answers: answers.length } }
  })
}

/** Scrolls the list one step per frame and measures the frame rate it keeps. */
async function scrollCheck(scroll: (offset: number) => void): Promise<CheckResult> {
  const stamps = await new Promise<number[]>((resolve) => {
    const seen: number[] = []
    const frame = (now: number): void => {
      seen.push(now)
      scroll(seen.length * SCROLL_STEP_PX)
      if (now - seen[0] < SCROLL_DURATION_MS) requestAnimationFrame(frame)
      else resolve(seen)
    }
    requestAnimationFrame(frame)
  })
  const fps = framesPerSecond(stamps)
  return {
    id: 'virtual-list-fps',
    status: passIf(fps >= MIN_SCROLL_FPS),
    facts: { fps: rounded(fps), frames: stamps.length, minFps: MIN_SCROLL_FPS, rows: LIST_ROW_COUNT },
  }
}
