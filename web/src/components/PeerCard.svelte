<script lang="ts">
  import { Activity, RefreshCw } from 'lucide-svelte'
  import { api, message, type CacheStats, type PeerDetails } from '../lib/api'
  import { bytes, timestamp } from '../lib/format'
  import { cachePolicy, peerUsage, syncStatus } from '../lib/federation'
  import Dialog from './Dialog.svelte'

  let { details, cache, now, refresh }: {
    details: PeerDetails; cache: CacheStats; now: number; refresh: () => Promise<void>
  } = $props()
  const { peer, inbound_grants: incoming, outbound_grants: outgoing } = $derived(details)
  const revoked = $derived(peer.status === 'revoked')
  const lastSync = $derived(incoming.map(g => g.last_synced_at).filter(t => t != null).sort().at(-1))
  const stale = $derived(revoked || peer.last_error || !peer.last_contact_at || now - Date.parse(peer.last_contact_at) > 300000)
  let busy = $state<'ping' | 'sync' | 'disconnect'>()
  let confirming = $state(false)
  let error = $state('')
  let notice = $state('')
  let cursors = $state<Record<string, string>>({})
  const behind = $derived(incoming.some(g => g.last_error || !g.last_synced_at || Number(cursors[g.grant_id]) > g.sync_cursor))
  const status = $derived(revoked ? 'Access revoked' : busy === 'sync' ? 'Syncing' : busy === 'ping' ? 'Connecting'
    : peer.last_error ? 'Offline' : behind ? 'Behind' : 'Current')

  async function act(action: 'ping' | 'sync' | 'disconnect') {
    if (busy) return
    busy = action
    error = notice = ''
    try {
      if (action === 'ping') {
        const { ping } = await api.pingPeer(peer.connection_id)
        cursors = Object.fromEntries(ping.libraries.map(l => [l.grant_id, l.cursor]))
        notice = 'Connection verified.'
      } else if (action === 'sync') {
        const { synced_libraries } = await api.syncPeer(peer.connection_id)
        notice = 'Synced ' + synced_libraries + (synced_libraries === 1 ? ' library.' : ' libraries.')
      } else {
        const { peer_notified } = await api.disconnectPeer(peer.connection_id)
        confirming = false
        notice = 'Disconnected locally.'
        if (!peer_notified) error = 'Could not notify the peer. Ask its owner to check the connection.'
      }
    } catch (e) { error = message(e) }
    finally {
      await refresh()
      busy = undefined
    }
  }
</script>

<article class="panel">
  <div class="between">
    <div class="row flex-wrap">
      <h3>{peer.peer_name}</h3>
      <span class={['status', { 'text-ok': status === 'Current', 'text-error': revoked,
        'text-muted': status === 'Offline', 'text-accent': !revoked && !['Offline','Current'].includes(status) }]}>{status}</span>
    </div>
    <span class="badge">You share {outgoing.length} · You receive {incoming.length}</span>
  </div>
  <p>{peer.base_url}</p>
  <code class="block select-all">SHA-256 · {peer.fingerprint_sha256}</code>
  <dl class="metrics">
    <div><dt>Ping round trip</dt><dd class="data">{peer.last_latency_ms == null ? '—' : peer.last_latency_ms + ' ms' + (stale ? ' · stale' : '')}</dd></div>
    <div><dt>Last contact</dt><dd>{timestamp(peer.last_contact_at,now)}</dd></div>
    <div><dt>Last completed sync</dt><dd>{timestamp(lastSync,now)}</dd></div>
  </dl>
  {#if !revoked}
    {#if peer.last_error}<p class="error">{peer.last_error} · Playback unavailable. Indexed music stays visible.</p>{/if}
    <details>
      <summary>Library sync and sharing</summary>
      <div class="list">
        {#each incoming as grant (grant.grant_id)}
          <div class="item">
            <div class="between">
              <strong>{grant.library_name}</strong>
              <span class="data">Cursor {grant.sync_cursor}{cursors[grant.grant_id] ? ' / ' + cursors[grant.grant_id] : ''}</span>
            </div>
            <p>{Number(cursors[grant.grant_id]) > grant.sync_cursor ? 'Behind' : syncStatus(grant)} · {timestamp(grant.last_synced_at,now)}</p>
            {#if grant.last_error}<p class="error">{grant.last_error}</p>{/if}
          </div>
        {:else}<p class="item">No incoming libraries to sync.</p>{/each}
        {#each outgoing as grant (grant.grant_id)}
          <div class="item between"><span>You share {grant.library_name}</span><small>{cachePolicy(grant.cache_policy)}</small></div>
        {/each}
      </div>
    </details>
    <div class="between">
      <div class="row flex-wrap">
        <button disabled={!!busy} onclick={() => act('ping')}><Activity size={16}/>Check now</button>
        <button disabled={!!busy} onclick={() => act('sync')}><RefreshCw size={16}/>{incoming.some(g => g.last_error) ? 'Retry sync' : 'Sync now'}</button>
      </div>
      <button class="ghost danger" disabled={!!busy} onclick={() => { confirming = true; error = '' }}>Disconnect</button>
    </div>
  {/if}
  {#if notice}<p class="mt-2" role="status">{notice}</p>{/if}
  {#if error && !confirming}<p class="error mt-2" role="alert">{error}</p>{/if}
</article>

{#if confirming}
  <Dialog title={'Disconnect ' + peer.peer_name + '?'} busy={!!busy} close={() => confirming = false}>
    <div class="stack">
      <p>Both directions will stop. Listeners will lose access to these shared libraries.</p>
      <div><h3>You share with {peer.peer_name}</h3><p>{outgoing.map(g => g.library_name).join(', ') || 'No libraries'}</p></div>
      <div><h3>{peer.peer_name} shares with you</h3><p>{incoming.map(g => g.library_name).join(', ') || 'No libraries'}</p></div>
      <p>This removes {bytes(peerUsage(cache,peer.connection_id).used_bytes)} of cached audio here.</p>
      {#if error}<p class="error" role="alert">{error}</p>{/if}
      <div class="actions">
        <button disabled={!!busy} onclick={() => confirming = false}>Cancel</button>
        <button disabled={!!busy} class="danger" onclick={() => act('disconnect')}>Disconnect</button>
      </div>
    </div>
  </Dialog>
{/if}

<style>
  .metrics { display:grid; grid-template-columns:1fr 2fr 2fr; gap:8px 16px; margin:12px 0; font-size:.875rem }
  dt { color:var(--ink-quiet) }
  details { border-top:1px solid var(--border); margin-block:8px }
  summary { color:var(--accent); font:var(--type-label) }
  @media(max-width:767px) { .metrics { grid-template-columns:1fr } }
</style>
