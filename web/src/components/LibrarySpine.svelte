<script lang="ts">
  import { app } from '../lib/state.svelte'
  let { id, name, kind, compact = false }: { id?: string; name?: string; kind?: string; compact?: boolean } = $props()
  const library = $derived(app.libraries.find(l => l.id === id))
  const source = $derived(kind ?? library?.kind)
  const peer = $derived(source === 'remote' || source === 'peer')
  const managed = $derived(source === 'managed')
</script>

<span class="row min-w-0">
  <span class={["spine", { peer, managed }]} aria-hidden="true"></span>
  <span class="min-w-0">
    {#if compact}
      <span class="badge">{peer ? 'Peer' : managed ? 'Managed' : 'Local'} · {name ?? library?.name ?? 'Unknown library'}</span>
    {:else}
      <strong class="block">{name ?? library?.name ?? 'Unknown library'}</strong>
      <small>{peer ? 'Peer' : managed ? 'Managed' : 'Local'}</small>
    {/if}
  </span>
</span>
