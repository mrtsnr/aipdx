/**
 * Checks of the Markdown pipeline in the real engine. A block in a language the worker has not
 * prepared yet comes back plain first and highlighted later in an update; the checks follow that
 * flow through the app-wide client (worker, sanitizer and adopted style sheet together), through
 * a client of its own that counts worker starts, and through a copy of the worker spoken to
 * directly, which counts its messages and times each request without a budget cutting it short.
 */
import { reportedErrors } from '../ipc'
import {
  BLOCK_BUDGET_MS,
  LANGUAGE_BUDGET_MS,
  MarkdownClient,
  markdownClient,
  startModuleWorker,
  WORKER_START_BUDGET_MS,
  type MarkdownWorker,
  type RenderedMarkdown,
} from '../markdown/client'
import { STARTUP_LANGUAGES } from '../markdown/languages'
import {
  parseWorkerMessage,
  type PreparedMessage,
  type ResultMessage,
  type WorkerRequest,
} from '../markdown/protocol'
import { waitFor } from './attempts'
import {
  caughtUpWithinBudgets,
  passIf,
  rounded,
  type CatchUpTimes,
  type CheckResult,
  type MarkdownBudgets,
} from './checks'
import samples from './samples.json'

/** Lines of the long code block the budget row renders. */
export const LONG_BLOCK_LINES = 2_000
/** Language of the colour check. */
const HIGHLIGHT_LANGUAGE = 'rust'
/** Language of the timed blocks. */
const LONG_BLOCK_LANGUAGE = 'typescript'
/** Longest wait for one direct request; far above the budgets so slow requests are still timed. */
const DIRECT_REQUEST_TIMEOUT_MS = 30_000
/** Time after a grammar load in which a second `ready` would show up. */
const SECOND_READY_WAIT_MS = 300
/** Longest wait for the update of a plain block: the request ahead, one preparation, the render again. */
const CATCH_UP_TIMEOUT_MS = LANGUAGE_BUDGET_MS + 2 * BLOCK_BUDGET_MS
const BUDGETS: MarkdownBudgets = { blockMs: BLOCK_BUDGET_MS, languageMs: LANGUAGE_BUDGET_MS }
const FENCE = '```'
const NEWLINE = '\n'
const SHIKI_TOKEN = '__shiki_'
const TOKEN_SELECTOR = 'span[class*="__shiki_"]'
const LIST_SEPARATOR = ','

type Timed<T> = readonly [T | null, number]

/** What a client delivered for one block: its first result and, when one came, the update. */
interface Delivered {
  readonly first: RenderedMarkdown
  readonly firstMs: number
  readonly update: RenderedMarkdown | null
  readonly updateMs: number
}

/** A client of its own whose worker starts are counted. */
interface CountedClient {
  readonly client: MarkdownClient
  readonly starts: () => number
}

/** A Markdown worker spoken to directly, without the client's queue and budgets. */
class DirectWorker {
  readies = 0
  /** Answers to a request already answered, as a second copy of the worker module would send. */
  duplicateAnswers = 0
  /** Messages of no known shape. */
  unparsed = 0
  crashes = 0
  readonly #worker: MarkdownWorker
  readonly #waiting = new Map<number, (message: ResultMessage | PreparedMessage | null) => void>()
  readonly #answered = new Set<number>()
  #nextId = 1

  constructor() {
    this.#worker = startModuleWorker()
    this.#worker.addEventListener('message', (event) => this.#onMessage(event.data))
  }

  async render(markdown: string): Promise<Timed<ResultMessage>> {
    const [answer, ms] = await this.#send((id) => ({ type: 'render', id, markdown }))
    return [answer?.type === 'result' ? answer : null, ms]
  }

  async prepare(language: string): Promise<Timed<PreparedMessage>> {
    const [answer, ms] = await this.#send((id) => ({ type: 'prepare', id, language }))
    return [answer?.type === 'prepared' ? answer : null, ms]
  }

  close(): void {
    this.#worker.terminate()
  }

  async #send(request: (id: number) => WorkerRequest): Promise<Timed<ResultMessage | PreparedMessage>> {
    const id = this.#nextId++
    const started = performance.now()
    const answer = new Promise<ResultMessage | PreparedMessage | null>((resolve) => {
      this.#waiting.set(id, resolve)
      setTimeout(() => resolve(null), DIRECT_REQUEST_TIMEOUT_MS)
    })
    this.#worker.postMessage(request(id))
    const message = await answer
    return [message, performance.now() - started]
  }

  #onMessage(data: unknown): void {
    const message = parseWorkerMessage(data)
    if (message === null) {
      this.unparsed += 1
    } else if (message.type === 'ready') {
      this.readies += 1
    } else if (message.type === 'crashed') {
      this.crashes += 1
    } else if (this.#answered.has(message.id)) {
      this.duplicateAnswers += 1
    } else {
      this.#answered.add(message.id)
      this.#waiting.get(message.id)?.(message.type === 'failed' ? null : message)
    }
  }
}

/** Highlighting, a grammar loaded later and every startup language, through clients. */
export async function clientChecks(container: HTMLElement): Promise<CheckResult[]> {
  const client = markdownClient()
  // A grammar that compiles quickly, so this row shows colours and the policy, not timing.
  const sample = await renderWithUpdate(client, codeBlock(HIGHLIGHT_LANGUAGE, samples.startupBlocks[HIGHLIGHT_LANGUAGE]))
  return [highlightCheck(sample, container), await startupLanguagesCheck(), await lazyLanguageCheck(client)]
}

/**
 * On a worker of its own: the first TypeScript block (plain), the preparation of its grammar and
 * the block rendered again, timed; then a 2 000-line block once TypeScript is prepared, and
 * whether the worker still says `ready` once, and answers each request once, after a grammar
 * chunk loads.
 */
export async function directWorkerChecks(): Promise<CheckResult[]> {
  const worker = new DirectWorker()
  const started = performance.now()
  await waitFor(() => worker.readies > 0, WORKER_START_BUDGET_MS)
  const startMs = rounded(performance.now() - started)
  const first = await catchUp(worker, LONG_BLOCK_LANGUAGE, samples.startupBlocks[LONG_BLOCK_LANGUAGE])
  const longRow = await longBlockCheck(worker, first.prepared)
  const readiesBeforeGrammarLoad = worker.readies
  const lazy = await catchUp(worker, samples.lazyBlock.language, samples.lazyBlock.code)
  await sleep(SECOND_READY_WAIT_MS)
  worker.close()
  return [
    firstHighlightCheck(first),
    longRow,
    readyOnceCheck(worker, { readiesBeforeGrammarLoad, startMs, grammarLoaded: lazy.prepared && lazy.againHighlighted }),
  ]
}

/** Error reports the Markdown checks left, by code; any report fails the row. */
export function reportsCheck(reportsBefore: number): CheckResult {
  const codes = reportedErrors().slice(reportsBefore).map((report) => report.code)
  return { id: 'markdown-reports', status: passIf(codes.length === 0), facts: { reports: codes.length, codes: codes.join(LIST_SEPARATOR) } }
}

/** A worker that never finishes a block is terminated at the budget and a new one is started. */
export async function budgetRestartCheck(createProbeWorker: () => MarkdownWorker): Promise<CheckResult> {
  let starts = 0
  const client = new MarkdownClient({
    createWorker: () => {
      starts += 1
      return createProbeWorker()
    },
  })
  const started = performance.now()
  const result = await client.render(samples.startupBlocks.markdown)
  const elapsedMs = rounded(performance.now() - started)
  client.dispose()
  return {
    id: 'worker-budget-restart',
    status: passIf(result.kind === 'text' && starts === 2 && elapsedMs >= BLOCK_BUDGET_MS),
    facts: { starts, elapsedMs, budgetMs: BLOCK_BUDGET_MS, shownAs: result.kind },
  }
}

function highlightCheck(sample: Delivered, container: HTMLElement): CheckResult {
  const shown = sample.update ?? sample.first
  const plainFirst = !highlighted(sample.first)
  if (shown.kind !== 'html') {
    return { id: 'markdown-highlight', status: 'fail', facts: { language: HIGHLIGHT_LANGUAGE, plainFirst, shownAs: shown.kind } }
  }
  container.innerHTML = shown.html
  const tokens = [...container.querySelectorAll(TOKEN_SELECTOR)]
  const colours = new Set(tokens.map((token) => getComputedStyle(token).color))
  container.replaceChildren()
  const adoptedSheets = document.adoptedStyleSheets.length
  return {
    id: 'markdown-highlight',
    status: passIf(colours.size > 1 && adoptedSheets > 0),
    facts: {
      language: HIGHLIGHT_LANGUAGE,
      plainFirst,
      updateMs: sample.updateMs,
      tokens: tokens.length,
      distinctColours: colours.size,
      adoptedSheets,
    },
  }
}

async function lazyLanguageCheck(client: MarkdownClient): Promise<CheckResult> {
  const { language, code } = samples.lazyBlock
  const delivered = await renderWithUpdate(client, codeBlock(language, code))
  const plainFirst = !highlighted(delivered.first)
  const highlightedLater = delivered.update !== null && highlighted(delivered.update)
  return {
    id: 'markdown-lazy-language',
    status: passIf(plainFirst && highlightedLater),
    facts: { language, plainFirst, highlightedLater, updateMs: delivered.updateMs },
  }
}

/** Every startup language ends highlighted through one client, whose worker is never restarted. */
async function startupLanguagesCheck(): Promise<CheckResult> {
  const blocks: Readonly<Record<string, string>> = samples.startupBlocks
  const counted = countingClient()
  const failed: string[] = []
  let plainFirst = 0
  let secondHighlighted = 0
  const slowest = { language: '', updateMs: 0 }
  for (const language of STARTUP_LANGUAGES) {
    const block = codeBlock(language, blocks[language] ?? '')
    const delivered = await renderWithUpdate(counted.client, block)
    if (!highlighted(delivered.update ?? delivered.first)) failed.push(language)
    if (!highlighted(delivered.first)) plainFirst += 1
    if (delivered.updateMs > slowest.updateMs) Object.assign(slowest, { language, updateMs: delivered.updateMs })
    if (highlighted(await counted.client.render(block))) secondHighlighted += 1
  }
  const workerStarts = counted.starts()
  counted.client.dispose()
  return {
    id: 'markdown-startup-languages',
    status: passIf(failed.length === 0 && secondHighlighted === STARTUP_LANGUAGES.length && workerStarts === 1),
    facts: {
      languages: STARTUP_LANGUAGES.length,
      highlighted: STARTUP_LANGUAGES.length - failed.length,
      failed: failed.join(LIST_SEPARATOR),
      plainFirst,
      secondBlockHighlighted: secondHighlighted,
      slowestUpdate: slowest.language,
      slowestUpdateMs: slowest.updateMs,
      workerStarts,
    },
  }
}

function firstHighlightCheck(times: CatchUpTimes): CheckResult {
  return {
    id: 'markdown-first-highlight',
    status: passIf(caughtUpWithinBudgets(times, BUDGETS)),
    facts: { language: LONG_BLOCK_LANGUAGE, ...times, budgetMs: BLOCK_BUDGET_MS, languageBudgetMs: LANGUAGE_BUDGET_MS },
  }
}

/** The 2 000-line block twice on the direct worker, its language prepared by then. */
async function longBlockCheck(worker: DirectWorker, prepared: boolean): Promise<CheckResult> {
  const long = codeBlock(LONG_BLOCK_LANGUAGE, longCode())
  const [result, firstRunMs] = await worker.render(long)
  const [, secondRunMs] = await worker.render(long)
  const highlightedRun = result !== null && result.html.includes(SHIKI_TOKEN)
  return {
    id: 'markdown-2000-lines',
    status: passIf(highlightedRun && firstRunMs < BLOCK_BUDGET_MS),
    facts: {
      prepared,
      highlighted: highlightedRun,
      firstRunMs: rounded(firstRunMs),
      secondRunMs: rounded(secondRunMs),
      budgetMs: BLOCK_BUDGET_MS,
      lines: LONG_BLOCK_LINES,
      htmlLength: result?.html.length ?? 0,
    },
  }
}

function readyOnceCheck(
  worker: DirectWorker,
  seen: { readiesBeforeGrammarLoad: number; startMs: number; grammarLoaded: boolean },
): CheckResult {
  const clean = worker.duplicateAnswers === 0 && worker.unparsed === 0 && worker.crashes === 0
  return {
    id: 'markdown-ready-once',
    status: passIf(worker.readies === 1 && clean && seen.grammarLoaded),
    facts: {
      ...seen,
      readiesAfterGrammarLoad: worker.readies,
      duplicateAnswers: worker.duplicateAnswers,
      unparsedMessages: worker.unparsed,
      crashes: worker.crashes,
      language: samples.lazyBlock.language,
    },
  }
}

/** A block in a language not prepared yet, its preparation and the block rendered again, timed. */
async function catchUp(worker: DirectWorker, language: string, code: string): Promise<CatchUpTimes> {
  const block = codeBlock(language, code)
  const [first, firstMs] = await worker.render(block)
  const [prepared, prepareMs] = await worker.prepare(language)
  const [again, againMs] = await worker.render(block)
  return {
    firstMs: rounded(firstMs),
    firstPlain: first !== null && !first.html.includes(SHIKI_TOKEN) && first.missingLanguages.includes(language),
    prepared: prepared?.ready === true,
    prepareMs: rounded(prepareMs),
    againMs: rounded(againMs),
    againHighlighted: again !== null && again.html.includes(SHIKI_TOKEN),
  }
}

/** Renders a block and, when it comes back plain, waits for its update until the catch-up time is over. */
async function renderWithUpdate(client: MarkdownClient, markdown: string): Promise<Delivered> {
  const started = performance.now()
  const later: { update: RenderedMarkdown | null; updateMs: number } = { update: null, updateMs: 0 }
  const onUpdate = (result: RenderedMarkdown): void => {
    later.update = result
    later.updateMs = rounded(performance.now() - started)
  }
  const first = await client.render(markdown, { onUpdate })
  const firstMs = rounded(performance.now() - started)
  if (!highlighted(first)) await waitFor(() => later.update !== null, CATCH_UP_TIMEOUT_MS)
  return { first, firstMs, ...later }
}

function countingClient(): CountedClient {
  let starts = 0
  const client = new MarkdownClient({
    createWorker: () => {
      starts += 1
      return startModuleWorker()
    },
  })
  return { client, starts: () => starts }
}

function highlighted(result: RenderedMarkdown): boolean {
  return result.kind === 'html' && result.html.includes(SHIKI_TOKEN)
}

function codeBlock(language: string, code: string): string {
  return [FENCE + language, code, FENCE].join(NEWLINE)
}

function longCode(): string {
  const { lines } = samples.longBlock
  return Array.from({ length: LONG_BLOCK_LINES }, (_, index) => lines[index % lines.length]).join(NEWLINE)
}

function sleep(ms: number): Promise<void> {
  return new Promise((resolve) => setTimeout(resolve, ms))
}
