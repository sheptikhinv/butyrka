<script lang="ts">
  import { onMount, tick } from 'svelte'
  import { ArrowLeft, Check } from 'lucide-svelte'
  import { app, confirmLeave, navigate } from '../lib/state.svelte'
  import { message } from '../lib/api'
  import {
    actions, stages, getImportJob, matchImportJob, splitImportJob, saveImportDecision, applyImportJob,
    skipImportJob, deleteJobOriginals, type Candidate, type ImportJob
  } from '../lib/managed'
  import { decision, destination, keys, reviewFor, type Review } from '../lib/review'
  import LibrarySpine from '../components/LibrarySpine.svelte'
  import ImportCandidates from '../components/ImportCandidates.svelte'
  import ImportComparison from '../components/ImportComparison.svelte'
  import ImportDuplicates from '../components/ImportDuplicates.svelte'
  import Dialog from '../components/Dialog.svelte'

  let { id }:{id:string} = $props()
  let job = $state<ImportJob>()
  let review = $state<Review>()
  let busy = $state('')
  let error = $state('')
  let alert = $state<HTMLParagraphElement>()
  let notice = $state('')
  let confirmApply = $state(false)
  let more = $state(false)
  let barHeight = $state(0)
  $effect(() => {
    document.documentElement.style.setProperty('--decisions',barHeight+'px')
    return () => document.documentElement.style.removeProperty('--decisions')
  })
  let mounted = false
  let removed = $state(false)
  let applying = false
  let activeApply = $state(false)
  let timer:ReturnType<typeof setTimeout>
  let sequence = 0
  const summary = $derived(job?.summary)
  const finished = $derived(summary?.status === 'published' || summary?.status === 'skipped')
  const retry = $derived(summary?.status === 'failed' || summary?.status === 'applying')
  const resuming = $derived(retry && (!!summary?.apply_stage || summary?.status === 'applying'))
  const processing = $derived(['uploading','queued','inspecting'].includes(summary?.status ?? ''))
  const disabled = $derived(!!busy || finished || resuming || processing)
  const rows = $derived(review?.rows ?? [])
  const incoming = $derived(rows.filter(row => row.action !== 'skip'))
  const paths = $derived(rows.map(row => app.dirty && job ? destination(row,job.settings.path_template) : row.item.preview_dest_path))
  const issues = $derived(rows.map((row,i) => {
    if (row.action === 'skip') return ''
    if (row.target === null) return 'Choose a target or use original tags.'
    if (row.target >= 0 && incoming.some(other => other !== row && row.target === other.target)) return 'Repeated target'
    if (paths.some((path,j) => i !== j && path === paths[i] && rows[j].action !== 'skip')) return 'Repeated destination · Edit the tags.'
    if ([row.meta.disc_number,row.meta.track_number,row.meta.year].some(v => v != null && (!Number.isSafeInteger(v) || v < 0)))
      return 'Use whole, non-negative numbers.'
    return ''
  }))
  const blocked = $derived(!resuming && (!incoming.length || issues.some(Boolean) ||
    (!!review?.candidate?.missing_tracks_count && !review.acknowledged)))
  const changed = $derived(incoming.filter(row => keys.some(key => row.item.original_meta[key] !== row.meta[key])).length)
  const stage = $derived(summary?.apply_stage ? stages.indexOf(summary.apply_stage) : -1)
  const title = $derived(activeApply ? 'Applying…' : retry ? 'Retry import' : 'Apply import')
  const library = $derived(app.libraries.find(l => l.id === summary?.library_id))

  function install(data:ImportJob) {
    if (!mounted) return
    activeApply = data.summary.status === 'applying' && Date.now() - Date.parse(data.summary.updated_at) < 15000
    job = data
    review = reviewFor(data)
    app.dirty = false
    schedule()
  }
  function schedule() {
    clearTimeout(timer)
    if (mounted && !busy && job && ['applying','queued','uploading','matching','inspecting'].includes(job.summary.status))
      timer = setTimeout(() => refresh(),2000)
  }
  async function refresh() {
    if (!mounted || app.dirty || (busy && !applying)) return
    const seq = ++sequence
    try {
      const result = await getImportJob(id)
      if (seq === sequence && !app.dirty) install(result.job)
    } catch (e) { if (seq === sequence) { error = message(e); schedule() } }
  }
  onMount(() => {
    mounted = true
    void refresh()
    return () => { mounted = false; sequence++; clearTimeout(timer) }
  })
  function choose(candidate:Candidate | null) {
    if (!job || !review || disabled) return
    if (review.mode === 'manual' && !confirm('Replace manual edits with the selected tags?')) return
    const next = reviewFor(job,candidate)
    next.rows.forEach((row,i) => row.action = rows[i].action)
    review = next
    app.dirty = true
    notice = candidate ? '' : 'Original tags selected. Apply import to publish.'
    more = false
  }
  async function run(label:string, action:() => Promise<void>) {
    if (busy) return
    more = false
    busy = label
    error = notice = ''
    sequence++
    clearTimeout(timer)
    try { await action() }
    catch (e) {
      error = message(e)
      if (applying) await refresh()
      await tick()
      alert?.focus()
    } finally { sequence++; busy = ''; applying = false; schedule() }
  }
  async function save() {
    if (!job || !review) return
    const intended = new Map(rows.map(row => [row.item.id,row.meta]))
    const result = await saveImportDecision(id,decision(review,job.summary.decision_revision))
    install(result.job)
    if (!mounted) return
    // Optional numeric fields can be retained by the server when a value is cleared.
    if (rows.some(row => {
      const expected = intended.get(row.item.id)
      return !expected || keys.some(k => (expected[k] ?? '') !== (row.meta[k] ?? ''))
    })) throw new Error('Some tags differ from your edits. Check the saved draft before applying.')
    notice = 'Draft saved · Revision '+result.job.summary.decision_revision
  }
  function apply() {
    confirmApply = false
    void run('Applying…',async () => {
      if (!summary) return
      if (!resuming && (app.dirty || !summary.decision_revision)) {
        await save()
        if (!mounted || blocked) return
      } else {
        const current = (await getImportJob(id)).job
        if (!mounted) return
        if (current.summary.decision_revision !== summary.decision_revision ||
            current.summary.status !== summary.status || current.summary.apply_stage !== summary.apply_stage ||
            current.settings.write_tags !== job?.settings.write_tags || current.settings.path_template !== job?.settings.path_template) {
          install(current)
          notice = 'The job changed. Review its current status before continuing.'
          return
        }
      }
      applying = true
      notice = ''
      const poll = setInterval(() => { if (mounted) void refresh() },2000)
      try {
        const result = await applyImportJob(id)
        sequence++
        install(result.job)
      } finally { clearInterval(poll) }
    })
  }
  function match() {
    if (!confirmLeave()) return
    void run('Matching…',async () => {
      const result = await matchImportJob(id)
      install(result.job)
      if (mounted && result.job.candidates.length && !review?.candidate && review?.mode !== 'manual') {
        review = reviewFor(result.job,result.job.candidates[0])
        app.dirty = true
      }
    })
  }
  function split() {
    if (!confirm('Split by album artist and album? Unsaved edits and current candidates will be discarded.')) return
    void run('Splitting…',async () => {
      await splitImportJob(id)
      if (mounted) { app.dirty = false; navigate('/inbox') }
    })
  }
  function skip() {
    if (!confirm('Skip this group and discard unsaved edits? Originals stay in the inbox.')) return
    void run('Skipping…',async () => install((await skipImportJob(id)).job))
  }
  function remove() {
    if (!confirm('Permanently delete all original inbox files in this group? This cannot be undone.')) return
    void run('Deleting…',async () => {
      const result = await deleteJobOriginals(id)
      removed = result.removed_files === rows.length
      notice = 'Original files deleted · '+result.removed_files+' of '+rows.length
    })
  }
</script>

{#snippet secondary()}
  <button disabled={disabled || !job?.settings.enable_metadata_worker} onclick={match}>{summary?.error ? 'Retry matching' : 'Re-match'}</button>
  <button disabled={disabled || rows.length < 2} onclick={split}>Split folder</button>
  <button disabled={disabled} onclick={() => choose(null)}>Import as-is</button>
  <button disabled={disabled} onclick={skip}>Skip</button>
{/snippet}

<div class="page">
  <div class="between">
    <a class="row py-2.5" href="/inbox"><ArrowLeft size={16}/>Import queue</a>
    {#if summary}<LibrarySpine compact kind="managed" name={summary.library_name} id={summary.library_id}/>{/if}
  </div>
  {#if error}
    <p class="error" role="alert" bind:this={alert} tabindex="-1">{error}
      <button disabled={!!busy} onclick={() => { if (confirmLeave()) { app.dirty = false; error = ''; void refresh() } }}>Reload job</button>
    </p>
  {/if}
  {#if job && summary && review}
    <div class="between">
      <div>
        <h2 class="group-title">{summary.group_name}</h2>
        <p>{summary.uploader_username ?? 'Server'} · {summary.track_count} tracks · Revision {summary.decision_revision}</p>
      </div>
      <span class="status capitalize text-accent">{summary.status.replace('_',' ')}</span>
    </div>
    {#if summary.error}<p class="error" role="alert">{summary.error}</p>{/if}
    {#if !job.settings.enable_metadata_worker && !finished && !resuming}
      <p>Metadata matching is off. Edit manually or import the original tags.</p>
    {/if}
    {#if summary.published_album_id && summary.status === 'published'}
      <a class="button primary justify-self-start" href={'/catalog/album/'+summary.published_album_id}>Open published release</a>
    {/if}
    {#if !processing}
      <div class="comparison">
        <ImportCandidates candidates={job.candidates} selected={review.candidate?.id} {disabled} {choose}/>
        <div class="min-w-0">
          <ImportComparison bind:review {paths} {issues} library={summary.library_id} {disabled}/>
        </div>
      </div>
      {#if summary.duplicate_count}
        <ImportDuplicates bind:rows={review.rows} library={summary.library_id} {disabled}/>
      {/if}
    {/if}
    {#if summary.status === 'published' && !removed && rows.every(r => r.action !== 'skip')}
      <details>
        <summary>Original files</summary>
        <p class="mb-2">Deleting inbox files requires separate permission. Published copies stay in the library.</p>
        <button class="danger" disabled={!!busy} onclick={remove}>Delete originals</button>
      </details>
    {/if}
    <div class="decisions" bind:clientHeight={barHeight}>
      <div class="between">
        <ol aria-label="Import progress" aria-live="polite">
          {#each stages as step,i}
            <li class={{done:i <= stage}}>
              {#if i <= stage}<Check size={14}/><span class="sr-only">Complete</span>{:else}<span class="data">{i+1}</span>{/if}
              {step.replace('_',' ')}
            </li>
          {/each}
        </ol>
        <small aria-live="polite">{busy || notice || (activeApply ? 'Checking progress…' : resuming ? 'Resume this job after an interruption.' : blocked && !finished ? 'Check mappings, paths and missing tracks.' : '')}</small>
      </div>
      {#if !finished && !processing}
        <div class="between mt-2">
          <div class="wide actions">{@render secondary()}</div>
          <button class="compact" disabled={disabled} onclick={() => more = true}>More</button>
          <div class="actions">
            {#if !resuming}<button disabled={disabled || !app.dirty} onclick={() => run('Saving…',save)}>Save draft</button>{/if}
            <button class="primary" disabled={!!busy || blocked || activeApply} onclick={() => confirmApply = true}>{title}</button>
          </div>
        </div>
      {/if}
    </div>
  {:else if !error}<p role="status">Loading import…</p>{/if}
</div>

{#if more}
  <Dialog title="Review actions" close={() => more = false}>
    <div class="stack">{@render secondary()}</div>
  </Dialog>
{/if}
{#if confirmApply && job && summary}
  <Dialog {title} close={() => confirmApply = false}>
    <div class="stack">
      <LibrarySpine kind="managed" name={summary.library_name}/>
      <p>{incoming.length} files · {changed} with metadata changes · Tag writing {job.settings.write_tags ? 'on' : 'off'}</p>
      <p>Destination · <code>{library?.root_path || summary.library_name}</code></p>
      <ul class="list max-h-56 overflow-auto">
        {#each rows as row,i}
          <li class="item">
            <code>{row.action === 'skip' ? row.item.relative_path : paths[i]}</code>
            {#if row.item.duplicate_kind !== 'none'}<p>{actions[row.action]}</p>{/if}
          </li>
        {/each}
      </ul>
      <p>{resuming ? 'Resume from the last confirmed step using the same files.' : 'Originals stay in the inbox. The release becomes visible after publication.'}</p>
      <div class="actions"><button onclick={() => confirmApply = false}>Cancel</button><button class="primary" onclick={apply}>{title}</button></div>
    </div>
  </Dialog>
{/if}
<style>
  .group-title { font:var(--type-title) }
  .comparison { display:grid; grid-template-columns:256px minmax(0,1fr); gap:32px }
  .decisions { position:sticky; bottom:var(--dock,48px); z-index:1; padding:12px var(--gutter); margin-inline:calc(-1 * var(--gutter)); background:var(--surface-panel); border-top:1px solid var(--border-control) }
  ol,li { display:flex; align-items:center; gap:6px; flex-wrap:wrap }
  ol { gap:16px; color:var(--ink-quiet); font:var(--type-label); text-transform:capitalize }
  .done { color:var(--status-ok) }
  .compact { display:none }
  @media(max-width:1199px) { .comparison { grid-template-columns:minmax(0,1fr) } }
  @media(max-width:899px) { .compact { display:flex } .wide { display:none } }
  @media(max-width:480px) {
    .decisions button { padding-inline:8px }
    ol { gap:4px 10px; font-size:.8rem }
    li { gap:3px }
  }
</style>
