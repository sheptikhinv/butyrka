<script lang="ts">
  import { Copy, Check } from 'lucide-svelte'
  let result = $state('')
  async function copy() {
    try { await navigator.clipboard.writeText(location.origin); result = 'Copied' }
    catch { result = 'Select the address and copy it manually.' }
  }
</script>

<div class="stack">
  <h2>Connect a Subsonic player</h2>
  <p>Choose Subsonic in your music player. Enter this server address, then sign in with your Butyrka username and password.</p>
  <div class="input-row">
    <input aria-label="Server address" readonly value={location.origin} onclick={e => e.currentTarget.select()}/>
    <button onclick={copy}>{#if result === 'Copied'}<Check size={18}/>{:else}<Copy size={18}/>{/if}Copy</button>
  </div>
  {#if result}<small role="status">{result}</small>{/if}
</div>
