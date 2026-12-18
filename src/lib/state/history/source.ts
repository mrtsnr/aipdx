/**
 * What the history stores share: the state of a request and where they read. A failed request
 * keeps the kind of its error only, never its text.
 */

import type { Page } from '../../gen/Page'
import type { ProjectListRequest } from '../../gen/ProjectListRequest'
import type { ProjectSummary } from '../../gen/ProjectSummary'
import type { SessionListRequest } from '../../gen/SessionListRequest'
import type { SessionRequest } from '../../gen/SessionRequest'
import type { SessionSummary } from '../../gen/SessionSummary'
import type { SessionView } from '../../gen/SessionView'
import type { AppErrorKind } from '../../i18n/error-text'
import { getSession, listProjects, listSessions } from '../../ipc'

/** Where a request stands. A failure keeps its kind only, never the text of the error. */
export type LoadState =
  | { readonly kind: 'idle' }
  | { readonly kind: 'loading' }
  | { readonly kind: 'ready' }
  | { readonly kind: 'error'; readonly error: AppErrorKind }

export const IDLE: LoadState = Object.freeze({ kind: 'idle' })
export const LOADING: LoadState = Object.freeze({ kind: 'loading' })
export const READY: LoadState = Object.freeze({ kind: 'ready' })

/** Where the history stores read; the IPC module by default. */
export interface HistorySource {
  readonly listProjects: (request: ProjectListRequest) => Promise<ProjectSummary[]>
  readonly listSessions: (request: SessionListRequest) => Promise<Page<SessionSummary>>
  readonly getSession: (request: SessionRequest) => Promise<SessionView>
}

export const IPC_HISTORY: HistorySource = { listProjects, listSessions, getSession }

/** The kind of a first request made while the index is still opening: a wait, not a failure. */
const STILL_OPENING = 'index.unavailable' satisfies AppErrorKind

/** The state of a failed request. */
export function failure(kind: AppErrorKind): LoadState {
  return Object.freeze({ kind: 'error', error: kind })
}

/** The state a failed first request leaves: still loading while the index opens, else the failure. */
export function firstFailure(kind: AppErrorKind): LoadState {
  return kind === STILL_OPENING ? LOADING : failure(kind)
}
