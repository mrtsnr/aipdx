/**
 * Runs every smoke check in a fixed order and publishes the rows as they come in. The checks
 * that may take the page away (a new window, leaving the origin) run last, so a failure there
 * cannot hide the other rows.
 */
import { reportedErrors } from '../ipc'
import { framesPerSecond, MIN_SCROLL_FPS, passIf, rounded, type CheckResult } from './checks'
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
  pageNetworkChecks,
  scriptChecks,
  windowOpenCheck,
} from './page-probes'
import { linkCheck, mxssCheck } from './sanitizer-probes'
import { startProbeWorker, workerNetworkChecks } from './worker-probes'

/** Rows of the virtual list whose scrolling is measured. */
export const LIST_ROW_COUNT = 10_000
const SCROLL_DURATION_MS = 2_000
const SCROLL_STEP_PX = 40
const STEP_FAILED = 'threw'

export interface SmokeEnvironment {
  /** Hidden element that inserted HTML goes into. */
  readonly scratch: HTMLElement
  /** Scrolls the virtual list to an offset in pixels. */
  readonly scroll: (offset: number) => void
}

type Step = () => Promise<CheckResult | CheckResult[]> | CheckResult

/** Runs all checks; `publish` gets every row so far after each step. Never rejects. */
export async function runSmokeChecks(env: SmokeEnvironment, publish: (results: readonly CheckResult[]) => void): Promise<void> {
  const results: CheckResult[] = []
  let reportsBefore = 0
  const steps: [string, Step][] = [
    ['identity', identityChecks],
    ['css-supports', cssSupportCheck],
    ['markdown-client', () => {
      reportsBefore = reportedErrors().length
      return clientChecks(env.scratch)
    }],
    ['markdown-direct', directWorkerChecks],
    ['markdown-cancel', cancelCheck],
    ['markdown-reports', () => reportsCheck(reportsBefore)],
    // Runs after the report count: a block past the budget reports the overrun on purpose.
    ['markdown-long-block-fallback', longBlockFallbackCheck],
    ['page-network', pageNetworkChecks],
    ['worker-network', workerNetworkChecks],
    ['scripts', scriptChecks],
    ['sanitizer-mxss', () => mxssCheck(env.scratch)],
    ['sanitizer-links', () => linkCheck(env.scratch)],
    ['virtual-list-fps', () => scrollCheck(env.scroll)],
    ['worker-budget-restart', () => budgetRestartCheck(startProbeWorker)],
    ['window-open', windowOpenCheck],
    ['cross-origin-navigation', navigationCheck],
  ]
  for (const [id, step] of steps) {
    results.push(...(await runStep(id, step)))
    publish([...results])
  }
}

async function runStep(id: string, step: Step): Promise<CheckResult[]> {
  try {
    return [await step()].flat()
  } catch (error) {
    return [{ id, status: 'fail', facts: { [STEP_FAILED]: error instanceof Error ? error.name : STEP_FAILED } }]
  }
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
