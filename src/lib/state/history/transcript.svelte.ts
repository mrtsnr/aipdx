/**
 * The open transcript of the history view: its header and its messages, oldest first, loaded page
 * by page, with the lines hidden by default told apart. Nothing runs on its own; a component
 * calls `open()` to start, and `reloadIfOpenedDuring()` when indexing settles.
 */

import type { Cursor } from '../../gen/Cursor'
import type { MessageView } from '../../gen/MessageView'
import type { Page } from '../../gen/Page'
import type { SessionHeader } from '../../gen/SessionHeader'
import { hiddenReason, type HiddenReason } from './hidden'
import { PagedList } from './paged.svelte'
import { IPC_HISTORY, type HistorySource } from './source'

/** Most messages on a page. */
export const MESSAGE_PAGE_LIMIT = 200

/** Pages in a row without a shown line after which loading on its own stops. */
export const MAX_AUTO_PAGES_WITHOUT_VISIBLE = 5

/** A message and why it is hidden by default; `hidden` is `null` for a shown line. */
export interface TranscriptLine {
  readonly message: MessageView
  readonly hidden: HiddenReason | null
}

/** Who asks for the next page: the list as it nears its end, or the person. */
export type LoadOrigin = 'auto' | 'user'

type TranscriptPage = Page<TranscriptLine> & { readonly header: SessionHeader }

export class TranscriptStore extends PagedList<TranscriptLine, TranscriptPage> {
  /** The id of the open session; `null` when none is open. */
  sessionId = $state<string | null>(null)
  /**
   * The header of the first page; `null` until it comes. Later pages do not change it, except
   * the first page that comes after `reloadIfOpenedDuring()` asked for a newer header.
   */
  header = $state.raw<SessionHeader | null>(null)
  /** Whether hidden lines are shown. Off at first; opening another session keeps it. */
  showHidden = $state(false)
  /**
   * Pages in a row, up to the last one, that added no line shown under the switch as it was when
   * each came. Turning the switch on, asking for a page in person and bringing the transcript up
   * to date after its last page set it back to 0.
   */
  emptyPagesInRow = $state(0)
  /**
   * The keys of the blocks shown open, a new set per change. The caller makes each key, the same
   * for a block whatever page brings it; opening or closing a transcript empties the set.
   */
  expanded = $state.raw<ReadonlySet<string>>(new Set())
  /** The lines to show: every line while `showHidden`, else the lines not hidden. */
  readonly visible = $derived(this.showHidden ? this.items : this.items.filter((line) => line.hidden === null))
  /** How many loaded lines are hidden by default, whether or not they are shown. */
  readonly hiddenCount = $derived(this.items.filter((line) => line.hidden !== null).length)
  /** Whether loading on its own has stopped: too many pages in a row showed nothing. */
  readonly autoPaused = $derived(!this.done && this.emptyPagesInRow >= MAX_AUTO_PAGES_WITHOUT_VISIBLE)

  readonly #source: HistorySource
  // The settle count of the index status when the transcript was opened or last refreshed.
  #settleCount = 0
  #headerDue = false

  constructor(source: HistorySource = IPC_HISTORY) {
    super()
    this.#source = source
  }

  /**
   * Opens the main conversation of session `id` from its first page. `settleCount` is the settle
   * count of the index status at this moment; with none, the transcript counts as opened before
   * any settle.
   */
  open(id: string, settleCount = 0): void {
    this.sessionId = id
    this.header = null
    this.emptyPagesInRow = 0
    this.expanded = new Set()
    this.#settleCount = settleCount
    this.#headerDue = false
    this.begin((cursor) => this.#readPage(id, cursor), false)
  }

  /** Closes the transcript; no pending answer applies after it. */
  clear(): void {
    this.sessionId = null
    this.header = null
    this.emptyPagesInRow = 0
    this.expanded = new Set()
    this.#headerDue = false
    this.end()
  }

  /**
   * Brings the open transcript up to date when indexing settles, given the new settle count of
   * the index status. It acts once per settle, and only on a transcript opened before it, that
   * is while that indexing went on. No loaded line is dropped and the lines keep their order:
   * once the last page is in, that page is asked for again and the lines written since are added
   * at the end; before it, nothing is asked, as the lines further on come as the list nears its
   * end. Either way the header is taken from the next page that comes. A first page that failed
   * or is still loading loads again. `true` when it asked.
   */
  reloadIfOpenedDuring(settleCount: number): boolean {
    if (this.sessionId === null || settleCount <= this.#settleCount) return false
    this.#settleCount = settleCount
    this.#headerDue = true
    if (this.load.kind !== 'ready') {
      this.reload()
      return true
    }
    if (!this.resumeAfterLastPage()) return false
    this.emptyPagesInRow = 0
    return true
  }

  /**
   * Asks for the next page, as `PagedList.loadMore` does. Asked by the list on its own (`auto`),
   * it does nothing while `autoPaused`; asked in person (`user`), it also starts the count of
   * pages without a shown line again.
   */
  override loadMore(origin: LoadOrigin = 'user'): boolean {
    if (origin === 'auto' && this.autoPaused) return false
    const asked = super.loadMore()
    if (asked && origin === 'user') this.emptyPagesInRow = 0
    return asked
  }

  /** Opens the block with `key` when it is shown closed, and closes it when shown open. */
  toggleBlock(key: string): void {
    const next = new Set(this.expanded)
    if (!next.delete(key)) next.add(key)
    this.expanded = next
  }

  /** Shows or hides the hidden lines from the loaded messages, with no new request. */
  setShowHidden(on: boolean): void {
    this.showHidden = on
    if (on) this.emptyPagesInRow = 0
  }

  protected keyOf(line: TranscriptLine): number {
    return line.message.id
  }

  protected accepted(fetched: TranscriptPage, added: readonly TranscriptLine[], first: boolean): void {
    if (first || this.#headerDue) {
      this.header = fetched.header
      this.#headerDue = false
    }
    const shows = added.some((line) => this.showHidden || line.hidden === null)
    this.emptyPagesInRow = shows ? 0 : (first ? 0 : this.emptyPagesInRow) + 1
  }

  async #readPage(id: string, cursor: Cursor | null): Promise<TranscriptPage> {
    const view = await this.#source.getSession({ id, agent_id: null, cursor, limit: MESSAGE_PAGE_LIMIT })
    const items = view.page.items.map((message) => Object.freeze({ message, hidden: hiddenReason(message) }))
    return { header: view.header, items, next_cursor: view.page.next_cursor }
  }
}
