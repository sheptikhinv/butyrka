<script lang="ts">
  import { app, preview, previewItem } from '../lib/state.svelte'
  import { bitrate, duration } from '../lib/format'
  import { actions, type DuplicateAction } from '../lib/managed'
  import type { Row } from '../lib/review'
  let { rows = $bindable(), library, disabled }: { rows:Row[]; library:string; disabled:boolean } = $props()
</script>

<section class="stack">
  <h2>Duplicate conflicts</h2>
  <p>Preferences change playback order. Keeping both lets different editions stay separate. None of these choices deletes originals.</p>
  <div class="list">
    {#each rows as row (row.item.id)}
      {#if row.item.duplicate_kind !== 'none'}
        {const existing = $derived(row.item.duplicate_track)}
        {const incoming = $derived(row.item.original_meta)}
        <article class="item stack">
          <div class="between">
            <h3>{row.item.relative_path}</h3>
            <span class="status text-review">{row.item.duplicate_kind === 'exact_hash' ? 'Exact hash' : 'Recording match'}</span>
          </div>
          <div class="grid gap-4 md:grid-cols-2">
            <div>
              <strong>Existing catalog track</strong>
              {#if existing}
                <p>{existing.artist_name} · {existing.title}</p>
                <p>{existing.album_title} · {existing.year ?? '—'}</p>
                <p class="data">{existing.codec?.toUpperCase() ?? '—'} · {bitrate(existing.bitrate_kbps)} · {duration(existing.duration_ms/1000)}</p>
                <button class="link" disabled={!existing.is_available} onclick={() => preview(existing)}>Preview existing</button>
              {:else}<p>Catalog source unavailable</p>{/if}
            </div>
            <div>
              <strong>Incoming file</strong>
              <p>{incoming.artist} · {incoming.title}</p>
              <p>{incoming.album} · {incoming.year ?? '—'}</p>
              <p class="data">{incoming.codec.toUpperCase()} · {bitrate(incoming.bitrate_kbps)} · {duration(incoming.duration_ms/1000)}</p>
              <button class="link" onclick={() => previewItem(row.item,library)}>Preview incoming</button>
            </div>
          </div>
          <label>Duplicate decision
            <select {disabled} value={row.action} onchange={e => { row.action = e.currentTarget.value as DuplicateAction; app.dirty = true }}>
              {#each Object.entries(actions) as [value,label]}<option {value}>{label}</option>{/each}
            </select>
          </label>
        </article>
      {/if}
    {/each}
  </div>
</section>
