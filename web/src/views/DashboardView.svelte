<script lang="ts">
  import { Plus, ArrowUpRight, HardDrive, ScanLine } from 'lucide-svelte'
  import { app, active, phase, isRemote } from '../lib/state.svelte'
  import { api, message, type Dashboard, type Shelf } from '../lib/api'
  import { bytes, timestamp } from '../lib/format'
  import LibrarySpine from '../components/LibrarySpine.svelte'
  import JobDetails from '../components/JobDetails.svelte'
  import ServerAddress from '../components/ServerAddress.svelte'
  let data = $state<Dashboard>()
  let error = $state('')
  function last(lib: Shelf) { return app.jobs.find(j => j.library_id === lib.id) }
  function failed(lib: Shelf) { return isRemote(lib) ? app.remote[lib.id]?.offline : !lib.is_available || last(lib)?.status === 'failed' }
  function rank(lib: Shelf) { return failed(lib) ? 0 : app.jobs.some(j => j.library_id === lib.id && active(j)) || lib.id in app.queued ? 1 : 2 }
  const shelf = $derived((data?.libraries ?? []).filter(l => !isRemote(l) || l.is_available).sort((a,b) => rank(a) - rank(b) || a.name.localeCompare(b.name)))
  const jobs = $derived(app.jobs.filter(j => active(j) || j.status === 'failed').slice(0,6))
  let attempt = $state(0)
  $effect(() => {
    app.revision; attempt
    let cancelled = false
    error = ''
    api.dashboard().then(result => {
      if (!cancelled) { data = result; app.ffmpeg = result.ffmpeg_available }
    }).catch(e => { if (!cancelled) error = message(e) })
    return () => { cancelled = true }
  })
</script>

<div class="page">
  {#if error}<p class="error" role="alert">{error} <button onclick={() => attempt++}>Retry</button></p>{/if}
  {#if data}
    <section class="stack">
      <div class="between">
        <div><h2>{data.server_name}</h2><p>{data.stats.artist_count} artists · {data.stats.album_count} albums · {data.stats.track_count} tracks</p></div>
        <a class="button primary" href="/libraries?add=1"><Plus size={18}/>Add library</a>
      </div>
      {#if shelf.length}
        <div class="list">
          {#each shelf as lib (lib.id)}
            {const job = $derived(last(lib))}
            {const complete = $derived(app.jobs.find(j => j.library_id === lib.id && j.status === 'completed'))}
            <article class="item shelf">
              <LibrarySpine id={lib.id} name={lib.name} kind={lib.kind}/>
              <a class="number py-3" href={'/catalog?library='+lib.id}>{lib.album_count} albums</a>
              <a class="number py-3" href={'/catalog?library='+lib.id}>{lib.track_count} tracks</a>
              <div>
                {#if isRemote(lib)}
                  {#if failed(lib)}<span class="status text-review">Peer offline · Playback unavailable</span>
                  {:else}<span class="status text-ok">Shared by peer</span>{/if}
                  <small class="block">Last sync {timestamp(app.remote[lib.id]?.synced ?? lib.last_scanned_at)}</small>
                {:else if lib.kind === 'managed' && !failed(lib)}
                  <a class="button" href={'/inbox?library='+lib.id}>Open inbox</a>
                {:else}
                  {#if failed(lib)}<span class="status text-error">{lib.is_available ? 'Scan failed' : 'Mount unavailable'}</span>
                  {:else if rank(lib) === 1}<span class="status text-accent">{job && active(job) ? phase(job) : 'Queued'}</span>
                  {:else}<span class="status text-ok">{lib.last_scanned_at ? 'Indexed' : 'Ready to scan'}</span>{/if}
                  <small class="block">Last scan {timestamp(lib.last_scanned_at)}</small>
                  {#if complete}<small>{complete.tracks_missing} missing · {complete.files_discovered - complete.files_scanned} unreadable</small>{/if}
                {/if}
              </div>
              <a class="button" href={failed(lib) ? (isRemote(lib) ? '/federation' : '/libraries?edit='+lib.id) : '/catalog?library='+lib.id}>
                {failed(lib) ? (isRemote(lib) ? 'Check peer' : 'Check mount') : 'Open catalog'}<ArrowUpRight size={16}/>
              </a>
            </article>
          {/each}
        </div>
      {:else}
        <div class="panel stack">
          <h3>Add your first music folder</h3>
          <p>Mount a folder read-only, then enter its server path when adding a library.</p>
          <code>/path/to/music:/music/rap:ro</code>
        </div>
      {/if}
    </section>
    <div class="columns">
      <section>
        <h2 class="row mb-4"><ScanLine size={20}/>Scan activity</h2>
        <div class="list">
          {#each jobs as job (job.id)}<article class="item"><JobDetails {job} link/></article>
          {:else}{#if app.jobs.length}<article class="item"><JobDetails job={app.jobs[0]} link/></article>
          {:else}<p class="item">No scans yet.</p>{/if}{/each}
        </div>
      </section>
      <section>
        <h2 class="row mb-4"><HardDrive size={20}/>Storage</h2>
        <dl class="facts border-t border-border">
          <div><dt>Indexed audio</dt><dd class="number">{bytes(data.stats.total_size_bytes)}</dd></div>
          <div><dt>Server data <code>/data</code></dt><dd class="number">{bytes(data.storage.total_data_bytes)}</dd></div>
          {#each [['Database', data.storage.db_bytes],['Artwork',data.storage.artwork_bytes],['Cache',data.storage.cache_bytes]] as item}
            <div class="pl-4 text-muted"><dt>{item[0]}</dt><dd class="number">{bytes(Number(item[1]))}</dd></div>
          {/each}
          <div><dt>Free space</dt><dd>Unknown</dd></div>
        </dl>
      </section>
    </div>
    <section class="max-w-xl"><ServerAddress/></section>
  {:else if !error}<p role="status">Loading dashboard…</p>{/if}
</div>

<style>
  .shelf { display:grid; grid-template-columns:minmax(120px,1fr) auto auto minmax(160px,1fr) auto; gap:16px; align-items:center }
  .columns { display:grid; grid-template-columns:repeat(2,minmax(0,1fr)); gap:32px }
  @media(max-width:1000px) {
    .shelf { display:flex; flex-wrap:wrap; gap:8px 16px }
    .shelf > :global(:first-child) { flex:1 0 44% }
    .shelf > .button { order:-1 }
    .shelf > :global(:first-child) { order:-2 }
    .shelf > div { flex-basis:100% }
  }
  @media(max-width:767px) { .columns { grid-template-columns:minmax(0,1fr) } }
</style>
