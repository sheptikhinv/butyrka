<script lang="ts">
  import { message } from '../lib/api'
  import { previewTemplate, type LibrarySettings } from '../lib/managed'
  let { settings = $bindable(), root, busy }: { settings:LibrarySettings; root:string; busy:boolean } = $props()
  let sample = $state('')
  let error = $state('')
  $effect(() => {
    const path_template = settings.path_template.trim()
    sample = error = ''
    const controller = new AbortController()
    const timer = setTimeout(async () => {
      try { sample = (await previewTemplate({ path_template }, controller.signal)).preview_path }
      catch (e) { if (!controller.signal.aborted) error = message(e) }
    }, 200)
    return () => { clearTimeout(timer); controller.abort() }
  })
</script>

<fieldset class="stack" disabled={busy}>
  <label>Inbox path
    <input bind:value={settings.inbox_path} placeholder="Use the server inbox"/>
    <small>Keep this writable folder separate from the destination.</small>
  </label>
  <div>
    <label>Path template<input required bind:value={settings.path_template}/></label>
    <small>{'{album_artist} {artist} {album} {year} {disc} {track} {title} {ext}'}</small>
  </div>
  <div aria-live="polite">
    <strong>Sample path</strong>
    {#if error}<p class="error">{error}</p>
    {:else}<code class="block">{sample ? (root.trim().replace(/\/+$/, '') + '/' + sample) : 'Rendering…'}</code>{/if}
  </div>
  <div>
    <label class="check"><input type="checkbox" role="switch" bind:checked={settings.write_tags}/>Write tags to files</label>
    <small>Writes to imported copies only. Originals stay in the inbox.</small>
    <label class="check"><input type="checkbox" role="switch" bind:checked={settings.enable_metadata_worker}/>Enable metadata worker</label>
    <small>Matching may send titles, credits and durations to MusicBrainz. Manual review works offline.</small>
    <label class="check"><input type="checkbox" role="switch" bind:checked={settings.enable_chroma}/>Enable Chromaprint/AcoustID</label>
    <small>The worker may send audio fingerprints and durations to AcoustID.</small>
    <label class="check"><input type="checkbox" role="switch" checked={settings.auto_accept_max_distance !== null}
      onchange={e => settings.auto_accept_max_distance = e.currentTarget.checked ? 0 : null}/>Auto-accept strong matches</label>
    {#if settings.auto_accept_max_distance !== null}
      <label>Auto-accept max distance<input type="number" required min="0" step="any" bind:value={settings.auto_accept_max_distance}/></label>
      <small>Lower is a closer match. Ambiguous releases and duplicates still require review.</small>
    {/if}
  </div>
</fieldset>
