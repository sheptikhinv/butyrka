<script lang="ts">
  import { onMount } from 'svelte'
  import { ArrowDownLeft, Plus } from 'lucide-svelte'
  import { api, message, type FederationStatus, type InvitationRow, type PeerDetails } from '../lib/api'
  import { activeGrants, ownedLibraries } from '../lib/federation'
  import { timestamp } from '../lib/format'
  import { app, loadLibraries } from '../lib/state.svelte'
  import CopyButton from '../components/CopyButton.svelte'
  import InvitationDialog from '../components/InvitationDialog.svelte'
  import PeerCard from '../components/PeerCard.svelte'
  import PeerGrants from '../components/PeerGrants.svelte'
  import FederationCache from '../components/FederationCache.svelte'

  const tabs = ['Peers', 'Grants', 'Cache']
  const tab = $derived(tabs.find(t => t.toLowerCase() === new URLSearchParams(app.query).get('tab')) ?? 'Peers')
  let status = $state<FederationStatus>()
  let peers = $state<PeerDetails[]>([])
  let invitations = $state<InvitationRow[]>([])
  let dialog = $state<'create' | 'accept'>()
  let cancelling = $state('')
  let error = $state('')
  let notice = $state('')
  let now = $state(Date.now())
  const active = $derived(peers.filter(p => p.peer.status === 'active'))
  const owned = $derived(ownedLibraries(app.libraries, status?.instance_id ?? ''))
  const pending = $derived(invitations.filter(i => i.status === 'pending' && i.expires_at * 1000 > now))
  let revision = 0

  async function refresh() {
    const current = ++revision
    error = ''
    try {
      const [identity, connections, offers] = await Promise.all([
        api.getFederationStatus(), api.listPeers(), tab === 'Peers' ? api.listInvitations() : undefined
      ])
      if (current !== revision) return
      await loadLibraries(connections.peers)
      if (current !== revision) return
      status = identity
      peers = connections.peers.map(activeGrants)
      invitations = offers?.invitations ?? []
    } catch (e) { if (current === revision) error = message(e) }
  }
  onMount(() => {
    void refresh()
    const clock = setInterval(() => now = Date.now(), 1000)
    const poll = setInterval(() => { if (!document.hidden && !dialog) void refresh() }, 30000)
    return () => { revision++; clearInterval(clock); clearInterval(poll) }
  })
  async function cancel(id: string) {
    if (cancelling) return
    cancelling = id
    notice = ''
    try {
      await api.cancelInvitation(id)
      invitations = invitations.filter(i => i.invite_id !== id)
      await refresh()
    } catch (e) { notice = message(e) }
    finally { cancelling = '' }
  }
</script>

<svelte:window onfocus={() => { if (!dialog) void refresh() }}/>
<div class="page">
  <nav class="row" aria-label="Federation">
    {#each tabs as name}
      <a href={name === 'Peers' ? '/federation' : '/federation?tab='+name.toLowerCase()}
        aria-current={tab === name ? 'page' : undefined}>{name}</a>
    {/each}
  </nav>
  {#if error}<p class="error" role="alert">{error} <button onclick={refresh}>Retry</button></p>{/if}
  {#if status}
    {#if tab === 'Peers'}
      <section class="panel identity">
        <div><small>Server name</small><h2>{status.server_name}</h2></div>
        <div><small>Instance ID</small><code class="block">{status.instance_id}</code></div>
        <div class="fingerprint"><small>Public key · SHA-256</small><code class="block select-all">{status.fingerprint_sha256}</code></div>
        <CopyButton label="Copy fingerprint" value={status.fingerprint_sha256}/>
      </section>
      <section class="stack">
        <div class="between">
          <h2>Peers</h2>
          <div class="actions">
            <button onclick={() => dialog = 'accept'}><ArrowDownLeft size={17}/>Accept invitation</button>
            <button class="primary" onclick={() => dialog = 'create'}><Plus size={17}/>Create invitation</button>
          </div>
        </div>
        {#each peers as details (details.peer.connection_id)}
          <PeerCard {details} {now} cache={status.cache} {refresh}/>
        {:else}
          <p class="list item">Invite a trusted server to listen to your libraries, or accept an invitation to add its music here.</p>
        {/each}
      </section>
      <section class="stack">
        <h2>Pending invitations</h2>
        {#if notice}<p class="error" role="alert">{notice}</p>{/if}
        <div class="list">
          {#each pending as invite (invite.invite_id)}
            <div class="item between">
              <div><strong>{invite.offers.map(o => o.name).join(', ')}</strong>
                <p>Expires {timestamp(new Date(invite.expires_at * 1000).toISOString(), now)}</p>
              </div>
              <button class="danger" disabled={!!cancelling} onclick={() => cancel(invite.invite_id)}>Cancel invitation</button>
            </div>
          {:else}<p class="item">No pending invitations.</p>{/each}
        </div>
      </section>
      {#if dialog}
        <InvitationDialog mode={dialog} {status} {owned} {now} {peers} {refresh} close={() => dialog = undefined}/>
      {/if}
    {:else if tab === 'Grants'}
      <PeerGrants peers={active} {owned} {refresh}/>
    {:else}
      <FederationCache peers={active} bind:stats={status.cache}/>
    {/if}
  {:else if !error}<p role="status">Loading federation…</p>{/if}
</div>

<style>
  nav { border-bottom:1px solid var(--border); margin-top:-12px }
  nav a { min-height:44px; padding:12px 16px; color:var(--ink-muted); font:var(--type-label); border-bottom:2px solid transparent }
  nav a:hover { background:var(--surface-panel); text-decoration:none }
  nav a[aria-current] { color:var(--accent); border-color:currentColor }
  .identity { display:flex; flex-wrap:wrap; align-items:center; gap:16px 32px }
  .identity > div { min-width:0 }
  .fingerprint { flex:1 1 32ch }
</style>
