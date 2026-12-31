<script lang="ts">
  import { getManagedSettings, updateManagedSettings, type LibrarySettings } from '../lib/managed'
  import ManagedSettings from './ManagedSettings.svelte'
  import { onMount, untrack } from 'svelte'
  import { api, message, type Library, type Mount } from '../lib/api'
  import { app, queued } from '../lib/state.svelte'
  import { Check, FolderSearch } from 'lucide-svelte'
  let { library, done, cancel, busy = $bindable(false), rescan = false }: { busy?: boolean; rescan?: boolean; library?: Library; done: (id:string) => void; cancel: () => void } = $props()
  let name = $state(untrack(() => library?.name ?? ''))
  let path = $state(untrack(() => library?.root_path ?? ''))
  let kind = $state<'managed'|'external'>(untrack(() => library?.kind === 'managed' ? 'managed' : 'external'))
  let savedId = $state(untrack(() => library?.id))
  let settings = $state<LibrarySettings>({
    inbox_path:'', path_template:'{album_artist}/{year} - {album}/{track} - {title}.{ext}',
    write_tags:false, enable_metadata_worker:false, enable_chroma:false, auto_accept_max_distance:null
  })
  let ready = $state(untrack(() => !library || kind !== 'managed'))
  async function load() {
    if (!library || ready) return
    error = ''
    try {
      const { settings:{library_id, updated_at, ...values} } = await getManagedSettings(library.id)
      settings = values
      ready = true
    } catch (e) { error = message(e) }
  }
  onMount(() => { void load() })
  let mount = $state<Mount>()
  let error = $state('')
  let input: HTMLInputElement
  const conflicts = $derived(mount?.overlaps.filter(l => l.id !== savedId) ?? [])
  const valid = $derived(mount?.readable && mount.canonical_path && !conflicts.length)
  async function check() {
    busy = true
    error = ''
    mount = undefined
    try {
      mount = await api.checkPath(path)
      if (!mount.exists) error = 'Directory not found. Check the mount and path.'
      else if (!mount.is_dir) error = 'Choose a directory, not a file.'
      else if (!mount.readable || !mount.canonical_path) error = 'The server cannot read this directory.'
      else if (conflicts.length) error = 'This directory overlaps ' + conflicts.map(l => l.name + ' (' + l.root_path + ')').join(', ') + '.'
    } catch (e) { error = message(e) }
    finally { busy = false; if (error) input.focus() }
  }
  async function submit(event: SubmitEvent) {
    event.preventDefault()
    if (busy) return
    if (!valid) return check()
    busy = true
    error = ''
    try {
      const body = { name:name.trim(), root_path:path.trim() }
      const inbox = settings.inbox_path?.trim()
      if (kind === 'managed' && inbox) {
        const checked = await api.checkPath(inbox)
        const dest = mount!.canonical_path!.replace(/\/+$/, '') + '/'
        const source = (checked.canonical_path || inbox).replace(/\/+$/, '') + '/'
        if (checked.overlaps.length || dest.startsWith(source) || source.startsWith(dest))
          throw new Error('Choose an inbox outside all library folders.')
        if (checked.exists && !checked.readable) throw new Error('The server cannot read this inbox.')
      }
      const result = savedId ? await api.updateLibrary(savedId, body)
        : await api.createLibrary({ ...body, kind, scan_now:kind === 'external' })
      savedId = result.library.id
      if (kind === 'managed') {
        const response = await updateManagedSettings(savedId, settings)
        if (settings.auto_accept_max_distance === null && response.settings.auto_accept_max_distance !== null) {
          settings.auto_accept_max_distance = response.settings.auto_accept_max_distance
          throw new Error('The server kept automatic acceptance enabled. Check the threshold before importing.')
        }
      } else if (!library) queued(savedId)
      app.dirty = false
      done(result.library.id)
    } catch (e) { error = message(e); input.focus() }
    finally { busy = false }
  }
</script>

<form onsubmit={submit} oninput={() => app.dirty = true}>
  {#if !savedId}
    <label>Library type<select bind:value={kind} disabled={busy}>
      <option value="external">External · read-only</option><option value="managed">Managed</option>
    </select></label>
  {:else if !library}<p>Library created. Finish saving its settings.</p>{/if}
  <label>Library name<input required bind:value={name} placeholder="Rap" disabled={busy}/></label>
  <label>{kind === 'managed' ? 'Writable destination' : 'Server directory'}
    <input bind:this={input} required bind:value={path} placeholder="/music/rap" readonly={busy}
      oninput={() => { mount = undefined; error = '' }} aria-invalid={!!error} aria-describedby="mount-help mount-error"/>
  </label>
  <p id="mount-help">{kind === 'managed' ? 'Choose a directory the server can write to. The path check verifies read access and overlaps.' : 'Enter a folder the server can read. In a container, use the path inside the container. A read-only mount works.'}</p>
  {#if mount?.canonical_path}
    <div><span class="badge">{#if valid}<Check size={16}/>Readable · {/if}Resolved directory</span><code class="block">{mount.canonical_path}</code></div>
  {/if}
  {#if kind === 'managed'}
    {#if ready}<ManagedSettings bind:settings root={path} {busy}/>
    {:else if error}<button type="button" onclick={load}>Retry settings</button>
    {:else}<p role="status">Loading settings…</p>{/if}
  {/if}
  {#if error}<p id="mount-error" role="alert" class="error">{error}</p>{/if}
  <div class="actions">
    <button type="button" disabled={busy} onclick={cancel}>Cancel</button>
    <button class="primary" disabled={busy || !ready || !path.trim() || (kind === 'managed' && !settings.path_template.trim()) || !name.trim()}>
      {#if busy}Working…{:else if valid}{kind === 'managed' || (library && !rescan) ? 'Save changes' : 'Save and scan'}
      {:else}<FolderSearch size={18}/>{error ? 'Check again' : 'Check path'}{/if}
    </button>
  </div>
</form>
