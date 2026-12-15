/**
 * A list of the history view loaded page by page with cursors. Tauri cannot cancel a command, so
 * every request carries the generation it was made in, and an answer from an earlier generation
 * changes nothing.
 */

import type { Cursor } from '../../gen/Cursor'
import type { Page } from '../../gen/Page'
import { appErrorKind, type AppErrorKind } from '../../i18n/error-text'
import { IDLE, LOADING, READY, failure, firstFailure, type LoadState } from './source'

const STALE_CURSOR = 'query.invalid_cursor' satisfies AppErrorKind

/** Asks for the page that starts at `cursor`; `null` asks for the first page. */
export type PageFetcher<Fetched> = (cursor: Cursor | null) => Promise<Fetched>

/**
 * A list loaded page by page. `load` is the state of the first page and `more` that of the next
 * one. A new first page replaces the items; a next page adds the items whose key is not in the
 * list yet. Only one next page is asked for at a time, none after the last page, none until the
 * first page is in, and none after a failure until the person asks to try again.
 */
export abstract class PagedList<Item, Fetched extends Page<Item> = Page<Item>> {
  /** The items in list order; a new array per change. */
  items = $state.raw<readonly Item[]>([])
  /** Where the next page starts; `null` before the first page and after the last. */
  cursor = $state.raw<Cursor | null>(null)
  /** Whether the last page is in. */
  done = $state(false)
  load = $state.raw<LoadState>(IDLE)
  more = $state.raw<LoadState>(IDLE)

  #generation = 0
  #fetch: PageFetcher<Fetched> | null = null
  #keys = new Set<unknown>()
  #pages = 0
  // The cursor the latest page taken in was asked with; `null` for the first page.
  #lastPageCursor: Cursor | null = null
  #restartedOnCursor = false
  #waiting = false

  /** How many pages were taken in since the latest first page. */
  protected get pages(): number {
    return this.#pages
  }

  /**
   * Whether the latest first page was refused while the index is still opening: `load` stays
   * loading, but no request is on its way.
   */
  protected get waiting(): boolean {
    return this.#waiting
  }

  /**
   * Asks for the next page unless the first page is not in, the last page is, or a next page is
   * on its way or has failed; `true` when it asked. The list calls it on its own as it nears its
   * end, so after a failed page it asks for nothing, however often it is called: only `retry()`,
   * `reload()` or a new choice ask again. When the backend refuses the cursor, the list loads
   * again from its first page, once until the next choice or reload; a second refusal is a
   * failure.
   */
  loadMore(): boolean {
    const fetch = this.#fetch
    if (fetch === null || this.load.kind !== 'ready' || this.done) return false
    if (this.more.kind === 'loading' || this.more.kind === 'error') return false
    this.#askNext(fetch)
    return true
  }

  /**
   * Tries a failed request again, when the person asks: a failed first page loads again as
   * `reload()` does, and a failed next page is asked for again with the same cursor, without
   * giving back a refusal of the cursor already spent. `true` when it asked; nothing to try again
   * gives `false`.
   */
  retry(): boolean {
    const fetch = this.#fetch
    if (fetch === null) return false
    if (this.load.kind === 'error') {
      this.begin(fetch, true)
      return true
    }
    if (this.more.kind !== 'error') return false
    this.#askNext(fetch)
    return true
  }

  /**
   * Loads the first page again and keeps the items until it comes, then shows that page alone:
   * the pages loaded after it are dropped. Answers to earlier requests are dropped too. Does
   * nothing while nothing is chosen. A first page refused while the index is still opening stays
   * loading, and the store never asks again on its own: the caller reloads when the status of the
   * index changes, or refreshes while indexing, so the list waits for good only while the index
   * never opens.
   */
  reload(): void {
    if (this.#fetch !== null) this.begin(this.#fetch, true)
  }

  /** Starts a new list from its first page; the items stay until it comes when `keepItems`. */
  protected begin(fetch: PageFetcher<Fetched>, keepItems: boolean): void {
    this.#restartedOnCursor = false
    this.#fetch = fetch
    this.#restart(fetch, keepItems)
  }

  /**
   * Asks for the last page again, as a next page, to add the items written after it: only once
   * the last page is in and nothing is on its way. The items stay, those already in the list are
   * left out, and the list goes on from there as from any next page. `true` when it asked.
   */
  protected resumeAfterLastPage(): boolean {
    const fetch = this.#fetch
    if (fetch === null || this.load.kind !== 'ready' || !this.done) return false
    this.cursor = this.#lastPageCursor
    this.done = false
    this.#askNext(fetch)
    return true
  }

  /** Forgets the list: nothing is chosen and no pending answer applies. */
  protected end(): void {
    this.#generation += 1
    this.#fetch = null
    this.#waiting = false
    this.#clear()
    this.load = IDLE
    this.more = IDLE
  }

  /** The key that tells two items apart. */
  protected abstract keyOf(item: Item): unknown

  /** Called after a page is taken in, with the items it added. */
  protected abstract accepted(fetched: Fetched, added: readonly Item[], first: boolean): void

  #askNext(fetch: PageFetcher<Fetched>): void {
    this.more = LOADING
    void this.#request(fetch, this.cursor, this.#generation, false)
  }

  #restart(fetch: PageFetcher<Fetched>, keepItems: boolean): void {
    this.#generation += 1
    if (!keepItems) this.#clear()
    this.#waiting = false
    this.load = LOADING
    this.more = IDLE
    void this.#request(fetch, null, this.#generation, true)
  }

  #clear(): void {
    this.items = []
    this.cursor = null
    this.done = false
    this.#keys = new Set()
    this.#pages = 0
    this.#lastPageCursor = null
  }

  async #request(fetch: PageFetcher<Fetched>, cursor: Cursor | null, generation: number, first: boolean) {
    let fetched: Fetched
    try {
      fetched = await fetch(cursor)
    } catch (error) {
      if (generation === this.#generation) this.#fail(fetch, appErrorKind(error), first)
      return
    }
    if (generation === this.#generation) this.#take(fetched, cursor, first)
  }

  #take(fetched: Fetched, cursor: Cursor | null, first: boolean): void {
    const keys = first ? new Set<unknown>() : this.#keys
    const added = fetched.items.filter((item) => {
      const key = this.keyOf(item)
      if (keys.has(key)) return false
      keys.add(key)
      return true
    })
    this.#keys = keys
    this.items = first ? added : [...this.items, ...added]
    this.cursor = fetched.next_cursor
    this.done = fetched.next_cursor === null
    this.#pages = first ? 1 : this.#pages + 1
    this.#lastPageCursor = cursor
    if (first) this.load = READY
    else this.more = READY
    this.accepted(fetched, added, first)
  }

  #fail(fetch: PageFetcher<Fetched>, kind: AppErrorKind, first: boolean): void {
    if (first) {
      this.load = firstFailure(kind)
      this.#waiting = this.load.kind === 'loading'
      return
    }
    if (kind === STALE_CURSOR && !this.#restartedOnCursor) {
      this.#restartedOnCursor = true
      this.#restart(fetch, true)
      return
    }
    this.more = failure(kind)
  }
}
