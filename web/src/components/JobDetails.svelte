<script lang="ts">
  import type { Job } from '../lib/api'
  import { duration, timestamp } from '../lib/format'
  import { active, phase, libraryName, app } from '../lib/state.svelte'
  let { job, link = false }: { job: Job; link?: boolean } = $props()
  const elapsed = $derived((Date.parse(job.finished_at ?? app.refreshed) - Date.parse(job.started_at)) / 1000)
</script>

<div class="between">
  {#if link}<a class="py-2.5 font-bold" href={'/libraries?job=' + job.id}>{libraryName(job.library_id)}</a>
  {:else}<strong>{libraryName(job.library_id)}</strong>{/if}
  <span class={["status", { "text-accent": active(job), "text-error": job.status === 'failed', "text-ok": job.status === 'completed' }]}>{phase(job)}</span>
</div>
<div class="between text-muted">
  <span>{#if active(job) && !job.files_discovered}{job.files_discovered} files found
    {:else}{job.files_scanned} / {job.files_discovered} files processed{/if}</span>
  <span class="number">{duration(elapsed)}</span>
</div>
{#if job.status === 'completed'}
  <p>{job.tracks_added} added · {job.tracks_updated} updated · {job.tracks_missing} missing · {Math.max(0, job.files_discovered - job.files_scanned)} unreadable</p>
{/if}
{#if job.error}<p class="error mt-2">{job.error}</p>{/if}
<small>{timestamp(job.started_at)}</small>
