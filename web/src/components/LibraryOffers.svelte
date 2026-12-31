<script lang="ts">
  import type { OfferInput, Shelf } from '../lib/api'
  import LibrarySpine from './LibrarySpine.svelte'
  let { libraries, offers = $bindable(), legend, single = false }: {
    libraries: Shelf[]; offers: OfferInput[]; legend: string; single?: boolean
  } = $props()
  const group = $props.id()
  function select(library_id: string, checked: boolean) {
    const next = single ? [] : offers.filter(o => o.library_id !== library_id)
    if (checked) next.push({ library_id, cache: 'deny' })
    offers = next
  }
</script>

<fieldset>
  <legend class="mb-2">{legend}</legend>
  <div class="list">
    {#each libraries as lib (lib.id)}
      {const offer = $derived(offers.find(o => o.library_id === lib.id))}
      <div class="py-2">
        <label class="check">
          <input type={single ? 'radio' : 'checkbox'} name={group} checked={!!offer}
            disabled={!single && !offer && offers.length >= 64}
            onchange={e => select(lib.id,e.currentTarget.checked)}/>
          <LibrarySpine id={lib.id} compact/>
          <small class="ml-auto text-right">{lib.album_count} albums · {lib.track_count} tracks</small>
        </label>
        {#if offer}
          <label class="check pl-7">
            <input type="checkbox" role="switch" checked={offer.cache === 'bounded'}
              onchange={e => offers = offers.map(o => o.library_id === lib.id
                ? { ...o, cache:e.currentTarget.checked ? 'bounded' : 'deny' } : o)}/>
            Allow bounded audio caching
          </label>
        {/if}
      </div>
    {:else}<p class="item">No local libraries available to share.</p>{/each}
  </div>
</fieldset>

<style>
  input[type=radio] { width:20px; min-height:20px; padding:0; flex:none }
  input[role=switch] { appearance:none; width:34px; border-radius:12px; border:1px solid var(--border-control); background:var(--surface-base); padding:2px; cursor:pointer }
  input[role=switch]::after { display:block; content:""; width:14px; height:14px; border-radius:50%; background:var(--ink-muted) }
  input[role=switch]:checked { background:var(--accent); border-color:var(--accent) }
  input[role=switch]:checked::after { background:var(--ink-on-accent); margin-left:auto }
</style>
