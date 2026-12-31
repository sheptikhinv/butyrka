<script lang="ts">
  import { onMount } from 'svelte'
  import { AudioLines } from 'lucide-svelte'
  import { app, boot, follow, back, expire, refreshJobs } from './lib/state.svelte'
  import SetupView from './views/SetupView.svelte'
  import LoginView from './views/LoginView.svelte'
  import DashboardView from './views/DashboardView.svelte'
  import LibrariesView from './views/LibrariesView.svelte'
  import CatalogView from './views/CatalogView.svelte'
  import AccountsView from './views/AccountsView.svelte'
  import FederationView from './views/FederationView.svelte'
  import InboxView from './views/InboxView.svelte'
  import ImportReviewView from './views/ImportReviewView.svelte'
  import AppShell from './components/AppShell.svelte'
  onMount(() => {
    history.scrollRestoration = 'manual'
    const expired = () => expire()
    window.addEventListener('sessionexpired', expired)
    void boot()
    return () => window.removeEventListener('sessionexpired', expired)
  })
</script>

<svelte:window onclick={follow} onpopstate={back} onfocus={refreshJobs}
  onbeforeunload={e => { if (app.dirty) e.preventDefault() }}/>
{#if app.loading || app.problem || app.path === '/setup' || !app.user || app.user.role === 'listener'}
  <main class="auth">
    <div class="brand"><AudioLines size={32}/>Butyrka</div>
    {#if app.loading}<p role="status">Connecting to server…</p>
    {:else if app.problem}
      <div class="stack"><p class="error" role="alert">{app.problem}</p><button onclick={boot}>Retry</button></div>
    {:else if app.path === '/setup'}<SetupView/>
    {:else}<LoginView/>{/if}
  </main>
{:else}
  <AppShell>
    {#key app.path + app.query}
      {#if app.path === '/inbox'}<InboxView/>
      {:else if app.path.startsWith('/inbox/')}<ImportReviewView id={app.path.split('/')[2]}/>
      {:else if app.path === '/dashboard'}<DashboardView/>
      {:else if app.path === '/libraries'}<LibrariesView/>
      {:else if app.path === '/accounts'}<AccountsView/>
      {:else if app.path === '/federation'}<FederationView/>
      {:else}<CatalogView/>{/if}
    {/key}
  </AppShell>
{/if}

<style>
  .auth { width:min(440px,100% - 32px); margin:auto; padding:clamp(32px,12vh,128px) 0 48px }
  .brand { margin-bottom:32px; border-bottom:1px solid var(--border); padding-bottom:24px }
</style>
