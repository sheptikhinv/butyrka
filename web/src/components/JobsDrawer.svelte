<script lang="ts">
  import { app, refreshJobs } from '../lib/state.svelte'
  import Dialog from './Dialog.svelte'
  import JobDetails from './JobDetails.svelte'
  const jobs = $derived([...app.jobs].sort((a,b) => Number(b.id === app.selectedJob) - Number(a.id === app.selectedJob)))
</script>

<Dialog title="Scan jobs" drawer close={() => app.jobsOpen = false}>
  {#if app.stale}<p class="error">{app.stale}</p><button onclick={refreshJobs}>Retry</button>{/if}
  <div class="list">
    {#each jobs as job (job.id)}
      <article class={["item", { "selected": job.id === app.selectedJob }]}>
        <JobDetails {job}/>
        <a class="inline-block py-2.5" href={'/libraries?job=' + job.id} onclick={() => app.jobsOpen = false}>View job <span class="data">{job.id.slice(0,8)}</span></a>
      </article>
    {:else}<p class="item">No scans yet.</p>{/each}
  </div>
</Dialog>
<style>
  .selected { border-left:3px solid var(--accent); padding-left:12px }
</style>
