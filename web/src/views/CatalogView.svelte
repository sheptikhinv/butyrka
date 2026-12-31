<script lang="ts">
  import { onMount, onDestroy, untrack } from 'svelte'
  import { ChevronRight, Search, X } from 'lucide-svelte'
  import { api, message, type Artist, type Album, type Track, type Results } from '../lib/api'
  import { app, sourceName, saved, remember, restore, navigate, loadLibraries } from '../lib/state.svelte'
  import { duration } from '../lib/format'
  import LibrarySpine from '../components/LibrarySpine.svelte'
  import CoverArt from '../components/CoverArt.svelte'
  import TrackTable from '../components/TrackTable.svelte'
  const groups = ['artists','albums','tracks'] as const
  type Group = typeof groups[number]
  const pageSize = 12
  const filter = $derived(new URLSearchParams(app.query).get('library') ?? '')
  const suffix = $derived(filter ? '?library=' + filter : '')
  const kind = $derived(app.path.split('/')[2])
  const id = $derived(app.path.split('/')[3])
  let search = $state(saved()?.search ?? '')
  let composing = false
  let timer: ReturnType<typeof setTimeout>
  let request: AbortController | undefined
  let results = $state<Results>({ artists:[], albums:[], tracks:[] })
  let more = $state({ artists:false, albums:false, tracks:false })
  let artist = $state<Artist>()
  let album = $state<Album>()
  let tracks = $state<Track[]>([])
  let error = $state('')
  let loading = $state(true)
  let paging = $state<Group>()
  let retryGroup = $state<Group>()
  const discs = $derived([...new Set(tracks.map(t => t.disc_number ?? 1))].sort((a,b) => a-b))
  const empty = $derived(!results.artists.length && !results.albums.length && !results.tracks.length)
  function updated(track:Track) {
    const replace = (old:Track) => old.id === track.id ? track : old
    tracks = tracks.map(replace)
    results.tracks = results.tracks.map(replace)
    if (search.trim()) remember({ results })
  }
  function stop() {
    clearTimeout(timer)
    request?.abort()
  }
  async function load(group?:Group) {
    stop()
    request = new AbortController()
    const { signal } = request
    error = ''
    paging = group
    loading = !group
    const q = search.trim()
    try {
      if (q) {
        const limits = groups.map(g => !group || g === group ? pageSize : 0)
        const data = await api.search({ q, library_id:filter,
          artist_limit:limits[0]+1, album_limit:limits[1]+1, track_limit:limits[2]+1,
          artist_offset:group === 'artists' ? results.artists.length : 0,
          album_offset:group === 'albums' ? results.albums.length : 0,
          track_offset:group === 'tracks' ? results.tracks.length : 0
        },signal)
        if (signal.aborted) return
        function append<K extends Group>(key:K, count:number) {
          if (group && group !== key) return
          more[key] = data[key].length > count
          results[key] = [...(group ? results[key] : []), ...data[key].slice(0,count)] as Results[K]
        }
        groups.forEach((g,i) => append(g,limits[i]))
        remember({ search, results, more })
      } else if (kind === 'artist') {
        const data = await api.artist(id)
        if (signal.aborted) return
        artist = data.artist
        results = { artists:[], tracks:[], albums:data.albums.filter(a => !filter || a.library_id === filter) }
      } else if (kind === 'album') {
        const data = await api.album(id)
        if (signal.aborted) return
        album = data.album
        tracks = data.tracks
      } else {
        const data = await api.artists(filter,signal)
        if (!signal.aborted) results = { ...data,albums:[],tracks:[] }
      }
    } catch (e) {
      if (!signal.aborted) { error = message(e); retryGroup = group }
    } finally {
      if (!signal.aborted) { loading = false; paging = undefined; void restore() }
    }
  }
  function schedule(immediate = false) {
    stop()
    if (composing) return
    remember({ search, results:undefined, more:undefined })
    more = { artists:false,albums:false,tracks:false }
    loading = true
    error = ''
    if (immediate || !search.trim()) void load()
    else timer = setTimeout(() => load(),200)
  }
  function changeFilter(value:string) {
    const query = value ? '?library='+value : ''
    const term = search
    navigate('/catalog'+query)
    remember({ search:term })
  }
  function clear() {
    search = ''
    if (filter || kind) navigate('/catalog')
    else schedule(true)
  }
  onMount(() => {
    const previous = saved()
    if (app.restoring && previous?.results && previous.more) {
      results = previous.results
      more = previous.more
      loading = false
      void restore()
    } else void load()
    if (!app.libraries.length) void loadLibraries().catch(e => error = message(e))
  })
  const initialRevision = app.revision
  $effect(() => {
    if (app.revision !== initialRevision) untrack(() => { void load() })
  })
  onDestroy(stop)
</script>

{#snippet artists(items:Artist[])}
  <div class="list">
    {#each items as item (item.id)}
      <a class="artist between" id={'artist-'+item.id} href={'/catalog/artist/'+item.id+suffix}>
        <strong class="flex-1">{item.name}</strong>
        <span class="number text-muted">{item.album_count} {item.album_count === 1 ? 'album' : 'albums'}</span><ChevronRight size={16}/>
      </a>
    {/each}
  </div>
{/snippet}
{#snippet albums(items:Album[])}
  <div class="list">
    {#each items as item (item.id)}
      <a class="release row item" id={'album-'+item.id} href={'/catalog/album/'+item.id+suffix}>
        <CoverArt art={item.cover_art_id} artist={item.album_artist_name} title={item.title} size={68}/>
        <div class="flex-1 min-w-0">
          <strong>{item.title}</strong><p>{item.album_artist_name} · {item.year ?? '—'}</p>
          <LibrarySpine compact id={item.library_id}/>
        </div>
        <span class="number text-muted hidden sm:inline">{item.song_count} tracks · {duration(item.duration_ms/1000)}</span>
        <ChevronRight size={16}/>
      </a>
    {/each}
  </div>
{/snippet}

<div class="page">
  <div class="filters">
    <div class="search">
      <Search size={18}/>
      <input type="search" aria-label="Search catalog" placeholder="Search artists, releases and tracks…" value={search}
        oninput={e => { search = e.currentTarget.value; schedule() }}
        oncompositionstart={() => { composing = true; stop() }}
        oncompositionend={e => { composing = false; search = e.currentTarget.value; schedule() }}
        onkeydown={e => { if (e.key === 'Enter' && !e.isComposing && !composing) schedule(true) }}/>
      {#if search}<button class="icon" aria-label="Clear search" onclick={() => { search = ''; schedule(true) }}><X size={18}/></button>{/if}
    </div>
    <select aria-label="Filter by library" value={filter} onchange={e => changeFilter(e.currentTarget.value)}>
      <option value="">All libraries</option>
      {#each app.libraries as lib}<option value={lib.id}>{sourceName(lib)}</option>{/each}
    </select>
  </div>
  {#if kind || filter}
    <div class="between">
      <a href={'/catalog'+suffix} class="py-2.5">Artist index</a>
      {#if filter}<LibrarySpine compact id={filter}/>{/if}
    </div>
  {/if}
  {#if error}<p class="error" role="alert">{error} <button onclick={() => load(retryGroup)}>Retry</button></p>{/if}
  {#if loading}<p role="status">Loading catalog…</p>
  {:else if !error || retryGroup}
    {#if search.trim()}
      {#if empty}<div class="stack justify-items-start"><h2>No matches</h2><button onclick={clear}>Clear filters</button></div>{/if}
      {#each groups as group}
        {#if results[group].length}
          <section class="stack">
            <h2 class="capitalize">{group}</h2>
            {#if group === 'artists'}{@render artists(results.artists)}
            {:else if group === 'albums'}{@render albums(results.albums)}
            {:else}<TrackTable {updated} tracks={results.tracks} mixed/>{/if}
            {#if more[group]}<button class="justify-self-start" disabled={!!paging} onclick={() => load(group)}>{paging === group ? 'Loading…' : 'Show more '+group}</button>{/if}
          </section>
        {/if}
      {/each}
    {:else if kind === 'album' && album}
      <section class="release-header">
        <CoverArt art={album.cover_art_id} artist={album.album_artist_name} title={album.title} size={172}/>
        <div class="stack">
          {#if !filter}<LibrarySpine compact id={album.library_id}/>{/if}
          <h2 class="title">{album.title}</h2>
          {#if album.album_artist_id}<a href={'/catalog/artist/'+album.album_artist_id+suffix}>{album.album_artist_name}</a>
          {:else}<p>{album.album_artist_name}</p>{/if}
          <p>{album.year ?? '—'} · {album.song_count} tracks · <span class="data">{duration(album.duration_ms/1000)}</span>{album.genre ? ' · '+album.genre : ''}</p>
        </div>
      </section>
      {#each discs as disc}
        <section>
          {#if discs.length > 1}<h2>Disc {disc}</h2>{/if}
          <TrackTable {updated} tracks={tracks.filter(t => (t.disc_number ?? 1) === disc)}/>
        </section>
      {:else}<p>No tracks in this album.</p>{/each}
    {:else if kind === 'artist' && artist}
      <section class="stack">
        <h2 class="title">{artist.name}</h2>
        {#if results.albums.length}{@render albums(results.albums)}
        {:else}<p>No releases in this library.</p><button onclick={clear}>Clear filters</button>{/if}
      </section>
    {:else}
      <section class="stack">
        <h2>Artists</h2>
        {#if results.artists.length}{@render artists(results.artists)}
        {:else if filter}<p>No artists in this library.</p><button onclick={clear}>Clear filters</button>
        {:else}<p>Your artist index will appear after a scan. {#if app.user?.role === 'admin'}<a href="/libraries">Manage libraries</a>{:else}<a href="/inbox">Open inbox</a>{/if}</p>{/if}
      </section>
    {/if}
  {/if}
</div>

<style>
  .filters { display:grid; gap:8px; grid-template-columns:minmax(0,1fr) minmax(180px,25%) }
  .search { position:relative }
  .search :global(svg:first-child) { position:absolute; top:13px; left:12px; color:var(--ink-quiet) }
  .search input { padding-inline:40px 44px }
  .search input::-webkit-search-cancel-button { display:none }
  .search button { position:absolute; right:0; top:0 }
  .artist,.release { min-height:52px; color:var(--ink); gap:16px }
  .artist:hover,.release:hover { text-decoration:none; background:var(--surface-panel); color:var(--accent) }
  .release-header { display:flex; flex-wrap:wrap; align-items:center; gap:24px }
  .release-header > div { flex:1 1 200px; gap:8px }
  .title { font:var(--type-title) }
  @media(max-width:767px) { .filters { grid-template-columns:minmax(0,1fr) } }
</style>
