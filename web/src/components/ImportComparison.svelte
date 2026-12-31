<script lang="ts">
  import { tick } from 'svelte'
  import { ArrowDown, ArrowUp, RotateCcw, Play } from 'lucide-svelte'
  import { app, previewItem } from '../lib/state.svelte'
  import { duration } from '../lib/format'
  import { delta, fields, keys, proposal, trackLabel, type Review, type Row } from '../lib/review'
  let { review = $bindable(), paths, library, disabled, issues }: {
    review:Review; paths:string[]; library:string; disabled:boolean; issues:string[]
  } = $props()
  let selected = $state(0)
  let changesOnly = $state(false)
  let header = $state<HTMLHeadingElement>()
  const row = $derived(review.rows[selected] ?? review.rows[0])
  const original = $derived(row?.item.original_meta)
  const manual = $derived(review.mode === 'manual')
  const visible = $derived(keys.filter(k => !changesOnly || original[k] !== row.meta[k]))
  function edit() {
    review.mode = 'manual'
    changesOnly = false
    app.dirty = true
  }
  async function select(index:number) {
    selected = index
    await tick()
    header?.focus()
    header?.scrollIntoView({ block:'start' })
  }
  function move(index:number, offset:number) {
    const next = index + offset
    const list = review.rows
    const a = list[index], b = list[next]
    const first = a.meta.track_number ?? index + 1
    a.meta.track_number = b.meta.track_number ?? next + 1
    b.meta.track_number = first
    list.splice(index,1)
    list.splice(next,0,a)
    if (selected === index) selected = next
    else if (selected === next) selected = index
    app.dirty = true
  }
  function map(entry:Row, value:string) {
    if (manual && !confirm('Replace manual edits for this file with the selected tags?')) return
    entry.target = value === '' ? null : Number(value)
    entry.meta = proposal(entry.item,review.candidate,review.mappings[entry.target ?? -1])
    app.dirty = true
  }
  function restore(key:keyof typeof fields) {
    row.meta = { ...row.meta, [key]:original[key] }
    app.dirty = true
  }
</script>

{#if row}
  <section class="stack">
    <div class="between">
      <h2 tabindex="-1" bind:this={header}>Compare tags</h2>
      <div class="actions">
        <label class="check"><input type="checkbox" bind:checked={changesOnly}/>Changes only</label>
        {#if !disabled && !manual}<button onclick={edit}>Edit manually</button>{/if}
      </div>
    </div>
    <div class="row">
      <select aria-label="Compare file" bind:value={selected}>
        {#each review.rows as entry,i}<option value={i}>{entry.item.relative_path}</option>{/each}
      </select>
      <button class="shrink-0" onclick={() => previewItem(row.item,library)}><Play size={16}/>Preview</button>
    </div>
    <div class="list">
      <div class="pair headings">
        <h3>Original tags</h3>
        <h3>{manual ? 'Manual edit' : review.candidate ? 'Proposed release' : 'Import as-is'}</h3>
      </div>
      {#each visible as key (key)}
        {const changed = $derived(original[key] !== row.meta[key])}
        <div class="pair">
          <div>
            <small><span class="md:hidden">Original · </span>{fields[key]}</small>
            <p class={{data:key === 'musicbrainz_recording_id'}}>{original[key] || '—'}</p>
          </div>
          <div class={{changed}}>
            <small>
              <span class="md:hidden">{manual ? 'Manual edit' : 'Proposed'} · </span>{fields[key]}
              {#if changed}<strong class="text-accent"> · {!original[key] ? 'Added' : !row.meta[key] ? 'Removed' : 'Changed'}</strong>{/if}
            </small>
            {#if manual && !disabled && key !== 'musicbrainz_recording_id'}
              <div class="row">
                {#if key === 'disc_number' || key === 'track_number' || key === 'year'}
                  <input aria-label={fields[key]} type="number" step="1" min="0" value={row.meta[key] ?? ''}
                    oninput={e => { row.meta[key] = e.currentTarget.value === '' ? null : e.currentTarget.valueAsNumber; app.dirty = true }}/>
                {:else}
                  <input aria-label={fields[key]} value={row.meta[key] ?? ''} oninput={e => { row.meta[key] = e.currentTarget.value; app.dirty = true }}/>
                {/if}
                <button class="icon" aria-label={'Restore '+fields[key]} disabled={!changed} onclick={() => restore(key)}><RotateCcw size={16}/></button>
              </div>
            {:else}<p class={{data:key === 'musicbrainz_recording_id'}}>{row.meta[key] || '—'}</p>{/if}
          </div>
        </div>
      {:else}<p class="item">No tag changes for this file.</p>{/each}
      <div class="pair">
        <div><small>Input file</small><code class="block">{row.item.relative_path}</code></div>
        <div><small>Destination path</small><code class="block">{row.action === 'skip' ? 'Skipped' : paths[selected]}</code></div>
      </div>
    </div>
  </section>
  <section class="stack mt-8">
    <h2>Track mapping</h2>
    <table>
      <thead><tr><th>File</th><th>Original</th><th>Map to</th><th class="text-right">Δ Time</th></tr></thead>
      <tbody>
        {#each review.rows as entry,i (entry.item.id)}
          {const source = $derived(entry.item.original_meta)}
          {const mapping = $derived(review.mappings[entry.target ?? -1])}
          <tr class={{current:i === selected}}>
            <td>
              <button class="link text-left" onclick={() => select(i)}>{entry.item.relative_path}</button>
              <button class="ghost" aria-label={'Preview '+entry.item.relative_path} onclick={() => previewItem(entry.item,library)}><Play size={15}/>Preview</button>
            </td>
            <td><small class="md:hidden">Original · </small>{trackLabel(source)}<div class="number">{duration(source.duration_ms/1000)}</div></td>
            <td>
              {#if manual && !disabled}
                <div class="row">
                  <button class="icon" aria-label={'Move '+entry.item.relative_path+' up'} disabled={i === 0} onclick={() => move(i,-1)}><ArrowUp size={16}/></button>
                  <button class="icon" aria-label={'Move '+entry.item.relative_path+' down'} disabled={i === review.rows.length-1} onclick={() => move(i,1)}><ArrowDown size={16}/></button>
                  <span>{trackLabel(entry.meta)}</span>
                </div>
              {/if}
              {#if review.candidate}
                <select aria-label={'Map '+entry.item.relative_path} disabled={disabled || entry.action === 'skip'} value={String(entry.target ?? '')}
                  onchange={e => { map(entry,e.currentTarget.value); e.currentTarget.value = String(entry.target ?? '') }}>
                  <option value="" disabled>Unmapped · Choose</option>
                  <option value="-1">Use original tags</option>
                  {#each review.mappings as m,j}<option value={String(j)}>{trackLabel(m)}</option>{/each}
                </select>
              {:else if !manual || disabled}<small class="md:hidden">Map to · </small>{trackLabel(entry.meta)}{/if}
              {#if entry.action === 'skip'}<small>Skip incoming</small>
              {:else}<code class="block mt-1">{paths[i]}</code>{/if}
              {#if issues[i]}<p class="error">{issues[i]}</p>{/if}
            </td>
            <td class="number"><small class="md:hidden">Δ Time · </small>{delta(entry.item,mapping)}</td>
          </tr>
        {/each}
      </tbody>
    </table>
    {#if review.candidate?.missing_tracks_count}
      <label class="check"><input type="checkbox" {disabled} bind:checked={review.acknowledged} onchange={() => app.dirty = true}/>
        Continue with {review.candidate.missing_tracks_count} missing tracks
      </label>
    {/if}
  </section>
{/if}

<style>
  .pair { display:grid; grid-template-columns:repeat(2,minmax(0,1fr)) }
  .pair > * { padding:8px 12px; min-width:0 }
  .pair > :last-child { border-left:1px solid var(--border) }
  .changed { background:var(--surface-selected) }
  .headings { background:var(--surface-panel) }
  table { table-layout:fixed }
  th:nth-child(3) { width:38% }
  th:last-child { width:88px }
  .current { background:var(--surface-panel) }
  td button { max-width:100%; overflow-wrap:anywhere }
  @media(max-width:767px) {
    .pair { grid-template-columns:minmax(0,1fr) }
    .headings,thead { display:none }
    table,tbody,tr,td { display:block }
    tr { border-block:1px solid var(--border) }
    td { height:auto; border:0 }
    td:first-child { display:flex; align-items:center; justify-content:space-between }
    td:first-child button:first-child { min-width:0 }
    td:first-child button:last-child { flex:none }
  }
</style>
