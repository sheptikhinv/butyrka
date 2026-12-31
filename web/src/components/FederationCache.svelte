<script lang="ts">
  import { api, message, type CacheStats, type CacheScope, type CacheUsage, type PeerDetails } from '../lib/api'
  import { cachePolicy, peerUsage } from '../lib/federation'
  import { bytes } from '../lib/format'
  let { peers, stats = $bindable() }: { peers: PeerDetails[]; stats: CacheStats } = $props()
  const mib = 1024 ** 2
  // Preserve the draft when the periodic refresh replaces cache statistics.
  let draft = $state<number>()
  const budget = $derived(draft ?? stats.max_bytes / mib)
  const limit = $derived(Math.round(budget * mib))
  const valid = $derived(Number.isSafeInteger(limit) && limit >= 0 && (budget === 0 || limit > 0))
  const groups = $derived(peers.filter(p => p.inbound_grants.length))
  let busy = $state(false)
  let error = $state('')
  let notice = $state('')

  async function update(scope?: CacheScope) {
    if (busy) return
    busy = true
    error = notice = ''
    try {
      if (scope) {
        const { reclaimed_bytes } = await api.clearCache(scope)
        notice = 'Reclaimed ' + bytes(reclaimed_bytes) + '.'
        stats = await api.getCacheStats()
      } else {
        stats = await api.setCacheConfig(limit)
        draft = undefined
        notice = stats.max_bytes ? 'Cache budget saved.' : 'Cache cleared. Retention disabled.'
      }
    } catch (e) { error = message(e) }
    finally { busy = false }
  }
</script>

{#snippet usage(counts: CacheUsage)}
  <span class="data">{counts.complete_entries} complete · {counts.partial_entries} partial</span>
{/snippet}
{#snippet clear(scope: CacheScope, amount: number, name: string)}
  <button aria-label={'Clear cached audio for ' + name + ' · ' + bytes(amount)} disabled={busy || !amount}
    onclick={() => update(scope)}>Clear cached audio · {bytes(amount)}</button>
{/snippet}

<section class="stack">
  <div class="between">
    <h2>Audio cache</h2>
    <span class="number">{bytes(stats.used_bytes)} of {bytes(stats.max_bytes)}</span>
  </div>
  <progress aria-label="Instance cache usage" max={stats.max_bytes || 1} value={stats.used_bytes}></progress>
  <div class="between">
    {@render usage(stats)}
    {@render clear({},stats.used_bytes,'all peers')}
  </div>
  <p>The origin must be online to verify access before playback, even for cached audio. Clearing audio keeps grants and catalog entries.</p>
  <form class="panel" onsubmit={e => { e.preventDefault(); if (valid) void update() }}>
    <div class="row flex-wrap items-end">
      <label class="max-w-60">Cache budget (MiB)
        <input type="number" min="0" step="any" required value={Number.isFinite(budget) ? budget : undefined} disabled={busy}
          oninput={e => draft = e.currentTarget.valueAsNumber}/>
      </label>
      <button class="primary" disabled={busy || !valid || limit === stats.max_bytes}>Save budget</button>
    </div>
    <p>Set the budget to 0 to clear all cached audio and disable retention on this server.</p>
  </form>
  {#if notice}<p role="status">{notice}</p>{/if}
  {#if error}<p class="error" role="alert">{error}</p>{/if}
</section>
{#each groups as {peer,inbound_grants} (peer.connection_id)}
  {const total = $derived(peerUsage(stats,peer.connection_id))}
  <section class="stack">
    <div class="between">
      <div><h2>{peer.peer_name}</h2>{@render usage(total)}</div>
      {@render clear({ connection_id: peer.connection_id },total.used_bytes,peer.peer_name)}
    </div>
    <div class="list">
      {#each inbound_grants as grant (grant.grant_id)}
        {const entry = $derived(stats.grants.find(g => g.grant_id === grant.grant_id))}
        <div class="item between">
          <div>
            <strong>{grant.library_name}</strong>
            <p>{grant.cache_policy === 'deny' ? cachePolicy('deny') : !stats.max_bytes ? 'Cache disabled here'
              : peer.last_error ? 'Cannot verify access' : cachePolicy('bounded')}</p>
            {@render usage(entry ?? { used_bytes:0, complete_entries:0, partial_entries:0 })}
          </div>
          {@render clear({ grant_id:grant.grant_id },entry?.used_bytes ?? 0,peer.peer_name+' / '+grant.library_name)}
        </div>
      {/each}
    </div>
  </section>
{:else}
  <p>No incoming libraries to cache.</p>
{/each}

<style>
  progress { width:100%; height:8px; appearance:none; border:none; background:var(--border); color:var(--accent) }
  progress::-webkit-progress-bar { background:var(--border) }
  progress::-webkit-progress-value { background:var(--accent) }
  progress::-moz-progress-bar { background:var(--accent) }
</style>
