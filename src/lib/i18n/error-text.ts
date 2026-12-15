/**
 * The kind of a failed call and its reason in plain words. A reason is a fixed text chosen by the
 * kind alone, never the text of the error, and starts in lower case because it fills the
 * `{reason}` placeholder of a longer message.
 */

import type { ErrorKind } from '../gen/ErrorKind'
import { COMMAND_NOT_FOUND_KIND, IpcError, NOT_ALLOWED_KIND, UNKNOWN_ERROR_KIND } from '../ipc'
import { t, type MessageKey } from './messages'

/** Every kind a failed call can have: a backend kind, or one the IPC module gives itself. */
export type AppErrorKind =
  | ErrorKind
  | typeof COMMAND_NOT_FOUND_KIND
  | typeof NOT_ALLOWED_KIND
  | typeof UNKNOWN_ERROR_KIND

// One entry per kind: a kind left out, repeated or not an `AppErrorKind` fails the type check.
const REASON_KEYS = {
  'index.unavailable': 'error.kind.index_unavailable',
  'index.missing': 'error.kind.index_missing',
  'index.not_ready': 'error.kind.index_not_ready',
  'index.newer_schema': 'error.kind.index_newer_schema',
  'index.unusable': 'error.kind.index_unusable',
  'index.busy': 'error.kind.index_busy',
  'index.corrupt': 'error.kind.index_corrupt',
  'index.failed': 'error.kind.index_failed',
  'index.setup_failed': 'error.kind.index_setup_failed',
  'index.crashed': 'error.kind.index_crashed',
  'query.invalid_cursor': 'error.kind.query_invalid_cursor',
  'query.invalid_argument': 'error.kind.query_invalid_argument',
  'query.not_found': 'error.kind.query_not_found',
  internal: 'error.kind.internal',
  'ipc.command_not_found': 'error.kind.ipc_command_not_found',
  'ipc.not_allowed': 'error.kind.ipc_not_allowed',
  unknown: 'error.kind.unknown',
} as const satisfies Record<AppErrorKind, MessageKey>

// Maps keyed by the kind, so a lookup never reaches `Object.prototype` and only hands back a
// listed value, never the one it was given.
const KINDS = Object.keys(REASON_KEYS) as AppErrorKind[]
const KNOWN_KINDS: ReadonlyMap<unknown, AppErrorKind> = new Map(KINDS.map((kind) => [kind, kind]))
const REASONS: ReadonlyMap<unknown, MessageKey> = new Map(KINDS.map((kind) => [kind, REASON_KEYS[kind]]))

/**
 * The kind of an error a call of the IPC module rejected with: the kind an `IpcError` carries
 * when it is a known one, `unknown` for any other value. The kind is read once; a getter or
 * proxy that throws yields `unknown`, so its error cannot escape.
 */
export function appErrorKind(error: unknown): AppErrorKind {
  try {
    if (!(error instanceof IpcError)) return UNKNOWN_ERROR_KIND
    const { kind } = error as { readonly kind: unknown }
    return KNOWN_KINDS.get(kind) ?? UNKNOWN_ERROR_KIND
  } catch {
    return UNKNOWN_ERROR_KIND
  }
}

/** The reason for `kind` in plain words; a value that is not a kind gets the `unknown` reason. */
export function errorReason(kind: AppErrorKind): string {
  return t(REASONS.get(kind) ?? REASON_KEYS[UNKNOWN_ERROR_KIND])
}
