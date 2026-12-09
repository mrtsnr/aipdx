<script lang="ts">
  /*
   * Debug smoke page (`#/__smoke`). It measures the built app in the real engine and prints a
   * PASS/FAIL table. Every row also carries `data-check`, `data-status` and `data-facts`, and the
   * section carries the run state and counts, so a headless run can read the same results.
   */
  import { VList, type VListHandle } from 'virtua/svelte'
  import { createTranslator, LOCALE, smokeEn, type SmokeMessageKey } from '../lib/i18n/messages'
  import { allPassed, summarize, type CheckResult, type CheckStatus, type Facts } from '../lib/smoke/checks'
  import { windowOpenFromClick } from '../lib/smoke/page-probes'
  import { LIST_ROW_COUNT, mergeRows, notRunRows, runSmokeChecks } from '../lib/smoke/run'
  import { chordLabel, matchShortcut, SHORTCUTS } from '../lib/smoke/shortcuts'

  type KeyOutcome = 'waiting' | 'received' | 'conflict'

  /** Time a built-in key action gets to change the address or zoom despite `preventDefault`. */
  const KEY_SETTLE_MS = 300
  const FACT_SEPARATOR = ' '

  const { t } = createTranslator(smokeEn, LOCALE)

  const STATUS_TEXT = {
    pass: 'smoke.status.pass',
    fail: 'smoke.status.fail',
    info: 'smoke.status.info',
    unavailable: 'smoke.status.unavailable',
    notRun: 'smoke.status.notRun',
  } as const satisfies Record<CheckStatus, SmokeMessageKey>

  const KEY_TEXT = {
    waiting: 'smoke.shortcut.waiting',
    received: 'smoke.shortcut.received',
    conflict: 'smoke.shortcut.conflict',
  } as const satisfies Record<KeyOutcome, SmokeMessageKey>

  const rows = Array.from({ length: LIST_ROW_COUNT }, (_, index) => index)

  let stepRows: readonly CheckResult[] = $state.raw(notRunRows())
  let manualRows: readonly CheckResult[] = $state.raw([])
  let stepsDone = $state(false)
  let keys: ReadonlyMap<string, KeyOutcome> = $state.raw(new Map())
  let scratch: HTMLElement
  let list: VListHandle

  const results = $derived(mergeRows(stepRows, manualRows))
  const summary = $derived(summarize(results))
  const verdict = $derived(allPassed(summary) ? 'clean' : 'incomplete')
  // `waiting`: every step has answered, a row that needs a click has not.
  const runState = $derived(!stepsDone ? 'running' : summary.notRun > 0 ? 'waiting' : 'done')
  const done = $derived(runState !== 'running')

  $effect(() => {
    void runSmokeChecks({ scratch, scroll: (offset) => list.scrollTo(offset) }, (next) => {
      stepRows = next
    }).then(() => {
      stepsDone = true
    })
  })

  function onOpenWindow(event: MouseEvent): void {
    const row = windowOpenFromClick(event)
    if (row !== null) manualRows = [...manualRows.filter((kept) => kept.id !== row.id), row]
  }

  function label(id: string): string {
    const key = `smoke.check.${id}`
    return Object.hasOwn(smokeEn, key) ? t(key as SmokeMessageKey) : id
  }

  function formatFacts(facts: Facts): string {
    return Object.entries(facts)
      .map(([name, value]) => `${name}=${value}`)
      .join(FACT_SEPARATOR)
  }

  function onKey(event: KeyboardEvent): void {
    const shortcut = matchShortcut(event)
    if (shortcut === null) return
    event.preventDefault()
    event.stopPropagation()
    const address = location.href
    const zoom = window.devicePixelRatio
    setTimeout(() => {
      const acted = location.href !== address || window.devicePixelRatio !== zoom
      keys = new Map(keys).set(shortcut.id, acted ? 'conflict' : 'received')
    }, KEY_SETTLE_MS)
  }
</script>

<svelte:window onkeydowncapture={onKey} />

<section
  class="smoke"
  data-smoke-state={runState}
  data-pass={summary.pass}
  data-fail={summary.fail}
  data-unavailable={summary.unavailable}
  data-info={summary.info}
  data-not-run={summary.notRun}
  data-expected={summary.expected}
  data-verdict={verdict}
>
  <h1>{t('smoke.title')}</h1>
  <p aria-live="polite">
    {done ? t('smoke.summary', { ...summary }) : t('smoke.running')}
    {#if done}
      <strong>{t(verdict === 'clean' ? 'smoke.verdict.clean' : 'smoke.verdict.incomplete')}</strong>
    {/if}
  </p>

  <h2>{t('smoke.manual.title')}</h2>
  <p>{t('smoke.manual.hint')}</p>
  <button type="button" data-smoke-action="window-open" onclick={onOpenWindow}>{t('smoke.manual.windowOpen')}</button>

  <table>
    <thead>
      <tr>
        <th scope="col">{t('smoke.column.check')}</th>
        <th scope="col">{t('smoke.column.status')}</th>
        <th scope="col">{t('smoke.column.facts')}</th>
      </tr>
    </thead>
    <tbody>
      {#each results as result (result.id)}
        <tr data-check={result.id} data-status={result.status} data-facts={JSON.stringify(result.facts)}>
          <td>{label(result.id)}</td>
          <td class="status {result.status}">{t(STATUS_TEXT[result.status])}</td>
          <td><code>{formatFacts(result.facts)}</code></td>
        </tr>
      {/each}
    </tbody>
  </table>

  <h2>{t('smoke.shortcuts.title')}</h2>
  <p>{t('smoke.shortcuts.hint')}</p>
  <table>
    <thead>
      <tr>
        <th scope="col">{t('smoke.column.shortcut')}</th>
        <th scope="col">{t('smoke.column.observed')}</th>
      </tr>
    </thead>
    <tbody>
      {#each SHORTCUTS as shortcut (shortcut.id)}
        {@const outcome = keys.get(shortcut.id) ?? 'waiting'}
        <tr data-shortcut={shortcut.id} data-observed={outcome}>
          <td><kbd>{chordLabel(shortcut)}</kbd></td>
          <td>{t(KEY_TEXT[outcome])}</td>
        </tr>
      {/each}
    </tbody>
  </table>

  <h2>{t('smoke.list.title')}</h2>
  <VList bind:this={list} data={rows} getKey={(row) => row} class="list">
    {#snippet children(row)}
      <div class="row">{row}</div>
    {/snippet}
  </VList>

  <div class="scratch" bind:this={scratch} aria-hidden="true"></div>
</section>

<style>
  .smoke {
    padding: 1rem;
  }

  table {
    border-collapse: collapse;
    margin-block-end: 1.5rem;
  }

  th,
  td {
    border: 1px solid var(--color-border);
    padding: 0.25rem 0.5rem;
    text-align: start;
    vertical-align: top;
  }

  code {
    font-family: var(--font-mono);
    overflow-wrap: anywhere;
  }

  .status {
    font-weight: bold;
  }

  .fail,
  .notRun {
    color: var(--color-danger);
  }

  .smoke :global(.list) {
    height: 12rem;
    border: 1px solid var(--color-border);
  }

  .row {
    font-family: var(--font-mono);
    padding-inline: 0.5rem;
  }

  .scratch {
    position: absolute;
    inline-size: 40rem;
    inset-inline-start: -100rem;
  }
</style>
