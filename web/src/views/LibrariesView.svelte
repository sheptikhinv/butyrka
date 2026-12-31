<script lang="ts">
  import { onMount } from 'svelte'
  import { Plus, Pencil, Trash2, ScanLine } from 'lucide-svelte'
  import { api, message, type Shelf } from '../lib/api'
  import { app, active, isRemote, confirmLeave, loadLibraries, queued, showJobs, player, closePlayer } from '../lib/state.svelte'
  import { timestamp } from '../lib/format'
  import LibrarySpine from '../components/LibrarySpine.svelte'
  import LibraryForm from '../components/LibraryForm.svelte'
  import JobDetails from '../components/JobDetails.svelte'
  import AccessMatrix from '../components/AccessMatrix.svelte'
  import Dialog from '../components/Dialog.svelte'
  let mounted = false
  let ready = $state(false)
  let error = $state('')
  let dialog = $state<'edit'|'delete'|null>(null)
  let target = $state<Shelf>()
  let saving = $state(false)
  let scanning = $state<string[]>([])
  let actionError = $state('')
  const params = $derived(new URLSearchParams(app.query))
  const selected = $derived(app.jobs.find(j => j.id === params.get('job')))
  async function load(open = false) {
    error = ''
    try {
      await loadLibraries()
      if (!mounted) return
      ready = true
      if (open) {
        const lib = app.libraries.find(l => l.id === params.get('edit'))
        if (lib && !isRemote(lib)) edit(lib)
        else if (params.has('add')) edit()
      }
    } catch (e) { error = message(e) }
  }
  onMount(() => {
    mounted = true
    void load(true)
    return () => { mounted = false }
  })
  function edit(lib?:Shelf, remove = false) {
    if (!confirmLeave()) return
    if (app.dirty) { app.dirty = false; matrixVersion++ }
    target = lib
    actionError = ''
    dialog = remove ? 'delete' : 'edit'
  }
  function needsRescan(lib: Shelf) {
    return lib.kind !== 'managed' && (!lib.is_available || app.jobs.find(j => j.library_id === lib.id)?.status === 'failed')
  }
  let matrixVersion = $state(0)
  function close() {
    if (!confirmLeave()) return
    app.dirty = false
    dialog = null
    if (params.has('edit') || params.has('add')) {
      history.replaceState(history.state, '', '/libraries')
      app.query = ''
    }
  }
  async function done(id?:string) {
    const rescan = id && target && needsRescan(target)
    close()
    await load()
    if (rescan && id) await scan(id)
    matrixVersion++
  }
  async function remove() {
    if (!target || saving) return
    saving = true
    try {
      await api.deleteLibrary(target.id)
      if (player.track?.library_id === target.id) closePlayer()
      await done()
    } catch (e) { actionError = message(e) }
    finally { saving = false }
  }
  async function scan(id:string) {
    if (scanning.includes(id) || id in app.queued) return
    scanning.push(id)
    error = ''
    try { await api.scan(id); queued(id) }
    catch (e) { error = message(e) }
    finally { scanning = scanning.filter(l => l !== id) }
  }
</script>

<div class="page">
  <section class="stack">
    <div class="between">
      <h2>Music libraries</h2>
      <button class="primary" onclick={() => edit()}><Plus size={18}/>Add library</button>
    </div>
    {#if error}<p class="error" role="alert">{error} <button onclick={() => load()}>Retry</button></p>{/if}
    {#if selected}<div class="panel"><JobDetails job={selected}/></div>{/if}
    {#if ready}
      <div class="list">
        {#each app.libraries as lib (lib.id)}
          {const job = $derived(app.jobs.find(j => j.library_id === lib.id && active(j)) ?? app.jobs.find(j => j.library_id === lib.id))}
          {const running = $derived(job && active(job))}
          {const pending = $derived(lib.id in app.queued || scanning.includes(lib.id))}
          <article class="item stack">
            <div class="between">
              <LibrarySpine id={lib.id}/>
              {#if isRemote(lib)}
                <div class="actions">
                  <a class="button" href={'/catalog?library='+lib.id}>Open catalog</a>
                  <a class="button" href="/federation">Manage peer</a>
                </div>
              {:else}
                <div class="actions">
                  {#if lib.kind === 'managed'}
                    <a class="button" href={'/inbox?library='+lib.id}>Open inbox</a>
                  {:else if running && job}
                    <button onclick={() => showJobs(job.id)}>View scan</button>
                  {:else}
                    <button disabled={pending} onclick={() => scan(lib.id)}><ScanLine size={17}/>{pending ? 'Queued' : lib.last_scanned_at ? 'Rescan' : 'Scan'}</button>
                  {/if}
                  <button class="icon" aria-label={'Edit '+lib.name} onclick={() => edit(lib)} disabled={running || pending}><Pencil size={17}/></button>
                  <button class="icon danger" aria-label={'Delete '+lib.name} onclick={() => edit(lib,true)} disabled={running || pending}><Trash2 size={17}/></button>
                </div>
              {/if}
            </div>
            <div class="ml-3.5">
              <p>{lib.album_count} albums · {lib.track_count} tracks</p>
              {#if isRemote(lib)}
                <small>Last sync {timestamp(app.remote[lib.id]?.synced ?? lib.last_scanned_at)}</small>
                {#if app.remote[lib.id]?.offline}<p class="status text-review">Peer offline · Playback unavailable</p>{/if}
              {:else}
                <code class="block">{lib.root_path ?? '—'}</code>
                {#if lib.kind !== 'managed'}<small>Last successful scan {timestamp(lib.last_scanned_at)}</small>{/if}
                {#if !lib.is_available || job?.status === 'failed'}
                  <div class="between mt-2"><span class="status text-error">{lib.is_available ? 'Scan failed' : 'Mount unavailable'}</span>
                    <button onclick={() => edit(lib)}>Check again</button></div>
                {/if}
                {#if job}<div class="mt-3 border-t border-border pt-3"><JobDetails {job}/></div>{/if}
              {/if}
            </div>
          </article>
        {:else}<p class="item">Add an external folder or a managed library to get started.</p>{/each}
      </div>
      {#if app.libraries.some(lib => lib.kind === 'external')}<small>Rescans skip unchanged files. You can leave this page while a scan runs.</small>{/if}
    {/if}
  </section>
  {#if ready && app.libraries.length}{#key matrixVersion}<AccessMatrix/>{/key}{/if}
</div>
{#if dialog}
  <Dialog title={dialog === 'delete' ? 'Delete library' : target ? 'Edit library' : 'Add library'} {close} busy={saving}>
    {#if dialog === 'delete'}
      <div class="stack">
        <p>Remove {target?.name} and its catalog entries? Files on disk will stay in place.</p>
        {#if actionError}<p class="error" role="alert">{actionError}</p>{/if}
        <div class="actions"><button disabled={saving} onclick={close}>Cancel</button><button class="danger" disabled={saving} onclick={remove}>Delete library</button></div>
      </div>
    {:else}<LibraryForm library={target} rescan={target && needsRescan(target)} bind:busy={saving} {done} cancel={close}/>{/if}
  </Dialog>
{/if}
