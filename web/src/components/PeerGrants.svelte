<script lang="ts">
  import { onMount } from 'svelte'
  import { ArrowUpRight, ArrowDownLeft, Plus } from 'lucide-svelte'
  import { api, message, type Account, type OfferInput, type PeerDetails, type OutboundGrant, type Shelf } from '../lib/api'
  import { cachePolicy, syncStatus } from '../lib/federation'
  import Dialog from './Dialog.svelte'
  import LibraryOffers from './LibraryOffers.svelte'

  let { peers, owned, refresh }: { peers: PeerDetails[]; owned: Shelf[]; refresh: () => Promise<void> } = $props()
  let accounts = $state<Account[]>()
  let accountError = $state('')
  let target = $state<PeerDetails>()
  let revoke = $state<OutboundGrant>()
  let offers = $state<OfferInput[]>([])
  let saving = $state(false)
  let error = $state('')
  let warning = $state('')
  let notice = $state('')
  const available = $derived(owned.filter(lib => !target?.outbound_grants.some(g => g.library_id === lib.id)))

  async function listeners() {
    accountError = ''
    try { accounts = (await api.users()).users }
    catch (e) { accountError = message(e) }
  }
  onMount(() => { void listeners() })
  function assignments(id: string) {
    if (!accounts) return accountError ? 'Assignments unavailable' : 'Loading assignments…'
    return accounts.filter(a => a.user.role !== 'admin' && a.grants.some(g => g.library_id === id))
      .map(a => a.user.username).join(', ') || 'No local listeners'
  }
  function edit(details: PeerDetails, grant?: OutboundGrant) {
    target = details
    revoke = grant
    offers = []
    error = warning = notice = ''
  }
  async function save() {
    if (!target || saving) return
    saving = true
    error = ''
    const { connection_id, peer_name } = target.peer
    try {
      if (revoke) {
        const { peer_notified } = await api.revokeOutboundGrant(connection_id, revoke.grant_id)
        notice = 'Stopped sharing ' + revoke.library_name + ' with ' + peer_name + '.'
        if (!peer_notified) warning = 'The peer could not be notified. Its catalog will update when it reconnects.'
      } else {
        await api.addOutboundGrant(connection_id, offers[0])
        notice = 'Library shared. ' + peer_name + ' can sync it now.'
      }
      target = undefined
      await refresh()
    } catch (e) { error = message(e) }
    finally { saving = false }
  }
</script>

{#if accountError}<p class="error" role="alert">{accountError} <button onclick={listeners}>Retry</button></p>{/if}
{#if notice}<p role="status">{notice}</p>{/if}
{#if warning}<p class="error" role="alert">{warning}</p>{/if}
{#each peers as details (details.peer.connection_id)}
  {const name = $derived(details.peer.peer_name)}
  <section class="stack">
    <div class="between">
      <h2 class="row"><ArrowUpRight size={19}/>You share with {name}</h2>
      <button onclick={() => edit(details)}><Plus size={16}/>Share library</button>
    </div>
    <div class="list">
      {#each details.outbound_grants as grant (grant.grant_id)}
        <div class="item between">
          <div><strong>{grant.library_name}</strong><p>Active · {cachePolicy(grant.cache_policy)}</p></div>
          <button class="danger" onclick={() => edit(details,grant)}>Stop sharing</button>
        </div>
      {:else}<p class="item">You share no libraries.</p>{/each}
    </div>
    <h2 class="row mt-2"><ArrowDownLeft size={19}/>{name} shares with you</h2>
    <div class="list">
      {#each details.inbound_grants as grant (grant.grant_id)}
        <div class="item between">
          <div>
            <a href={'/catalog?library='+grant.local_library_id}><strong>{grant.library_name}</strong></a>
            <p>{cachePolicy(grant.cache_policy)} · {syncStatus(grant)} · <span class="data">Cursor {grant.sync_cursor}</span></p>
            <small>Local access · {assignments(grant.local_library_id)}</small>
            {#if grant.last_error}<p class="error">{grant.last_error}</p>{/if}
          </div>
          <a class="button" href={'/libraries?access='+grant.local_library_id}>Assign local access</a>
        </div>
      {:else}<p class="item">No libraries shared with you.</p>{/each}
    </div>
  </section>
{:else}
  <p><a href="/federation">Connect a peer</a> to manage shared libraries.</p>
{/each}

{#if target}
  <Dialog title={revoke ? 'Stop sharing?' : 'Share library'} busy={saving} close={() => target = undefined}>
    <div class="stack">
      {#if revoke}
        <p>Stop sharing {revoke.library_name} with {target.peer.peer_name}? Libraries they share with you stay connected.</p>
      {:else}
        <fieldset disabled={saving}>
          <LibraryOffers libraries={available} bind:offers single legend={'You share with ' + target.peer.peer_name}/>
        </fieldset>
      {/if}
      {#if error}<p class="error" role="alert">{error}</p>{/if}
      <div class="actions">
        <button disabled={saving} onclick={() => target = undefined}>Cancel</button>
        <button class={revoke ? 'danger' : 'primary'} disabled={saving || (!revoke && !offers.length)} onclick={save}>
          {revoke ? 'Stop sharing' : 'Share library'}
        </button>
      </div>
    </div>
  </Dialog>
{/if}
