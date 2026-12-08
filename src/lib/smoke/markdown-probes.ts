/**
 * Checks of the Markdown pipeline in the real engine. A block in a language the worker has not
 * prepared yet comes back plain first and highlighted later in an update; the checks follow that
 * flow through the app-wide client (worker, sanitizer and adopted style sheet together), through
 * clients of their own that count worker starts, and through a copy of the worker spoken to
 * directly, which counts its messages and times each request without a budget cutting it short.
 */
import { reportedErrors } from '../ipc'
import {
  BLOCK_BUDGET_MS,
  DEFAULT_HIGHLIGHT_LIMIT,
  LANGUAGE_BUDGET_MS,
  MARKDOWN_ERRORS,
  MarkdownClient,
  markdownClient,
  NO_HIGHLIGHT_LIMIT,
  startModuleWorker,
  WORKER_START_BUDGET_MS,
  type HighlightLimit,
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
  cancelHeld,
  caughtUpWithinBudgets,
  passIf,
  restartsBounded,
  rounded,
  type CatchUpTimes,
  type CheckResult,
  type MarkdownBudgets,
} from './checks'
import samples from './samples.json'

/** Lines of the long code block the budget rows render. */
export const LONG_BLOCK_LINES = 2_000
/** Language of the colour check. */
const HIGHLIGHT_LANGUAGE = 'rust'
/** Language of the timed blocks. */
const LONG_BLOCK_LANGUAGE = 'typescript'
/** Languages of the two cancel scenarios; neither is prepared in a fresh worker. */
const IN_FLIGHT_CANCEL_LANGUAGE = 'python'
const QUEUED_CANCEL_LANGUAGE = 'go'
/** Longest wait for one direct request; far above the budgets so slow requests are still timed. */
const DIRECT_REQUEST_TIMEOUT_MS = 30_000
/** Time after a grammar load in which a second `ready` would show up. */
const SECOND_READY_WAIT_MS = 300
/** Longest wait for the update of a plain block: the request ahead, one preparation, the render again. */
const CATCH_UP_TIMEOUT_MS = LANGUAGE_BUDGET_MS + 2 * BLOCK_BUDGET_MS
/** Rounds of the long and the short block in turn. */
const FALLBACK_ROUNDS = 3
/** The long block runs past the budget once; later blocks as long are not highlighted again. */
const FALLBACK_RESTARTS = 1
/** Time after the last expected delivery in which a late one would show up. */
const SETTLE_MS = BLOCK_BUDGET_MS
const BUDGETS: MarkdownBudgets = { blockMs: BLOCK_BUDGET_MS, languageMs: LANGUAGE_BUDGET_MS }
const STALE_TAG = 'old'
const FRESH_TAG = 'new'
const FIRST_SUFFIX = '-first'
const UPDATE_SUFFIX = '-update'
const SHOWN_HIGHLIGHTED = 'highlighted'
const SHOWN_PLAIN = 'plain'
const SHOWN_OVERSIZED = 'plain-large'
const FENCE = '```'
const NEWLINE = '\n'
const SHIKI_TOKEN = '__shiki_'
const TOKEN_SELECTOR = 'span[class*="__shiki_"]'
const LIST_SEPARATOR = ','
const PAIR_SEPARATOR = ':'

type Timed<T> = readonly [T | null, number]

/** What a client delivered for one block: its first result and, when one came, the update. */
interface Delivered {
  readonly first: RenderedMarkdown
  readonly firstMs: number
  readonly update: RenderedMarkdown | null
  readonly updateMs: number
}

/** How `renderWithUpdate` renders and how long it waits for an update. */
interface UpdateOptions {
  readonly highlightLimit?: HighlightLimit
  /** Stops waiting for the update once true. */
  readonly giveUp?: () => boolean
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

  async render(markdown: string, highlightLimit: HighlightLimit = DEFAULT_HIGHLIGHT_LIMIT): Promise<Timed<ResultMessage>> {
    const [answer, ms] = await this.#send((id) => ({ type: 'render', id, markdown, highlightLimit }))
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

/** What the renders of one cancel scenario delivered, in arrival order. */
class DeliveryLog {
  readonly tags: string[] = []
  /** Whether the latest delivery under each tag was highlighted. */
  readonly highlightedNow = new Map<string, boolean>()

  /** Renders a block, recording its first result and its update under `tag`; resolves true when it was rejected. */
  render(client: MarkdownClient, markdown: string, tag: string, signal?: AbortSignal): Promise<boolean> {
    const record = (suffix: string, result: RenderedMarkdown): void => {
      this.tags.push(tag + suffix)
      this.highlightedNow.set(tag, highlighted(result))
    }
    return client.render(markdown, { signal, onUpdate: (result) => record(UPDATE_SUFFIX, result) }).then(
      (result) => {
        record(FIRST_SUFFIX, result)
        return false
      },
      () => true,
    )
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
 * On a worker of its own, each startup language in turn: the first block (plain), the
 * preparation of its grammar and the block rendered again, timed. Then a 2 000-line block once
 * TypeScript is prepared, and whether the worker still says `ready` once, and answers each
 * request once, after a grammar chunk loads.
 */
export async function directWorkerChecks(): Promise<CheckResult[]> {
  const worker = new DirectWorker()
  const started = performance.now()
  await waitFor(() => worker.readies > 0, WORKER_START_BUDGET_MS)
  const startMs = rounded(performance.now() - started)
  const blocks: Readonly<Record<string, string>> = samples.startupBlocks
  const times = new Map<string, CatchUpTimes>()
  for (const language of STARTUP_LANGUAGES) times.set(language, await catchUp(worker, language, blocks[language] ?? ''))
  const longRow = await longBlockCheck(worker, times.get(LONG_BLOCK_LANGUAGE)?.prepared ?? false)
  const readiesBeforeGrammarLoad = worker.readies
  const lazy = await catchUp(worker, samples.lazyBlock.language, samples.lazyBlock.code)
  await sleep(SECOND_READY_WAIT_MS)
  worker.close()
  return [
    firstHighlightCheck(times.get(LONG_BLOCK_LANGUAGE)),
    languageBudgetsCheck(times),
    longRow,
    readyOnceCheck(worker, { readiesBeforeGrammarLoad, startMs, grammarLoaded: lazy.prepared && lazy.againHighlighted }),
  ]
}

/** Error reports the Markdown checks left, by code; any report fails the row. */
export function reportsCheck(reportsBefore: number): CheckResult {
  const codes = reportedErrors().slice(reportsBefore).map((report) => report.code)
  return { id: 'markdown-reports', status: passIf(codes.length === 0), facts: { reports: codes.length, codes: codes.join(LIST_SEPARATOR) } }
}

/**
 * Content that changes while its block is rendering: the old render is cancelled once while its
 * first render is with the worker and once while its update is still to come. Nothing of the old
 * content may arrive after the cancel, and the view has to end on the new content.
 */
export async function cancelCheck(): Promise<CheckResult> {
  const counted = countingClient()
  await counted.client.render(samples.startupBlocks.markdown)
  const inFlight = await cancelScenario(counted.client, IN_FLIGHT_CANCEL_LANGUAGE, false)
  const queued = await cancelScenario(counted.client, QUEUED_CANCEL_LANGUAGE, true)
  counted.client.dispose()
  return {
    id: 'markdown-cancel',
    status: passIf(inFlight.held && inFlight.rejected && queued.held && counted.starts() === 1),
    facts: {
      inFlight: inFlight.deliveries,
      inFlightRejected: inFlight.rejected,
      queued: queued.deliveries,
      workerStarts: counted.starts(),
    },
  }
}

/**
 * The 2 000-line block, asked to be highlighted whatever its size, and a short block of the same
 * language, in turn through one client. The long block runs past the budget once and stays plain
 * text; later blocks as long are sent without highlighting, the short block still ends
 * highlighted every time, and the worker restarts at most once.
 */
export async function longBlockFallbackCheck(): Promise<CheckResult> {
  const reportsBefore = reportedErrors().length
  const counted = countingClient()
  const long = codeBlock(LONG_BLOCK_LANGUAGE, longCode())
  const short = codeBlock(LONG_BLOCK_LANGUAGE, samples.startupBlocks[LONG_BLOCK_LANGUAGE])
  const shown: string[] = []
  let shortHighlighted = 0
  for (let round = 0; round < FALLBACK_ROUNDS; round += 1) {
    const startsBefore = counted.starts()
    const giveUp = (): boolean => counted.starts() > startsBefore
    shown.push(shownAs(await renderWithUpdate(counted.client, long, { highlightLimit: NO_HIGHLIGHT_LIMIT, giveUp })))
    if (shownAs(await renderWithUpdate(counted.client, short)) === SHOWN_HIGHLIGHTED) shortHighlighted += 1
  }
  const startsAfterBlocks = counted.starts()
  await sleep(SETTLE_MS)
  const startsAfterSettle = counted.starts()
  counted.client.dispose()
  const codes = reportedErrors().slice(reportsBefore).map((report) => report.code)
  const budgetReports = codes.filter((code) => code === MARKDOWN_ERRORS.budgetExceeded).length
  const bounded = restartsBounded(startsAfterSettle, FALLBACK_RESTARTS) && startsAfterSettle === startsAfterBlocks
  return {
    id: 'markdown-long-block-fallback',
    status: passIf(bounded && shortHighlighted === FALLBACK_ROUNDS && budgetReports === codes.length),
    facts: {
      rounds: FALLBACK_ROUNDS,
      longShown: shown.join(LIST_SEPARATOR),
      shortHighlighted,
      workerStarts: startsAfterSettle,
      budgetReports,
      otherReports: codes.length - budgetReports,
    },
  }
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

function firstHighlightCheck(times: CatchUpTimes | undefined): CheckResult {
  if (times === undefined) return { id: 'markdown-first-highlight', status: 'fail', facts: { language: LONG_BLOCK_LANGUAGE } }
  return {
    id: 'markdown-first-highlight',
    status: passIf(caughtUpWithinBudgets(times, BUDGETS)),
    facts: { language: LONG_BLOCK_LANGUAGE, ...times, budgetMs: BLOCK_BUDGET_MS, languageBudgetMs: LANGUAGE_BUDGET_MS },
  }
}

function languageBudgetsCheck(times: ReadonlyMap<string, CatchUpTimes>): CheckResult {
  const entries = [...times]
  const failed = entries.filter(([, entry]) => !caughtUpWithinBudgets(entry, BUDGETS)).map(([language]) => language)
  const pairs = (pick: (entry: CatchUpTimes) => number): string =>
    entries.map(([language, entry]) => language + PAIR_SEPARATOR + pick(entry)).join(LIST_SEPARATOR)
  return {
    id: 'markdown-language-budgets',
    status: passIf(entries.length === STARTUP_LANGUAGES.length && failed.length === 0),
    facts: {
      languages: entries.length,
      failed: failed.join(LIST_SEPARATOR),
      maxFirstMs: Math.max(...entries.map(([, entry]) => entry.firstMs)),
      maxPrepareMs: Math.max(...entries.map(([, entry]) => entry.prepareMs)),
      maxAgainMs: Math.max(...entries.map(([, entry]) => entry.againMs)),
      prepareMs: pairs((entry) => entry.prepareMs),
      againMs: pairs((entry) => entry.againMs),
    },
  }
}

/** The 2 000-line block highlighted twice on the direct worker, its language prepared by then. */
async function longBlockCheck(worker: DirectWorker, prepared: boolean): Promise<CheckResult> {
  const long = codeBlock(LONG_BLOCK_LANGUAGE, longCode())
  const [result, firstRunMs] = await worker.render(long, NO_HIGHLIGHT_LIMIT)
  const [, secondRunMs] = await worker.render(long, NO_HIGHLIGHT_LIMIT)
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

/**
 * Old content cancelled for new content in the same language: right after its render is sent
 * (`afterFirst` false), or once its plain first result is in and its update is still to come.
 */
async function cancelScenario(
  client: MarkdownClient,
  language: string,
  afterFirst: boolean,
): Promise<{ deliveries: string; rejected: boolean; held: boolean }> {
  const blocks: Readonly<Record<string, string>> = samples.startupBlocks
  const code = blocks[language] ?? ''
  const log = new DeliveryLog()
  const old = new AbortController()
  const oldRender = log.render(client, codeBlock(language, code), STALE_TAG, old.signal)
  if (afterFirst) await oldRender
  const cancelledAt = log.tags.length
  old.abort()
  const rejected = await oldRender
  await log.render(client, codeBlock(language, code + NEWLINE + code), FRESH_TAG)
  await waitFor(() => log.highlightedNow.get(FRESH_TAG) === true, CATCH_UP_TIMEOUT_MS)
  await sleep(SETTLE_MS)
  const held = cancelHeld(log.tags, cancelledAt, STALE_TAG, FRESH_TAG) && log.highlightedNow.get(FRESH_TAG) === true
  return { deliveries: log.tags.join(LIST_SEPARATOR), rejected, held }
}

/**
 * Renders a block and, when it comes back plain for a grammar not prepared yet, waits for its
 * update until `giveUp` holds or the catch-up time is over. A block plain for its size gets no update.
 */
async function renderWithUpdate(client: MarkdownClient, markdown: string, options: UpdateOptions = {}): Promise<Delivered> {
  const { highlightLimit, giveUp = () => false } = options
  const started = performance.now()
  const later: { update: RenderedMarkdown | null; updateMs: number } = { update: null, updateMs: 0 }
  const onUpdate = (result: RenderedMarkdown): void => {
    later.update = result
    later.updateMs = rounded(performance.now() - started)
  }
  const first = await client.render(markdown, { onUpdate, highlightLimit })
  const firstMs = rounded(performance.now() - started)
  if (!highlighted(first) && !oversized(first)) await waitFor(() => later.update !== null || giveUp(), CATCH_UP_TIMEOUT_MS)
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

/** Left plain, at least in part, because it was past the highlight limit. */
function oversized(result: RenderedMarkdown): boolean {
  return result.kind === 'html' && (result.oversizedCode ?? 0) > 0
}

function shownAs(delivered: Delivered): string {
  const shown = delivered.update ?? delivered.first
  if (highlighted(shown)) return SHOWN_HIGHLIGHTED
  return oversized(shown) ? SHOWN_OVERSIZED : SHOWN_PLAIN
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
