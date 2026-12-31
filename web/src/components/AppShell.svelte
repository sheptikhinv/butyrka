<script lang="ts">
  import type { Snippet } from 'svelte'
  import { AudioLines, LayoutDashboard, Library, Disc3, Users, Network, Menu, CircleUserRound, ChevronDown, ListChecks, Inbox, LogOut } from 'lucide-svelte'
  import { app, pages, canVisit, active, phase, showJobs, libraryName, logout, refreshJobs } from '../lib/state.svelte'
  import { message } from '../lib/api'
  import { timestamp } from '../lib/format'
  import PreviewPlayer from './PreviewPlayer.svelte'
  import JobsDrawer from './JobsDrawer.svelte'
  import Dialog from './Dialog.svelte'
  let { children }: { children: Snippet } = $props()
  const icons = [LayoutDashboard, Library, Disc3, Users, Network, Inbox]
  const current = $derived(app.path.split('/')[1])
  const jobs = $derived(app.jobs.filter(active).sort((a,b) => Date.parse(a.started_at) - Date.parse(b.started_at)))
  const queued = $derived(Object.keys(app.queued))
  let drawer = $state(false)
  let account = $state(false)
  let error = $state('')
  let signingOut = $state(false)
  async function signOut() {
    if (signingOut) return
    signingOut = true
    try { await logout() }
    catch (e) { error = message(e) }
    finally { signingOut = false }
  }
  let dock = $state(0)
  $effect(() => {
    document.documentElement.style.setProperty('--dock', dock+'px')
    return () => document.documentElement.style.removeProperty('--dock')
  })
</script>

{#snippet navigation()}
  <nav aria-label="Administration">
    {#each pages as page, index}
      {#if canVisit(page)}
      {const Icon = $derived(icons[index])}
      <a href={'/'+page} aria-current={page === current ? 'page' : undefined} aria-label={page}
        onclick={() => drawer = false}><Icon size={20}/><span>{page}</span></a>
      {/if}
    {/each}
  </nav>
{/snippet}
<a class="skip" href="#content">Skip to content</a>
<aside>
  <div class="identity">
    <div class="brand"><AudioLines size={30}/>Butyrka</div>
    <p>{app.server?.server_name}</p>
  </div>
  <button class="icon rail" aria-label="Expand navigation" onclick={() => drawer = true}><Menu/></button>
  {@render navigation()}
  <small class="version data">v{app.server?.version}</small>
</aside>
{#if drawer}
  <Dialog title="Butyrka" drawer close={() => drawer = false}>
    <p class="mb-4">{app.server?.server_name}</p>
    {@render navigation()}
  </Dialog>
{/if}
<div class="body">
  <header class="between">
    <div class="row">
      <button class="icon mobile" aria-label="Open navigation" onclick={() => drawer = true}><Menu/></button>
      <h1 tabindex="-1" class="capitalize">{current}</h1>
    </div>
    <button class="ghost" aria-label="Account menu" onclick={() => account = true}>
      <CircleUserRound size={20}/><span class="username truncate max-w-48">{app.user?.username}</span><ChevronDown size={16}/>
    </button>
  </header>
  <main id="content" tabindex="-1">{@render children()}</main>
</div>
{#if account}
  <Dialog title={app.user!.username} close={() => account = false}>
    <div class="stack">
      <p>{app.user?.role === 'admin' ? 'Administrator' : 'Curator'} · {app.server?.server_name}</p>
      {#if error}<p class="error" role="alert">{error}</p>{/if}
      <button onclick={signOut} disabled={signingOut}><LogOut size={18}/>Sign out</button>
    </div>
  </Dialog>
{/if}
<div class="dock" bind:clientHeight={dock}>
  <div class="bar">
    <span class="server truncate">{app.server?.server_name}</span>
    {#if app.stale}
      <button class="ghost text-error" onclick={refreshJobs}>Offline · Retry</button>
      <small>Last refresh {timestamp(app.refreshed)}</small>
    {:else}
      <span class={["status", { "text-ok": !!app.refreshed }]}>{app.refreshed ? 'Connected' : 'Connecting'}</span>
      {#if jobs.length || queued.length}
        <span class="progress truncate">{jobs.length ? phase(jobs[0]) + ' · ' + libraryName(jobs[0].library_id) + ' · ' + jobs[0].files_discovered + ' files' : 'Queued · ' + libraryName(queued[0])}
          {jobs.length + queued.length > 1 ? '+' + (jobs.length + queued.length - 1) : ''}</span>
      {/if}
    {/if}
    {#if app.user?.role === 'admin'}<button class="ghost ml-auto" onclick={() => showJobs()}><ListChecks size={18}/>View jobs</button>{/if}
  </div>
  <PreviewPlayer/>
</div>
<div class="sr-only" aria-live="polite">{app.announcement}</div>
{#if app.jobsOpen && app.user?.role === 'admin'}<JobsDrawer/>{/if}

<style>
  .skip { position:fixed; z-index:10; left:12px; top:-100px; background:var(--surface-panel); padding:12px }
  .skip:focus { top:12px }
  aside { position:fixed; inset:0 auto 0 0; width:var(--rail); padding:28px 16px; background:var(--surface-panel); border-right:1px solid var(--border); z-index:3; display:flex; flex-direction:column; gap:32px }
  .identity { padding:0 12px }
  .identity p { margin-top:8px }
  nav { display:grid; gap:4px }
  nav a { display:flex; align-items:center; gap:12px; padding:12px; color:var(--ink-muted); text-transform:capitalize; min-height:48px; font-weight:700; border-radius:var(--radius-control) }
  nav a:hover { background:var(--surface-raised); text-decoration:none }
  nav a[aria-current] { color:var(--accent); background:var(--surface-selected); box-shadow:inset 3px 0 var(--accent) }
  .version { margin-top:auto; padding-left:12px }
  .body { margin-left:var(--rail); padding:0 var(--gutter) calc(var(--dock,60px) + 32px); max-width:calc(1440px + 2 * var(--gutter)) }
  header { min-height:96px; border-bottom:1px solid var(--border); margin-bottom:32px }
  .dock { position:fixed; inset:auto 0 0 var(--rail); background:var(--surface-panel); border-top:1px solid var(--border); padding-bottom:env(safe-area-inset-bottom); z-index:2 }
  .bar { min-height:48px; display:flex; align-items:center; gap:16px; padding:0 var(--gutter); font-size:.875rem }
  .bar button { flex:none }
  .server { max-width:25% }
  .progress { color:var(--accent) }
  .mobile,.rail { display:none }
  @media(min-width:768px) and (max-width:1199px) {
    .identity,.version { display:none }
    aside { padding:24px 12px }
    aside a { position:relative; justify-content:center }
    aside a span { position:absolute; left:100%; padding:8px 12px; background:var(--surface-raised); display:none }
    aside a:is(:hover,:focus) span { display:block }
    .rail { display:flex }
  }
  @media(max-width:767px) {
    aside,.username { display:none }
    .server { max-width:32%; flex:1 }
    .mobile { display:flex }
    header { min-height:72px; margin-bottom:24px }
    h1 { font-size:1.55rem }
    .bar { gap:6px; flex-wrap:wrap }
    .progress { order:3; flex-basis:100%; padding-bottom:8px }
  }
</style>
