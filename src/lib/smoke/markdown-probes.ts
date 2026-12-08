/**
 * Checks of the Markdown pipeline in the real engine: the app-wide client (worker, sanitizer and
 * adopted style sheet together) and a second copy of the same worker spoken to directly, which
 * can count its `ready` messages and time a render without the block budget cutting it short.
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
import { parseWorkerMessage, type ResultMessage } from '../markdown/protocol'
import { waitFor } from './attempts'
import { passIf, rounded, type CheckResult } from './checks'
import samples from './samples.json'

/** Lines of the long code block the budget row renders. */
export const LONG_BLOCK_LINES = 2_000
/** Language of the colour check. */
const HIGHLIGHT_LANGUAGE = 'rust'
/** Language of the timed blocks. */
const LONG_BLOCK_LANGUAGE = 'typescript'
/** Longest wait for one direct render; far above the budget so slow renders are still timed. */
const DIRECT_RENDER_TIMEOUT_MS = 30_000
/** Time after a grammar load in which a second `ready` would show up. */
const SECOND_READY_WAIT_MS = 300
const FENCE = '```'
const NEWLINE = '\n'
const SHIKI_BLOCK = 'class="shiki'
const SHIKI_TOKEN = '__shiki_'
const TOKEN_SELECTOR = 'span[class*="__shiki_"]'
const LIST_SEPARATOR = ','

/** A Markdown worker spoken to directly, without the client's queue and budget. */
class DirectWorker {
  readies = 0
  readonly #worker: MarkdownWorker
  readonly #results = new Map<number, (message: ResultMessage | null) => void>()
  #nextId = 1

  constructor() {
    this.#worker = startModuleWorker()
    this.#worker.addEventListener('message', (event) => this.#onMessage(event.data))
  }

  /** Renders a block and resolves with the result and the time it took; null on failure. */
  async render(markdown: string, languages: string[] = []): Promise<[ResultMessage | null, number]> {
    const id = this.#nextId++
    const started = performance.now()
    const result = new Promise<ResultMessage | null>((resolve) => {
      this.#results.set(id, resolve)
      setTimeout(() => resolve(null), DIRECT_RENDER_TIMEOUT_MS)
    })
    this.#worker.postMessage({ type: 'render', id, markdown, languages })
    const message = await result
    return [message, performance.now() - started]
  }

  close(): void {
    this.#worker.terminate()
  }

  #onMessage(data: unknown): void {
    const message = parseWorkerMessage(data)
    if (message?.type === 'ready') this.readies += 1
    if (message?.type === 'result' || message?.type === 'failed') {
      this.#results.get(message.id)?.(message.type === 'result' ? message : null)
    }
  }
}

/** Highlighting, a grammar loaded later and every startup language, through the app client. */
export async function clientChecks(container: HTMLElement): Promise<CheckResult[]> {
  const client = markdownClient()
  // A grammar that compiles quickly, so this row shows colours and the policy, not timing.
  const sample = await client.render(codeBlock(HIGHLIGHT_LANGUAGE, samples.startupBlocks[HIGHLIGHT_LANGUAGE]))
  // The grammar load goes last: in WebKit it starts a second copy of the worker module.
  return [highlightCheck(sample, container), await startupLanguagesCheck(client), await lazyLanguageCheck(client)]
}

/**
 * On a worker of its own: how long the first TypeScript block takes (its grammar compiles on
 * first use), how long a 2 000-line block takes once it has, and whether the worker still says
 * `ready` only once after a grammar chunk loads.
 */
export async function directWorkerChecks(): Promise<CheckResult[]> {
  const worker = new DirectWorker()
  const started = performance.now()
  await waitFor(() => worker.readies > 0, WORKER_START_BUDGET_MS)
  const startMs = rounded(performance.now() - started)
  const [, firstBlockMs] = await worker.render(codeBlock(LONG_BLOCK_LANGUAGE, samples.startupBlocks.typescript))
  const long = codeBlock(LONG_BLOCK_LANGUAGE, longCode())
  const [longResult, firstRunMs] = await worker.render(long)
  const [, secondRunMs] = await worker.render(long)
  const readiesBeforeGrammarLoad = worker.readies
  const { language, code } = samples.lazyBlock
  const [lazy] = await worker.render(codeBlock(language, code), [language])
  const grammarLoaded = lazy !== null && lazy.missingLanguages.length === 0 && lazy.html.includes(SHIKI_BLOCK)
  await new Promise((resolve) => setTimeout(resolve, SECOND_READY_WAIT_MS))
  worker.close()
  return [
    {
      id: 'markdown-first-highlight',
      status: passIf(firstBlockMs < BLOCK_BUDGET_MS),
      facts: { language: LONG_BLOCK_LANGUAGE, firstBlockMs: rounded(firstBlockMs), budgetMs: BLOCK_BUDGET_MS },
    },
    {
      id: 'markdown-2000-lines',
      status: passIf(longResult !== null && firstRunMs < BLOCK_BUDGET_MS),
      facts: {
        firstRunMs: rounded(firstRunMs),
        secondRunMs: rounded(secondRunMs),
        budgetMs: BLOCK_BUDGET_MS,
        lines: LONG_BLOCK_LINES,
        htmlLength: longResult?.html.length ?? 0,
      },
    },
    {
      id: 'markdown-ready-once',
      status: passIf(worker.readies === 1 && grammarLoaded),
      facts: { readiesBeforeGrammarLoad, readiesAfterGrammarLoad: worker.readies, startMs, grammarLoaded, language },
    },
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

function highlightCheck(result: RenderedMarkdown, container: HTMLElement): CheckResult {
  if (result.kind !== 'html') {
    return { id: 'markdown-highlight', status: 'fail', facts: { language: HIGHLIGHT_LANGUAGE, shownAs: result.kind } }
  }
  container.innerHTML = result.html
  const tokens = [...container.querySelectorAll(TOKEN_SELECTOR)]
  const colours = new Set(tokens.map((token) => getComputedStyle(token).color))
  container.replaceChildren()
  const adoptedSheets = document.adoptedStyleSheets.length
  return {
    id: 'markdown-highlight',
    status: passIf(colours.size > 1 && adoptedSheets > 0),
    facts: { language: HIGHLIGHT_LANGUAGE, shownAs: result.kind, tokens: tokens.length, distinctColours: colours.size, adoptedSheets },
  }
}

async function lazyLanguageCheck(client: MarkdownClient): Promise<CheckResult> {
  const { language, code } = samples.lazyBlock
  let deliver: (result: RenderedMarkdown | null) => void = () => {}
  const later = new Promise<RenderedMarkdown | null>((resolve) => {
    deliver = resolve
    setTimeout(() => resolve(null), LANGUAGE_BUDGET_MS + BLOCK_BUDGET_MS)
  })
  const first = await client.render(codeBlock(language, code), (result) => deliver(result))
  const update = await later
  const plainFirst = !highlighted(first)
  const highlightedLater = update !== null && highlighted(update)
  return { id: 'markdown-lazy-language', status: passIf(plainFirst && highlightedLater), facts: { language, plainFirst, highlightedLater } }
}

async function startupLanguagesCheck(client: MarkdownClient): Promise<CheckResult> {
  const blocks: Readonly<Record<string, string>> = samples.startupBlocks
  const failed: string[] = []
  for (const language of STARTUP_LANGUAGES) {
    const result = await client.render(codeBlock(language, blocks[language] ?? ''))
    if (!highlighted(result)) failed.push(language)
  }
  return {
    id: 'markdown-startup-languages',
    status: passIf(failed.length === 0),
    facts: { languages: STARTUP_LANGUAGES.length, highlighted: STARTUP_LANGUAGES.length - failed.length, failed: failed.join(LIST_SEPARATOR) },
  }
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
