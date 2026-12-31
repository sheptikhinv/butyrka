<script lang="ts">
  import { untrack } from 'svelte'
  import { api, message, type Library, type Mount } from '../lib/api'
  import { app, queued } from '../lib/state.svelte'
  import { Check, FolderSearch } from 'lucide-svelte'
  let { library, done, cancel, busy = $bindable(false), rescan = false }: { busy?: boolean; rescan?: boolean; library?: Library; done: (id:string) => void; cancel: () => void } = $props()
  let name = $state(untrack(() => library?.name ?? ''))
  let path = $state(untrack(() => library?.root_path ?? ''))
  let mount = $state<Mount>()
  let error = $state('')
  let input: HTMLInputElement
  const conflicts = $derived(mount?.overlaps.filter(l => l.id !== library?.id) ?? [])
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
      const result = library ? await api.updateLibrary(library.id, body)
        : await api.createLibrary({ ...body, kind:'external', scan_now:true })
      if (!library) queued(result.library.id)
      app.dirty = false
      done(result.library.id)
    } catch (e) { error = message(e); input.focus() }
    finally { busy = false }
  }
</script>

<form onsubmit={submit} oninput={() => app.dirty = true}>
  <label>Library name<input required bind:value={name} placeholder="Rap" disabled={busy}/></label>
  <label>Server directory
    <input bind:this={input} required bind:value={path} placeholder="/music/rap" readonly={busy}
      oninput={() => { mount = undefined; error = '' }} aria-invalid={!!error} aria-describedby="mount-help mount-error"/>
  </label>
  <p id="mount-help">Enter a folder the server can read. In a container, use the path inside the container. A read-only mount works.</p>
  {#if mount?.canonical_path}
    <div><span class="badge">{#if valid}<Check size={16}/>Readable · {/if}Resolved directory</span><code class="block">{mount.canonical_path}</code></div>
  {/if}
  {#if error}<p id="mount-error" role="alert" class="error">{error}</p>{/if}
  <div class="actions">
    <button type="button" disabled={busy} onclick={cancel}>Cancel</button>
    <button class="primary" disabled={busy || !path.trim() || !name.trim()}>
      {#if busy}Working…{:else if valid}{library && !rescan ? 'Save changes' : 'Save and scan'}
      {:else}<FolderSearch size={18}/>{error ? 'Check again' : 'Check path'}{/if}
    </button>
  </div>
</form>
