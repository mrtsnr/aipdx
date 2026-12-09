<script lang="ts">
  import { t, type MessageKey } from './lib/i18n/messages'
  import { router, type RouteName } from './lib/router.svelte'

  const ROUTE_TITLES = {
    days: 'route.days',
    projects: 'route.projects',
    session: 'route.session',
    search: 'route.search',
    usage: 'route.usage',
    settings: 'route.settings',
    notFound: 'route.notFound',
  } as const satisfies Record<Exclude<RouteName, 'smoke'>, MessageKey>

  // Same condition as the route, written out here: it has to be a constant in this module for
  // release builds to drop the page chunk together with the import.
  const loadSmokePage =
    import.meta.env.TAURI_ENV_DEBUG === 'true' || import.meta.env.DEV ? () => import('./routes/Smoke.svelte') : null

  $effect(() => router.start())

  const route = $derived(router.current)
</script>

<main>
  {#if route.name === 'smoke'}
    {#if loadSmokePage !== null}
      {#await loadSmokePage() then smoke}
        <smoke.default />
      {/await}
    {/if}
  {:else}
    <h1>{t(ROUTE_TITLES[route.name])}</h1>
  {/if}
</main>
