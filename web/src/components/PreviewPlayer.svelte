<script lang="ts">
  import { ChevronDown, ChevronUp, Play, Pause, Volume2, X } from 'lucide-svelte'
  import { app, player, preview, closePlayer, play, playbackError } from '../lib/state.svelte'
  import { bitrate, duration } from '../lib/format'
  import CoverArt from './CoverArt.svelte'
  import LibrarySpine from './LibrarySpine.svelte'
  const track = $derived(player.track)
  function restart() { if (track) preview(track) }
</script>

<audio bind:this={player.audio} ontimeupdate={e => player.time = e.currentTarget.currentTime}
  ondurationchange={e => { if (Number.isFinite(e.currentTarget.duration)) player.duration = e.currentTarget.duration }}
  onplay={() => player.playing = true} onpause={() => player.playing = false} onerror={playbackError}></audio>
{#if track}
  <section class={["player", { "expanded": player.expanded }]} aria-label="Preview player">
    <div class="now row">
      <button class="icon primary" aria-label={player.playing ? 'Pause' : 'Play'} onclick={play}>
        {#if player.playing}<Pause size={18}/>{:else}<Play size={18}/>{/if}
      </button>
      <div class="art"><CoverArt art={track.cover_art_id} artist={track.artist_name} title={track.title} size={48}/></div>
      <div class="min-w-0 flex-1">
        <strong class="block truncate">{track.title}</strong>
        <div class="truncate text-sm text-muted">{track.artist_name}</div>
        <div class="source"><LibrarySpine kind={track.incoming ? 'managed' : undefined} id={track.library_id} compact/></div>
      </div>
      <button class="icon expand" aria-expanded={player.expanded} aria-label="Toggle player controls" onclick={() => player.expanded = !player.expanded}>
        {#if player.expanded}<ChevronDown/>{:else}<ChevronUp/>{/if}
      </button>
    </div>
    <div class="transport">
      <div class="row">
        <span class="number">{duration(player.time)}</span>
        <input aria-label="Seek" class="w-full" type="range" min="0" max={player.duration} step="1"
          disabled={player.format !== 'original' || !player.duration} value={player.time}
          oninput={e => { if (player.audio) player.audio.currentTime = e.currentTarget.valueAsNumber }}/>
        <span class="number">{duration(player.duration)}</span>
      </div>
      {#if player.format !== 'original'}<small>Seeking requires original audio.</small>{/if}
    </div>
    <div class="delivery">
      <div class="row flex-wrap">
        <label class="row"><Volume2 size={18}/><input aria-label="Volume" class="w-20" type="range" min="0" max="1" step=".05"
          value={player.volume} oninput={e => { player.volume = e.currentTarget.valueAsNumber; if (player.audio) player.audio.volume = player.volume }}/></label>
        <select aria-label="Delivery format" disabled={track.incoming} value={player.format} onchange={e => { player.format = e.currentTarget.value as typeof player.format; restart() }}>
          <option value="original">Original</option>
          {#if app.ffmpeg && !track.incoming}<option value="mp3">MP3</option><option value="opus">Opus</option>{/if}
        </select>
        {#if player.format !== 'original'}
          <select aria-label="Bitrate" value={player.bitrate} onchange={e => { player.bitrate = Number(e.currentTarget.value); restart() }}>
            {#each [64,96,128,160,192,256,320] as rate}<option value={rate}>{bitrate(rate)}</option>{/each}
          </select>
        {/if}
      </div>
      <small>{track.codec?.toUpperCase() ?? 'Original'}{player.format === 'original' ? '' : ' → ' + player.format.toUpperCase()} · {bitrate(player.format === 'original' ? track.bitrate_kbps : player.bitrate)}</small>
    </div>
    <button class="close icon" aria-label="Close preview" onclick={closePlayer}><X size={20}/></button>
    {#if player.error}<p class="error col-span-full" role="alert">{player.error} <button onclick={restart}>Retry</button></p>{/if}
  </section>
{/if}

<style>
  .player { display:grid; grid-template-columns:minmax(180px,1fr) minmax(160px,1.3fr) auto 44px; align-items:center; gap:16px; background:var(--surface-raised); padding:12px var(--gutter); max-height:60dvh; overflow:auto }
  .now { min-width:0 }
  .expand { display:none }
  select { width:auto }
  @media (min-width:768px) and (max-width:1099px) {
    .player { grid-template-columns:1fr 1fr 44px; gap:8px }
    .delivery { grid-column:1/3; display:flex; gap:8px; align-items:center }
    .close { grid-column:3; grid-row:1 }
  }
  @media(max-width:767px) {
    .player { grid-template-columns:1fr 44px; gap:8px }
    .now,.transport,.delivery { grid-column:1/-1 }
    .expand { display:inline-flex }
    .player:not(.expanded) :is(.transport,.delivery,.source,.art,.close) { display:none }
    .expanded .now { grid-column:1 }
    .close { grid-column:2; grid-row:1 }
    .art { display:none }
  }
</style>
