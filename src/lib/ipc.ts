/**
 * The only way the UI talks to the Rust side, and the only error path of the UI.
 * This is the one module that imports `@tauri-apps/api`: commands go through `invokeCommand`,
 * and the window theme, which the Tauri window API reads over IPC, goes through the functions
 * below. A test keeps every other module off the Tauri packages.
 * There is no fallback transport: outside the app window every command fails.
 */

import { invoke, type InvokeArgs } from '@tauri-apps/api/core'
import { listen } from '@tauri-apps/api/event'
import { getCurrentWindow } from '@tauri-apps/api/window'
import type { ErrorKind } from './gen/ErrorKind'
import type { IndexPhase } from './gen/IndexPhase'
import type { IndexProgress } from './gen/IndexProgress'
import type { IndexStatus } from './gen/IndexStatus'
import type { Page } from './gen/Page'
import type { ProjectListRequest } from './gen/ProjectListRequest'
import type { ProjectSummary } from './gen/ProjectSummary'
import type { SessionListRequest } from './gen/SessionListRequest'
import type { SessionRequest } from './gen/SessionRequest'
import type { SessionSummary } from './gen/SessionSummary'
import type { SessionView } from './gen/SessionView'
import type { SmokeInfo } from './gen/SmokeInfo'

/**
 * Backend commands, as named in the command surface of the architecture. A command added on
 * the Rust side adds its name here and its function to this module; generated bindings can
 * replace this list later.
 */
export type CommandName =
  | 'index_status'
  | 'list_projects'
  | 'list_sessions'
  | 'get_session'
  | 'get_record_body'
  | 'search'
  | 'get_activity'
  | 'get_usage'
  | 'list_setting_sources'
  | 'get_effective_settings'
  | 'read_source'
  | 'get_prefs'
  | 'set_prefs'
  | 'pick_root_dir'
  | 'rebuild_index'
  | 'purge_gone'
  | 'copy_resume_command'
  | 'list_parse_issues'
  | 'export_csv'
  | 'import_price_table'
  | 'reveal_in_file_manager'
  | 'open_external'
  | 'reveal_value'
  | 'export_archive'
  | 'restore_backup'
  | 'reset_index'
  | 'smoke_info'

/** The colour scheme of the app window as the desktop reports it. */
export type WindowTheme = 'light' | 'dark'

/** Kind given to failures whose payload does not carry a usable kind. */
export const UNKNOWN_ERROR_KIND = 'unknown'

/** Kind given when the running build has no handler for the command. */
export const COMMAND_NOT_FOUND_KIND = 'ipc.command_not_found'

/** Kind given when the capability rules refuse the command. */
export const NOT_ALLOWED_KIND = 'ipc.not_allowed'

// Kinds only this module assigns; a backend error that claims one of them gets the unknown kind.
const RUNTIME_KINDS: ReadonlySet<string> = new Set([COMMAND_NOT_FOUND_KIND, NOT_ALLOWED_KIND])

/**
 * Every error kind a backend command returns, as the generated `ErrorKind` lists them. The type
 * check fails when a kind is left out or one is not a backend kind.
 */
export const BACKEND_ERROR_KINDS = everyMember<ErrorKind>()([
  'index.unavailable',
  'index.missing',
  'index.not_ready',
  'index.newer_schema',
  'index.unusable',
  'index.busy',
  'index.corrupt',
  'index.failed',
  'index.setup_failed',
  'index.crashed',
  'query.invalid_cursor',
  'query.invalid_argument',
  'query.not_found',
  'internal',
])

// Keyed by the kind itself, so a lookup hands back the listed string, never a value it was given.
const KNOWN_BACKEND_KINDS: ReadonlyMap<unknown, ErrorKind> = new Map(BACKEND_ERROR_KINDS.map((kind) => [kind, kind]))

/** The event the backend sends as the indexing moves on, with an `IndexProgress` payload. */
const PROGRESS_EVENT = 'index://progress'
const INDEX_COMPONENT = 'index' satisfies ErrorComponent
const PROGRESS_REJECTED = 'index.progress_rejected' satisfies ErrorCode
const PROGRESS_HANDLER_FAILED = 'index.progress_handler_failed' satisfies ErrorCode
const PROGRESS_STOP_FAILED = 'index.progress_stop_failed' satisfies ErrorCode
// The message of the error a failed subscription rejects with, in place of the runtime's own.
const PROGRESS_UNAVAILABLE = 'index.progress_unavailable'

const KNOWN_PHASES: ReadonlySet<unknown> = new Set(
  everyMember<IndexPhase>()(['starting', 'scanning', 'indexing', 'ready', 'failed']),
)

/** What the progress handler reads of a Tauri event. */
interface EventWithPayload {
  readonly payload: unknown
}

/** The fields of a progress update that hold a count. */
type CountField = {
  [Field in keyof IndexProgress]: IndexProgress[Field] extends number ? Field : never
}[keyof IndexProgress]

const PHASE_FIELD = 'phase' satisfies keyof IndexProgress
const COUNT_FIELDS = everyMember<CountField>()(['files_done', 'files_total', 'bytes_done', 'bytes_total', 'bad_lines'])
// Every field is the phase or a count; a field of another type fails the type check here.
const PROGRESS_FIELD_COUNT = everyMember<keyof IndexProgress>()([PHASE_FIELD, ...COUNT_FIELDS]).length

/**
 * Every error code the UI may report. Codes are fixed names, never built from runtime
 * values, so a report cannot carry user content. A new failure adds its code here.
 */
export const ERROR_CODES = [
  'theme.window_unavailable',
  'markdown.budget_exceeded',
  'markdown.language_budget_exceeded',
  'markdown.worker_failed',
  'markdown.render_failed',
  'markdown.unexpected_message',
  'markdown.style_rejected',
  'markdown.highlighter_unavailable',
  'markdown.highlight_failed',
  'markdown.language_load_failed',
  'markdown.output_too_large',
  'markdown.sanitize_failed',
  'markdown.update_handler_failed',
  'index.progress_rejected',
  'index.progress_handler_failed',
  'index.progress_stop_failed',
] as const

/** Every part of the UI that reports errors. A new reporting module adds its name here. */
export const ERROR_COMPONENTS = ['theme', 'markdown', 'index'] as const

export type ErrorCode = (typeof ERROR_CODES)[number]
export type ErrorComponent = (typeof ERROR_COMPONENTS)[number]

/** Stored in place of a report field that is not on its list, so free text never gets stored. */
export const UNKNOWN_REPORT_FIELD = 'unknown'

const MAX_STORED_REPORTS = 100

// Error kinds are identifiers; anything else may hold user content.
const IDENTIFIER = /^[A-Za-z0-9_.:-]{1,64}$/

const KNOWN_CODES: ReadonlySet<string> = new Set(ERROR_CODES)
const KNOWN_COMPONENTS: ReadonlySet<string> = new Set(ERROR_COMPONENTS)

/** A failed command. Keeps the command name and the error kind; the backend message is dropped. */
export class IpcError extends Error {
  readonly command: CommandName
  readonly kind: string

  constructor(command: CommandName, kind: string) {
    super(`${command}: ${kind}`)
    this.name = 'IpcError'
    this.command = command
    this.kind = kind
  }
}

/** What the UI may record about an error: which error and where, never its text. */
export interface ErrorReport {
  readonly code: ErrorCode
  readonly component: ErrorComponent
}

/** A recorded report; a field that was not on its list reads `unknown`. */
export interface StoredErrorReport {
  readonly code: ErrorCode | typeof UNKNOWN_REPORT_FIELD
  readonly component: ErrorComponent | typeof UNKNOWN_REPORT_FIELD
}

const UNKNOWN_REPORT: StoredErrorReport = Object.freeze({
  code: UNKNOWN_REPORT_FIELD,
  component: UNKNOWN_REPORT_FIELD,
})

const reports: StoredErrorReport[] = []

/**
 * Runs a backend command; a rejection becomes an `IpcError` carrying only its kind: the backend's
 * own kind, `COMMAND_NOT_FOUND_KIND`, `NOT_ALLOWED_KIND` or `UNKNOWN_ERROR_KIND`.
 */
export async function invokeCommand<T>(command: CommandName, args?: InvokeArgs): Promise<T> {
  try {
    return await invoke<T>(command, args)
  } catch (error) {
    throw new IpcError(command, typeof error === 'string' ? runtimeErrorKind(command, error) : errorKind(error))
  }
}

/** Web engine version, identifier and data directory. Only debug builds register the command. */
export async function smokeInfo(): Promise<SmokeInfo> {
  return invokeCommand<SmokeInfo>('smoke_info')
}

/** The phase, progress, roots and size of the index. */
export async function indexStatus(): Promise<IndexStatus> {
  return invokeCommand<IndexStatus>('index_status')
}

/** The projects of every transcript root, or of the one `request.root_id` names. */
export async function listProjects(request: ProjectListRequest): Promise<ProjectSummary[]> {
  return invokeCommand<ProjectSummary[]>('list_projects', { request })
}

/** A page of the session list, newest first; `request.cursor` is the one the previous page gave. */
export async function listSessions(request: SessionListRequest): Promise<Page<SessionSummary>> {
  return invokeCommand<Page<SessionSummary>>('list_sessions', { request })
}

/** The header of a session and a page of its messages, oldest first. */
export async function getSession(request: SessionRequest): Promise<SessionView> {
  return invokeCommand<SessionView>('get_session', { request })
}

/**
 * The kind of a failed backend command, for telling failures apart; `null` for anything else:
 * a value that is not an `IpcError`, a kind this module assigns, or an unknown kind. The kind is
 * read once; a getter or proxy that throws yields `null`, so its error cannot escape.
 */
export function backendErrorKind(error: unknown): ErrorKind | null {
  try {
    if (!(error instanceof IpcError)) return null
    const { kind } = error as { readonly kind: unknown }
    return KNOWN_BACKEND_KINDS.get(kind) ?? null
  } catch {
    return null
  }
}

/**
 * Calls `handler` with each index progress update; resolves to the function that stops it.
 * A payload that is not exactly an `IndexProgress` is dropped and reported, and so is an error
 * the handler throws or a rejection of the promise an async handler returns; neither ends the
 * subscription. Rejects outside the app window, without
 * the runtime's message. The stop function returns nothing and never throws: when the runtime
 * fails to end the subscription, that is reported without the runtime's message.
 */
export async function onIndexProgress(handler: (progress: IndexProgress) => void): Promise<() => void> {
  let stopped = false
  let unlisten: () => void
  try {
    unlisten = await listen<unknown>(PROGRESS_EVENT, (event) => {
      if (!stopped) deliverProgress(event, handler)
    })
  } catch {
    throw new Error(PROGRESS_UNAVAILABLE)
  }
  return () => {
    if (stopped) return
    stopped = true
    runReported(unlisten, PROGRESS_STOP_FAILED)
  }
}

/** The current window theme; `null` when the platform does not report one. Rejects outside the app. */
export async function windowTheme(): Promise<WindowTheme | null> {
  return getCurrentWindow().theme()
}

/** Calls `handler` on every window theme change; resolves to the function that stops it. */
export async function onWindowThemeChanged(handler: (theme: WindowTheme) => void): Promise<() => void> {
  return getCurrentWindow().onThemeChanged(({ payload }) => handler(payload))
}

/**
 * Records an error by code and component. Other properties of the argument are ignored,
 * and a malformed argument is recorded as unknown instead of throwing.
 * Kept in memory until the backend has a command to receive reports.
 */
export function reportError(report: ErrorReport): void {
  reports.push(readReport(report))
  if (reports.length > MAX_STORED_REPORTS) reports.shift()
}

/** The most recent reports, oldest first. The records are frozen. */
export function reportedErrors(): readonly StoredErrorReport[] {
  return [...reports]
}

/*
 * The Tauri runtime rejects with a bare message, never an object, when the build has no handler
 * for a command or its access rules refuse it (tauri 2.13: `webview/mod.rs`, `ipc/authority.rs`).
 * Every form starts with the name of the command that was called and is matched whole or by that
 * prefix; anything else, a handler's own text included, is unknown. Only the kind is kept. These
 * are Tauri's internal messages: a form a later version words differently becomes unknown.
 */
function runtimeErrorKind(command: CommandName, message: string): string {
  if (message === `Command ${command} not found`) return COMMAND_NOT_FOUND_KIND
  if (message === `Command ${command} not allowed by ACL`) return NOT_ALLOWED_KIND
  const refused =
    message.startsWith(`${command} not allowed. `) ||
    message.startsWith(`${command} not allowed on `) ||
    message.startsWith(`${command} explicitly denied `)
  return refused ? NOT_ALLOWED_KIND : UNKNOWN_ERROR_KIND
}

// A getter or proxy that throws yields the unknown kind, so its error cannot escape.
function errorKind(error: unknown): string {
  if (typeof error !== 'object' || error === null) return UNKNOWN_ERROR_KIND
  try {
    if (!Object.hasOwn(error, 'kind')) return UNKNOWN_ERROR_KIND
    const { kind } = error as { readonly kind: unknown }
    const usable = typeof kind === 'string' && IDENTIFIER.test(kind) && !RUNTIME_KINDS.has(kind)
    return usable ? kind : UNKNOWN_ERROR_KIND
  } catch {
    return UNKNOWN_ERROR_KIND
  }
}

// Reads each field once. A missing argument, or a getter or proxy that throws, yields an unknown
// report instead of an error that could carry text.
function readReport(report: unknown): StoredErrorReport {
  try {
    const { code, component } = report as { readonly code: unknown; readonly component: unknown }
    return Object.freeze({
      code: isErrorCode(code) ? code : UNKNOWN_REPORT_FIELD,
      component: isErrorComponent(component) ? component : UNKNOWN_REPORT_FIELD,
    })
  } catch {
    return UNKNOWN_REPORT
  }
}

function isErrorCode(value: unknown): value is ErrorCode {
  return typeof value === 'string' && KNOWN_CODES.has(value)
}

function isErrorComponent(value: unknown): value is ErrorComponent {
  return typeof value === 'string' && KNOWN_COMPONENTS.has(value)
}

function deliverProgress(event: EventWithPayload, handler: (progress: IndexProgress) => void): void {
  const progress = readProgress(event)
  if (progress === null) return reportError({ code: PROGRESS_REJECTED, component: INDEX_COMPONENT })
  runReported(() => handler(progress), PROGRESS_HANDLER_FAILED)
}

// Runs `action` and reports `code`, never the error's text, when it throws or returns a promise or
// another thenable that rejects. Only an object or a function can be a thenable; it is adopted the
// way `await` adopts it, inside a promise of this module's own, so a `then` getter or method that
// throws counts as a rejection and nothing escapes.
function runReported(action: () => unknown, code: ErrorCode): void {
  const report = (): void => reportError({ code, component: INDEX_COMPONENT })
  let result: unknown
  try {
    result = action()
  } catch {
    return report()
  }
  if ((typeof result !== 'object' && typeof result !== 'function') || result === null) return
  Promise.resolve()
    .then(() => result)
    .catch(report)
}

// The payload is a plain object with exactly the fields of `IndexProgress`, each an own data
// property read once: a known phase and counts that are whole, safe and not negative. As every
// field must be there, the key count rules out any other key. Anything else, a getter or proxy
// that throws among it, yields `null`. The result is a fresh frozen copy.
function readProgress(event: EventWithPayload): IndexProgress | null {
  try {
    const { payload } = event
    if (!isPlainObject(payload) || Reflect.ownKeys(payload).length !== PROGRESS_FIELD_COUNT) return null
    const phase = ownValue(payload, PHASE_FIELD)
    if (!isIndexPhase(phase)) return null
    const counts = {} as Record<CountField, number>
    for (const field of COUNT_FIELDS) {
      const count = ownValue(payload, field)
      if (!isCount(count)) return null
      // Adding zero turns a -0, which no backend count is, into 0.
      counts[field] = count + 0
    }
    // The copy's type must be exactly `IndexProgress`, so a field type changed in the generated
    // type, the phase made nullable or free text among them, fails the type check here.
    return Object.freeze(exactly<IndexProgress>()({ phase, ...counts }))
  } catch {
    return null
  }
}

/** The value of an own data property; `undefined` for a getter or a missing property. */
function ownValue(object: object, key: string): unknown {
  const descriptor = Reflect.getOwnPropertyDescriptor(object, key)
  return descriptor !== undefined && 'value' in descriptor ? descriptor.value : undefined
}

function isPlainObject(value: unknown): value is object {
  return typeof value === 'object' && value !== null && Object.getPrototypeOf(value) === Object.prototype
}

function isIndexPhase(value: unknown): value is IndexPhase {
  return KNOWN_PHASES.has(value)
}

function isCount(value: unknown): value is number {
  return Number.isSafeInteger(value) && (value as number) >= 0
}

/**
 * Takes a list that names every member of `Union` once and nothing else, and returns it as
 * written. A left-out or repeated member makes the argument `never` and a foreign one is not a
 * `Union`, so each fails the type check.
 */
function everyMember<Union extends string>() {
  return <const List extends readonly Union[]>(
    list: List & ([Union] extends [List[number]] ? (HasRepeat<List> extends true ? never : unknown) : never),
  ): List => list
}

/**
 * Takes a value whose type is exactly `Expected` and returns it. A type that differs in either
 * direction, a field that is wider, narrower or nullable among them, makes the argument `never`.
 */
function exactly<Expected>() {
  return <Actual>(value: Actual & (Equal<Actual, Expected> extends true ? unknown : never)): Actual => value
}

/** `true` when `A` and `B` are the same type; `T` and `T | null`, or `string` and a union of strings, are not. */
type Equal<A, B> = (<T>() => T extends A ? 1 : 2) extends <T>() => T extends B ? 1 : 2 ? true : false

/** `true` when a member of the tuple `List` appears more than once. */
type HasRepeat<List extends readonly unknown[]> = List extends readonly [infer Head, ...infer Rest]
  ? [Head] extends [Rest[number]]
    ? true
    : HasRepeat<Rest>
  : false
