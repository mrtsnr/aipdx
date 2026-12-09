import { mount } from 'svelte'
import App from './App.svelte'
import { LOCALE } from './lib/i18n/messages'
import { markdownClient } from './lib/markdown/client'
import { startThemeSync } from './lib/theme/theme'
import './lib/theme/tokens.css'
import './lib/theme/base.css'

document.documentElement.lang = LOCALE
startThemeSync(document.documentElement)
// Load Shiki and the startup languages in the background before any transcript opens.
markdownClient().warmUp()

const app = mount(App, {
  target: document.getElementById('app')!,
})

export default app
