/**
 * The session list of the history view: the sessions of the chosen scope, newest first, loaded
 * page by page. Nothing runs on its own; a component calls `select()` to start.
 */

import type { Cursor } from '../../gen/Cursor'
import type { SessionListRequest } from '../../gen/SessionListRequest'
import type { SessionSummary } from '../../gen/SessionSummary'
import { PagedList } from './paged.svelte'
import { IPC_HISTORY, type HistorySource } from './source'
import type { ListScope } from './tree'

/** Most sessions on a page. */
export const SESSION_PAGE_LIMIT = 100

const EVERY_SESSION: ListScope = Object.freeze({ kind: 'all' })
// The guarded update while indexing reloads only a list of at most this many pages.
const MAX_PAGES_FOR_REFRESH = 1

export class SessionListStore extends PagedList<SessionSummary> {
  /** The scope of the list; every session until `select()` chooses another. */
  scope = $state.raw<ListScope>(EVERY_SESSION)
  /** The id of the chosen session; kept while the list loads again or grows, even when not in it. */
  selectedId = $state<string | null>(null)

  readonly #source: HistorySource

  constructor(source: HistorySource = IPC_HISTORY) {
    super()
    this.#source = source
  }

  /** Lists the sessions of `scope` from the first page, and forgets the chosen session. */
  select(scope: ListScope): void {
    this.scope = scope
    this.selectedId = null
    this.begin((cursor) => this.#source.listSessions(requestFor(scope, cursor)), false)
  }

  setSelected(id: string | null): void {
    this.selectedId = id
  }

  /**
   * Loads the first page again only when the list holds at most that page and nothing is on its
   * way: the first page is in, failed, or waits for the index to open; `true` when it did. For
   * updates while indexing, so a list scrolled further stays put and a failed one tries again,
   * as the project tree does.
   */
  refresh(): boolean {
    const settled = this.load.kind === 'ready' || this.load.kind === 'error' || this.waiting
    if (!settled || this.more.kind === 'loading' || this.pages > MAX_PAGES_FOR_REFRESH) return false
    this.reload()
    return true
  }

  protected keyOf(session: SessionSummary): string {
    return session.id
  }

  protected accepted(): void {}
}

function requestFor(scope: ListScope, cursor: Cursor | null): SessionListRequest {
  const limit = SESSION_PAGE_LIMIT
  if (scope.kind === 'all') return { project_id: null, root_id: null, cursor, limit }
  if (scope.kind === 'root') return { project_id: null, root_id: scope.rootId, cursor, limit }
  return { project_id: scope.projectId, root_id: scope.rootId, cursor, limit }
}
