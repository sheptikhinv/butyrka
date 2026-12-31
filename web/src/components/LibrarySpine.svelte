<script lang="ts">
  import { app, isRemote } from '../lib/state.svelte'
  let { id, name, kind, compact = false }: { id?: string; name?: string; kind?: string; compact?: boolean } = $props()
  const library = $derived(app.libraries.find(l => l.id === id))
  const source = $derived(kind ?? library?.kind)
  const peer = $derived(source === 'remote' || source === 'peer' || !!(library && isRemote(library)))
  const managed = $derived(source === 'managed')
  const owner = $derived(id && app.remote[id]?.name)
  const title = $derived(name ?? library?.name ?? 'Unknown library')
  const label = $derived(peer ? 'Peer' : managed ? 'Managed' : 'Local')
</script>

<span class="row min-w-0">
  <span class={["spine", { peer, managed }]} aria-hidden="true"></span>
  <span class="min-w-0">
    {#if compact}
      <span class="badge">{label} · {peer && owner ? owner + ' / ' : ''}{title}</span>
    {:else}
      <strong class="block">{title}</strong>
      <small>{label}{peer && owner ? ' · ' + owner : ''}</small>
    {/if}
  </span>
</span>
