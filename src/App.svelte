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
  } as const satisfies Record<RouteName, MessageKey>

  $effect(() => router.start())

  const title = $derived(t(ROUTE_TITLES[router.current.name]))
</script>

<main>
  <h1>{title}</h1>
</main>
