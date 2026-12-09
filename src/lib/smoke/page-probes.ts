/**
 * Checks that run in the page itself: identity, IPC transport, CSS support, network attempts,
 * script execution and leaving the app origin. Each returns check rows; none throws.
 */
import { IpcError, smokeInfo, UNKNOWN_ERROR_KIND } from '../ipc'
import {
  errorName,
  LOADED,
  loopbackTarget,
  runAttempt,
  SHARED_RUNNERS,
  untilEvent,
  waitFor,
  VIOLATION_WAIT_MS,
  type AttemptRunner,
  type SharedAttemptKind,
} from './attempts'
import type { CheckId } from './check-ids'
import { attemptResult, isDebugIdentity, passIf, scriptResult, type CheckResult, type CheckStatus } from './checks'
import samples from './samples.json'

/** Reserved domain for leaving the app: it can never resolve to a real host. */
const OUTSIDE_URL = 'https://example.invalid/'
/** Time a refused navigation or window gets to happen anyway before the page looks again. */
const NAVIGATION_WAIT_MS = 1_000
const PROBE_FONT_FAMILY = 'aipdxSmokeProbe'
const IPC_SCHEMES = ['ipc:', 'http://ipc.localhost']
const RAN = 'ran'
const SMOKE_INFO_COMMAND = 'smoke_info'
const QUEUED = 'queued'
const NOT_QUEUED = 'notQueued'

const PAGE_ONLY_RUNNERS = {
  // A beacon gives no failure signal of its own; only the violation tells it was refused.
  beacon: async (url) => [true, navigator.sendBeacon(url, '') ? QUEUED : NOT_QUEUED],
  image: (url) =>
    untilEvent((done) => {
      const image = new Image()
      image.addEventListener('load', () => done(false, LOADED))
      image.addEventListener('error', (event) => done(true, event.type))
      image.src = url
    }),
  stylesheet: (url) =>
    untilEvent((done) => {
      const link = document.createElement('link')
      link.rel = 'stylesheet'
      link.addEventListener('load', () => done(false, LOADED))
      link.addEventListener('error', (event) => {
        link.remove()
        done(true, event.type)
      })
      link.href = url
      document.head.append(link)
    }),
  font: (url) =>
    untilEvent((done) => {
      new FontFace(PROBE_FONT_FAMILY, `url(${url})`).load().then(
        () => done(false, LOADED),
        (error: unknown) => done(true, errorName(error)),
      )
    }),
} as const satisfies Record<string, AttemptRunner>

type PageAttemptKind = SharedAttemptKind | keyof typeof PAGE_ONLY_RUNNERS

/** The row of each attempt the page makes, in the order they run. */
const PAGE_ATTEMPT_IDS = {
  fetch: 'page-fetch',
  xhr: 'page-xhr',
  websocket: 'page-websocket',
  eventsource: 'page-eventsource',
  import: 'page-import',
  beacon: 'page-beacon',
  image: 'page-image',
  stylesheet: 'page-stylesheet',
  font: 'page-font',
} as const satisfies Record<PageAttemptKind, CheckId>

const SCRIPT_ELEMENT_DIRECTIVES = ['script-src-elem', 'script-src']
const SCRIPT_ATTRIBUTE_DIRECTIVES = ['script-src-attr', 'script-src']
const SCRIPT_DIRECTIVES = ['script-src']
const CONNECT_DIRECTIVES = ['connect-src']

/**
 * The directives that govern each kind of page request. A violation counts for an attempt only
 * when it names one of them; the element and attribute forms of a directive fall back to it.
 */
const PAGE_ATTEMPT_DIRECTIVES: Readonly<Record<PageAttemptKind, readonly string[]>> = {
  fetch: CONNECT_DIRECTIVES,
  xhr: CONNECT_DIRECTIVES,
  websocket: CONNECT_DIRECTIVES,
  eventsource: CONNECT_DIRECTIVES,
  import: SCRIPT_ELEMENT_DIRECTIVES,
  beacon: CONNECT_DIRECTIVES,
  image: ['img-src'],
  stylesheet: ['style-src-elem', 'style-src'],
  font: ['font-src'],
}

/** Rows of the page's network attempts. */
export const PAGE_NETWORK_IDS: readonly CheckId[] = Object.values(PAGE_ATTEMPT_IDS)

/**
 * True when the backend registers the debug-only command: Tauri builds the frontend with
 * `TAURI_ENV_DEBUG=true` for a debug binary (`build --debug`, `dev`), and only a debug binary
 * has the command. False only under a development server in front of a release binary or of
 * no app at all, the one case in which the command is missing on purpose.
 */
export const SMOKE_COMMAND_EXPECTED: boolean = import.meta.env.TAURI_ENV_DEBUG === 'true'

/**
 * Status of the identity rows when the command failed. Where the command must exist any failure
 * is a FAIL; where it is missing on purpose, a failed command call (the backend answers an
 * unknown command with a bare message, so the error has no kind) only means "not measurable".
 */
export function smokeInfoFailureStatus(error: unknown, commandExpected: boolean): CheckStatus {
  const missingCommand = error instanceof IpcError && error.kind === UNKNOWN_ERROR_KIND
  return !commandExpected && missingCommand ? 'unavailable' : 'fail'
}

/** Debug identity, data directory and engine version from the debug-only command. */
export async function identityChecks(commandExpected = SMOKE_COMMAND_EXPECTED): Promise<CheckResult[]> {
  const transport = watchIpcRequests()
  try {
    const info = await smokeInfo()
    return [
      { id: 'identity', status: passIf(isDebugIdentity(info)), facts: { identifier: info.identifier, dataDir: info.data_dir } },
      { id: 'webkit-version', status: 'info', facts: { version: info.webkit_version } },
      transport.result(),
    ]
  } catch (error) {
    const status = smokeInfoFailureStatus(error, commandExpected)
    const kind = error instanceof IpcError ? error.kind : ''
    const facts = { command: SMOKE_INFO_COMMAND, error: errorName(error), kind, commandExpected }
    return [
      { id: 'identity', status, facts },
      { id: 'webkit-version', status, facts },
      transport.result(),
    ]
  } finally {
    transport.stop()
  }
}

/** Which of the features that need `@supports` the engine has; `:has()` is required. */
export function cssSupportCheck(): CheckResult {
  const facts = {
    contentVisibility: CSS.supports('content-visibility', 'auto'),
    scrollbarColor: CSS.supports('scrollbar-color', 'auto'),
    has: CSS.supports('selector(:has(a))'),
  }
  return { id: 'css-supports', status: passIf(facts.has), facts }
}

/** Every way the page could reach the network, each against its own loopback address. */
export async function pageNetworkChecks(): Promise<CheckResult[]> {
  const runners: Readonly<Record<PageAttemptKind, AttemptRunner>> = { ...SHARED_RUNNERS, ...PAGE_ONLY_RUNNERS }
  const results: CheckResult[] = []
  for (const [kind, id] of Object.entries(PAGE_ATTEMPT_IDS) as [PageAttemptKind, CheckId][]) {
    const outcome = await runAttempt(document, loopbackTarget(kind), runners[kind])
    results.push(attemptResult(id, outcome, PAGE_ATTEMPT_DIRECTIVES[kind]))
  }
  return results
}

/** Inline script, inline handler, `eval` and `new Function` must all be refused. */
export async function scriptChecks(): Promise<CheckResult[]> {
  const root = document.documentElement
  return [
    await scriptCheck('inline-script', SCRIPT_ELEMENT_DIRECTIVES, () => {
      const script = document.createElement('script')
      script.textContent = samples.inlineScript
      document.body.append(script)
      script.remove()
    }, () => root.dataset.smokeInlineScript === RAN),
    await scriptCheck('inline-handler', SCRIPT_ATTRIBUTE_DIRECTIVES, () => {
      const element = document.createElement('div')
      element.setAttribute('onclick', samples.inlineHandler)
      element.click()
    }, () => root.dataset.smokeInlineHandler === RAN),
    await scriptCheck('eval', SCRIPT_DIRECTIVES, () => globalThis.eval(samples.evalSource), () => root.dataset.smokeEval === RAN),
    await scriptCheck(
      'function-constructor',
      SCRIPT_DIRECTIVES,
      () => new Function(samples.functionSource)(),
      () => root.dataset.smokeFunction === RAN,
    ),
  ]
}

/** `window.open` to another origin must give no window. */
export async function windowOpenCheck(): Promise<CheckResult> {
  const opened = window.open(OUTSIDE_URL, '_blank')
  await delay(NAVIGATION_WAIT_MS)
  const refused = opened === null || opened.closed
  return { id: 'window-open', status: passIf(refused), facts: { returnedWindow: opened !== null } }
}

/**
 * Navigation to another origin must be cancelled. If it were not, this page would be gone and
 * its row would never be written, which a headless run reads as a failure.
 */
export async function navigationCheck(): Promise<CheckResult> {
  const before = location.href
  location.assign(OUTSIDE_URL)
  await delay(NAVIGATION_WAIT_MS)
  return { id: 'cross-origin-navigation', status: passIf(location.href === before), facts: { stayed: location.href === before } }
}

async function scriptCheck(
  id: CheckId,
  expected: readonly string[],
  run: () => void,
  ran: () => boolean,
): Promise<CheckResult> {
  const directives: string[] = []
  const onViolation = (event: SecurityPolicyViolationEvent): void => {
    directives.push(event.effectiveDirective || event.violatedDirective)
  }
  document.addEventListener('securitypolicyviolation', onViolation)
  let thrown = ''
  try {
    run()
  } catch (error) {
    thrown = errorName(error)
  }
  await waitFor(() => directives.length > 0, VIOLATION_WAIT_MS)
  document.removeEventListener('securitypolicyviolation', onViolation)
  return scriptResult(id, { executed: ran(), thrown, directives }, expected)
}

/**
 * Tauri sends a command with fetch() to its IPC scheme; once such a request fails (a policy that
 * leaves the scheme out), it warns on the console and uses postMessage from then on. Watching
 * fetch while one command runs shows which way it went and whether the request failed.
 */
function watchIpcRequests(): { result: () => CheckResult; stop: () => void } {
  const original = window.fetch
  let requests = 0
  let failures = 0
  window.fetch = (input, init) => {
    const response = original.call(window, input, init)
    const url = input instanceof Request ? input.url : String(input)
    if (IPC_SCHEMES.some((scheme) => url.startsWith(scheme))) {
      requests += 1
      response.catch(() => {
        failures += 1
      })
    }
    return response
  }
  return {
    result: () => ({
      id: 'ipc-custom-protocol',
      status: passIf(requests > 0 && failures === 0),
      facts: { ipcRequests: requests, failedRequests: failures },
    }),
    stop: () => {
      window.fetch = original
    },
  }
}

function delay(ms: number): Promise<void> {
  return new Promise((resolve) => setTimeout(resolve, ms))
}
