<script lang="ts">
  import type { Candidate } from '../lib/managed'
  let { candidates, selected, choose, disabled }: {
    candidates:Candidate[]; selected?:string; choose:(candidate:Candidate) => void; disabled:boolean
  } = $props()
</script>

<section>
  <h2>Candidates</h2>
  <p>Lower is a closer match</p>
  <div class="list mt-4">
    {#each [...candidates].sort((a,b) => a.distance - b.distance) as candidate (candidate.id)}
      <button aria-pressed={candidate.id === selected} onclick={() => choose(candidate)} {disabled}>
        <span class="between">
          <strong class="flex-1">{candidate.release_title}</strong>
          <span class="number text-accent">{candidate.distance}</span>
        </span>
        <span>{candidate.album_artist}</span>
        <span>{candidate.year ?? '—'} · {candidate.country || '—'} · {candidate.medium || '—'} · {candidate.edition || '—'}</span>
        <span class="status capitalize text-review">{candidate.recommendation}</span>
        <small>{candidate.missing_tracks_count} missing · {candidate.extra_tracks_count} extra</small>
        <small>Release ID · {candidate.musicbrainz_release_id || '—'}</small>
      </button>
    {:else}<p class="item">No matching release. Edit the tags manually or import as-is.</p>{/each}
  </div>
</section>
<style>
  button { display:grid; width:100%; text-align:left; grid-template-columns:minmax(0,1fr); justify-items:stretch; padding:12px; border:0; border-radius:0; gap:4px; font:var(--type-body) }
  button[aria-pressed=true] { background:var(--surface-selected); box-shadow:inset 3px 0 var(--accent) }
  button:disabled { opacity:1 }
  @media(min-width:768px) and (max-width:1199px) { .list { display:grid; grid-template-columns:repeat(auto-fit,minmax(240px,1fr)) } }
</style>
