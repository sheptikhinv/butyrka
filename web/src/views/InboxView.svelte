<script lang="ts">
  import { onMount } from 'svelte'
  import { ScanLine } from 'lucide-svelte'
  import { app, saved, remember, restore } from '../lib/state.svelte'
  import { message } from '../lib/api'
  import { timestamp } from '../lib/format'
  import { statuses, listImportJobs, scanInbox, type ImportStatus, type ImportSummary } from '../lib/managed'
  import ImportUpload from '../components/ImportUpload.svelte'
  import LibrarySpine from '../components/LibrarySpine.svelte'

  const libraries = $derived(app.libraries.filter(l => l.kind === 'managed' && app.curatable.includes(l.id)))
  let selected = $state(saved()?.inbox?.library ?? new URLSearchParams(app.query).get('library') ?? '')
  const destination = $derived(libraries.find(l => l.id === selected) ?? libraries[0])
  let status = $state<ImportStatus | ''>(saved()?.inbox?.status ?? '')
  let jobs = $state<ImportSummary[]>([])
  let ready = $state(false)
  let busy = $state(false)
  let error = $state('')
  let queueError = $state('')
  let notice = $state('')
  let recent = $state<ImportSummary>()
  let timer:ReturnType<typeof setTimeout>
  let sequence = 0
  let mounted = false
  async function refresh() {
    if (!mounted) return
    const seq = ++sequence
    clearTimeout(timer)
    try {
      const result = await listImportJobs({ status:status || undefined })
      if (seq !== sequence) return
      jobs = result.jobs
      queueError = ''
    } catch (e) { if (seq === sequence) queueError = message(e) }
    finally {
      if (seq === sequence) {
        ready = true
        void restore()
        const active = jobs.some(j => ['uploading','queued','inspecting','matching','applying'].includes(j.status))
        timer = setTimeout(refresh, active ? 2000 : 30000)
      }
    }
  }
  onMount(() => {
    mounted = true
    void refresh()
    return () => { mounted = false; sequence++; clearTimeout(timer) }
  })
  async function scan() {
    if (busy || !destination) return
    busy = true
    notice = error = ''
    recent = undefined
    try {
      const { created_jobs } = await scanInbox(destination.id)
      notice = created_jobs.length ? 'New groups · '+created_jobs.length : 'No new groups found.'
      if (created_jobs.length === 1) recent = created_jobs[0].summary
      void refresh()
    } catch (e) { error = message(e) }
    finally { busy = false }
  }
  function complete(job:ImportSummary) {
    notice = 'Upload received.'
    recent = job
    error = ''
    void refresh()
  }
  function saveFilters() {
    remember({ inbox:{ library:selected, status } })
  }
</script>

<svelte:window onfocus={refresh}/>
<div class="page">
  <section class="stack">
    <h2>Upload</h2>
    {#if destination}
      <div class="between">
        <label class="flex-1 min-w-40">Managed library
          <select disabled={busy} value={destination.id} onchange={e => { selected = e.currentTarget.value; saveFilters() }}>
            {#each libraries as lib}<option value={lib.id}>{lib.name}</option>{/each}
          </select>
        </label>
        <button class="self-end" disabled={busy} onclick={scan}><ScanLine size={17}/>Scan inbox</button>
      </div>
      <ImportUpload library={destination.id} bind:busy {complete}/>
      {#if notice}<p role="status">{notice} {#if recent}<a href={'/inbox/'+recent.id}>{recent.group_name}</a>{/if}</p>{/if}
      {#if error}<p role="alert" class="error">{error}</p>{/if}
    {:else if !app.refreshed && !app.stale}<p role="status">Loading libraries…</p>
    {:else if app.stale}<p class="error">{app.stale}</p>
    {:else if app.user?.role === 'admin'}<p><a href="/libraries?add=1">Add a managed library</a> to receive uploads.</p>
    {:else}<p>Ask an administrator for Curate access to a managed library.</p>{/if}
  </section>
  <section class="stack">
    <div class="between">
      <h2>Import queue</h2>
      <select class="max-w-48 capitalize" aria-label="Filter by status" value={status}
        onchange={e => { status = e.currentTarget.value as ImportStatus | ''; saveFilters(); void refresh() }}>
        <option value="">All statuses</option>
        {#each statuses as value}<option {value}>{value.replace('_',' ')}</option>{/each}
      </select>
    </div>
    {#if queueError}<p class="error" role="alert">{queueError} <button onclick={refresh}>Retry</button></p>{/if}
    {#if !ready}<p role="status">Loading imports…</p>
    {:else}
      <div class="list">
        {#each jobs as job (job.id)}
          <article class="item">
            <div class="group">
              <LibrarySpine kind="managed" compact id={job.library_id} name={job.library_name}/>
              <h3>{job.group_name}</h3>
              <small>{job.uploader_username ?? 'Server'} · {timestamp(job.created_at)}</small>
            </div>
            <div class="counts">
              <p>{job.track_count} tracks · {job.candidate_count} candidates</p>
              {#if job.duplicate_count}<span class="badge text-review">{job.duplicate_count} duplicate{job.duplicate_count === 1 ? '' : 's'}</span>{/if}
            </div>
            <span class={['status capitalize',{'text-review':job.status === 'needs_review','text-error':job.status === 'failed','text-ok':job.status === 'published'}]}>{job.status.replace('_',' ')}</span>
            <a class="button" id={'import-'+job.id} href={'/inbox/'+job.id}>
              {job.status === 'failed' ? 'Retry' : ['published','skipped'].includes(job.status) ? 'View' : 'Review'}
            </a>
          </article>
        {:else}{#if !queueError}<p class="item">{status ? 'No groups with this status.' : 'Upload files or scan an inbox to start a review.'}</p>{/if}{/each}
      </div>
    {/if}
  </section>
</div>

<style>
  article { display:grid; grid-template-columns:minmax(0,1fr) minmax(140px,23%) 112px 80px; gap:16px; align-items:center }
  .group :is(h3,small) { margin-left:14px; display:block }
  @media(max-width:767px) {
    article { grid-template-columns:minmax(0,1fr) auto; gap:4px 8px }
    .counts,.status { grid-column:1/-1; margin-left:14px }
    article a { grid-area:1/2 }
  }
</style>
