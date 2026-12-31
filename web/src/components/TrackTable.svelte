<script lang="ts">
  import { Play } from 'lucide-svelte'
  import { api, message, type Track } from '../lib/api'
  import { app, preview } from '../lib/state.svelte'
  import { pad, duration, bytes, bitrate } from '../lib/format'
  import Dialog from './Dialog.svelte'
  import LibrarySpine from './LibrarySpine.svelte'
  import CoverArt from './CoverArt.svelte'
  let { tracks, mixed = false }: { tracks:Track[]; mixed?:boolean } = $props()
  const available = (track: Track) => track.is_available && !app.remote[track.library_id]?.offline
  const unavailable = (track: Track) => app.remote[track.library_id]?.offline ? 'Peer offline · Playback unavailable' : 'Unavailable'
  let selected = $state<Track>()
  let error = $state('')
  async function details(track:Track) {
    selected = track
    error = ''
    try {
      const result = await api.track(track.id)
      if (selected?.id === track.id) selected = result.track
    } catch (e) { if (selected?.id === track.id) error = message(e) }
  }
</script>

<table>
  <thead>
    <tr>
      <th class="text-right">{mixed ? 'Art' : 'No.'}</th><th>Track</th><th>Codec</th>
      <th class="text-right">Bitrate</th><th class="text-right">Time</th><th><span class="sr-only">Playback</span></th>
    </tr>
  </thead>
  <tbody>
    {#each tracks as track (track.id)}
      <tr>
        <td class="number">
          {#if mixed}<CoverArt art={track.cover_art_id} artist={track.artist_name} title={track.album_title} size={44}/>
          {:else}{track.track_number == null ? '—' : pad(track.track_number)}{/if}
        </td>
        <td>
          <button class="track" id={'track-'+track.id} onclick={() => details(track)}>
            <strong>{track.title}</strong>
            <span class="mobile-data data text-muted">{track.codec?.toUpperCase() ?? '—'} · {duration(track.duration_ms/1000)}</span>
            <span class="text-muted">{track.artist_name}{mixed ? ' · ' + track.album_title : ''}</span>
            {#if mixed}<LibrarySpine compact id={track.library_id}/>{/if}
            {#if !available(track)}<span class="status text-error">{unavailable(track)}</span>{/if}
          </button>
        </td>
        <td class="data">{track.codec?.toUpperCase() ?? '—'}</td>
        <td class="number">{bitrate(track.bitrate_kbps)}</td>
        <td class="number">{duration(track.duration_ms / 1000)}</td>
        <td><button class="link" disabled={!available(track)} aria-label={'Preview '+track.title} onclick={() => preview(track)}><Play size={16}/>Preview</button></td>
      </tr>
    {/each}
  </tbody>
</table>

{#if selected}
  {const track = $derived(selected)}
  <Dialog drawer title="Track details" close={() => selected = undefined}>
    <div class="stack">
      <div class="row">
        <CoverArt art={track.cover_art_id} artist={track.artist_name} title={track.album_title} size={84}/>
        <div><h2>{track.title}</h2><p>{track.artist_name}</p></div>
      </div>
      <LibrarySpine compact id={track.library_id}/>
      {#if error}<p class="error" role="alert">{error} <button onclick={() => details(track)}>Retry</button></p>{/if}
      <dl class="facts">
        <div><dt>Availability</dt><dd class={["status", { "text-ok": available(track), "text-error": !available(track) }]}>{available(track) ? 'Available' : unavailable(track)}</dd></div>
        <div><dt>Album</dt><dd>{#if track.album_id}<a href={'/catalog/album/'+track.album_id}>{track.album_title}</a>{:else}{track.album_title || '—'}{/if}</dd></div>
        <div><dt>Codec</dt><dd class="data">{track.codec?.toUpperCase() ?? '—'}</dd></div>
        <div><dt>Bitrate</dt><dd class="number">{bitrate(track.bitrate_kbps)}</dd></div>
        <div><dt>Duration</dt><dd class="number">{duration(track.duration_ms/1000)}</dd></div>
        <div><dt>Sample rate</dt><dd class="number">{track.sample_rate ? track.sample_rate + ' Hz' : '—'}</dd></div>
        <div><dt>Channels</dt><dd class="number">{track.channels ?? '—'}</dd></div>
        <div><dt>File size</dt><dd class="number">{bytes(track.file_size)}</dd></div>
        <div><dt>Source</dt><dd><code>{track.relative_path ?? track.source_kind ?? '—'}</code></dd></div>
      </dl>
      <button class="primary" disabled={!available(track)} onclick={() => { preview(track); selected = undefined }}><Play size={16}/>Preview</button>
    </div>
  </Dialog>
{/if}

<style>
  td:first-child,td:last-child { width:1%; white-space:nowrap }
  td:last-child { padding-right:0 }
  .track { display:flex; flex-direction:column; align-items:flex-start; text-align:left; font:var(--type-body); gap:0; padding:0; border:0 }
  .track:hover:enabled { color:var(--accent); background:transparent }
  .mobile-data { display:none }
  @media(max-width:767px) {
    .mobile-data { display:inline }
    table,tbody,td { display:block }
    thead { display:none }
    tr { display:grid; grid-template-columns: minmax(0,1fr) auto; align-items:center; gap:4px 8px; padding:12px 0; border-bottom:1px solid var(--border) }
    td { padding:0; height:auto; border:0 }
    td:first-child,td:nth-child(3),td:nth-child(4),td:nth-child(5) { display:none }
    td:last-child { width:auto }
  }
</style>
