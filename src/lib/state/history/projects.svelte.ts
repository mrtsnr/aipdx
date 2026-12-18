/**
 * The project tree of the history view: the rows of the project list, the tree built from them
 * and the chosen node. Nothing runs on its own; a component calls `reload()` to load the rows.
 */

import type { ProjectSummary } from '../../gen/ProjectSummary'
import { appErrorKind } from '../../i18n/error-text'
import { IDLE, IPC_HISTORY, LOADING, READY, firstFailure, type HistorySource, type LoadState } from './source'
import { ALL_KEY, buildTree, findNode, type ListScope } from './tree'

export class ProjectTreeStore {
  /** The rows of every root, as the latest answer gave them. */
  rows = $state.raw<readonly ProjectSummary[]>([])
  readonly nodes = $derived(buildTree(this.rows))
  /** The state of the latest load; the rows stay while a new one is on its way or after it fails. */
  load = $state.raw<LoadState>(IDLE)
  /**
   * The key of the chosen node; the node of every session at first. A load whose rows no longer
   * give that node keeps the key, so it can name no node; the scope chosen with it stays the
   * caller's until it chooses again.
   */
  selectedKey = $state<string>(ALL_KEY)

  readonly #source: HistorySource
  #generation = 0
  // Whether the latest load was refused while the index is still opening; none is on its way.
  #waiting = false

  constructor(source: HistorySource = IPC_HISTORY) {
    this.#source = source
  }

  /**
   * Loads the rows of every root. An answer to an earlier call is dropped. While the index is
   * still opening, the load stays loading until the next call.
   */
  reload(): void {
    this.#generation += 1
    this.#waiting = false
    this.load = LOADING
    void this.#read(this.#generation)
  }

  /**
   * Loads the rows again unless a load is on its way; `true` when it did. For updates while
   * indexing. A load refused while the index is still opening is not on its way, so it is asked
   * again.
   */
  refresh(): boolean {
    if (this.load.kind === 'loading' && !this.#waiting) return false
    this.reload()
    return true
  }

  /**
   * Chooses the node with `key` and gives the sessions it lists; `null`, with the choice kept,
   * when no node has the key or the node lists no sessions of its own.
   */
  select(key: string): ListScope | null {
    const scope = findNode(this.nodes, key)?.scope ?? null
    if (scope !== null) this.selectedKey = key
    return scope
  }

  async #read(generation: number): Promise<void> {
    try {
      const rows = await this.#source.listProjects({ root_id: null })
      if (generation !== this.#generation) return
      this.rows = rows
      this.load = READY
    } catch (error) {
      if (generation !== this.#generation) return
      this.load = firstFailure(appErrorKind(error))
      this.#waiting = this.load.kind === 'loading'
    }
  }
}
