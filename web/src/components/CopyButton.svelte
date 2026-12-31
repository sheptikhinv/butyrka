<script lang="ts">
  import { Check, Copy } from 'lucide-svelte'
  let { value, label }: { value: string; label: string } = $props()
  let result = $state('')
  async function copy() {
    try {
      await navigator.clipboard.writeText(value)
      result = 'Copied'
    } catch { result = 'Select the text and copy it manually.' }
  }
</script>

<div class="row flex-wrap">
  <button type="button" aria-label={label} onclick={copy}>
    {#if result === 'Copied'}<Check size={16}/>Copied{:else}<Copy size={16}/>{label}{/if}
  </button>
  <small role="status" class={{ 'sr-only': result === 'Copied' }}>{result}</small>
</div>
