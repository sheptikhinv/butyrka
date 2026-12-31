<script lang="ts">
  import { onDestroy } from 'svelte'
  import { Upload, X } from 'lucide-svelte'
  import { app } from '../lib/state.svelte'
  import { message } from '../lib/api'
  import { bytes } from '../lib/format'
  import { uploadManagedBatch, type ImportSummary } from '../lib/managed'

  let { library, busy = $bindable(), complete }: {
    library:string; busy:boolean; complete:(job:ImportSummary) => void
  } = $props()
  type Entry = { id:number; file:File; name:string; failed:boolean; sent:number }
  const accept = '.mp3,.flac,.ogg,.opus,.m4a,.aac,.wav,.aiff,.wv,.mpc,.ape,.wma'
  const limit = 512 * 1024 * 1024
  const controller = new AbortController()
  let counter = 0
  let picker:HTMLInputElement
  let group = $state('')
  let dragging = $state(false)
  let files = $state<Entry[]>([])
  let error = $state('')
  const total = $derived(files.reduce((sum, entry) => sum + entry.file.size, 0))
  function validate(entry:Entry) {
    if (!entry.file.size) return 'Empty file'
    if (!accept.split(',').includes(entry.name.slice(entry.name.lastIndexOf('.')).toLowerCase())) return 'Unsupported audio format'
    if (files.some(f => f.name === entry.name && f.id < entry.id)) return 'Repeated file name'
    if (entry.file.size >= limit) return 'Exceeds 512 MiB'
    return ''
  }
  function add(list:FileList | null) {
    if (!list || busy) return
    for (const file of list) {
      files.push({ id:++counter, file, name:file.webkitRelativePath || file.name, failed:false, sent:0 })
    }
    app.dirty = !!files.length
  }
  function remove(ids:number[]) {
    files = files.filter(f => !ids.includes(f.id))
    app.dirty = !!files.length
    if (!files.length) error = group = ''
  }
  async function send(batch:Entry[]) {
    if (busy || !library || !batch.length) return
    busy = true
    error = ''
    const size = batch.reduce((sum,f) => sum + f.file.size, 0)
    for (const f of batch) { f.sent = 0; f.failed = false }
    try {
      const { job } = await uploadManagedBatch(library, batch.map(f => f.file), group, fraction => {
        // Multipart parts are transmitted in order. Exclude estimated header overhead.
        let left = Math.round(fraction * size)
        for (const f of batch) {
          f.sent = Math.min(f.file.size, Math.max(left,0))
          left -= f.file.size
        }
      }, controller.signal)
      if (controller.signal.aborted) return
      remove(batch.map(f => f.id))
      complete(job.summary)
    } catch (e) {
      error = message(e)
      for (const f of batch) f.failed = true
    } finally { busy = false }
  }
  onDestroy(() => controller.abort())
</script>

<div class="stack">
  <input hidden type="file" multiple {accept} bind:this={picker} onchange={() => { add(picker.files); picker.value = '' }}/>
  <button class={['drop',{dragging}]} disabled={busy || !library} onclick={() => picker.click()}
    ondragover={e => { e.preventDefault(); dragging = true }} ondragleave={() => dragging = false}
    ondrop={e => { e.preventDefault(); dragging = false; add(e.dataTransfer?.files ?? null) }}>
    <Upload size={20}/>Drop audio here or choose files
  </button>
  {#if files.length}
    <label>Group name (optional)<input disabled={busy} bind:value={group} placeholder="Use album tags"/></label>
    <ul class="list">
      {#each files as entry (entry.id)}
        {const issue = $derived(validate(entry))}
        <li class="row py-1">
          <div class="flex-1 min-w-0">
            <strong>{entry.name}</strong>
            {#if issue}<p class="error">{issue}</p>
            {:else if busy || entry.failed}
              <progress class="block w-full" aria-label={'Transferred · '+entry.name} value={entry.sent} max={entry.file.size}></progress>
            {/if}
          </div>
          <span class="number">{bytes(entry.file.size)}</span>
          {#if entry.failed && !issue}<button disabled={busy} onclick={() => send([entry])} aria-label={'Retry '+entry.name}>Retry</button>{/if}
          <button class="icon" aria-label={'Remove '+entry.name} disabled={busy} onclick={() => remove([entry.id])}><X size={16}/></button>
        </li>
      {/each}
    </ul>
    {#if total >= limit}<p class="error">Keep each batch under 512 MiB.</p>{/if}
    {#if error}<p role="alert" class="error">{error} Retry a file separately or resend the group.</p>{/if}
    <div class="between">
      <small>Leaving interrupts unfinished transfers. Wait for the server to confirm the group.</small>
      <button class="primary" disabled={busy || !library || total >= limit || files.some(validate)} onclick={() => send(files)}>
        {busy ? files.every(f => f.sent === f.file.size) ? 'Inspecting…' : 'Uploading…' : 'Upload · '+bytes(total)}
      </button>
    </div>
  {/if}
</div>

<style>
  .drop { border:1px dashed var(--border-control); min-height:94px; background:var(--surface-panel); font-size:1rem }
  .drop.dragging { border-color:var(--accent); background:var(--surface-selected) }
  .drop :global(svg) { color:var(--source-managed) }
</style>
