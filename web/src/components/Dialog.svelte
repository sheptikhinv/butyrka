<script lang="ts">
  import { onMount, type Snippet } from 'svelte'
  import { X } from 'lucide-svelte'
  let { title, close, drawer = false, wide = false, busy = false, children }: {
    title: string; close: () => void; drawer?: boolean; wide?: boolean; busy?: boolean; children: Snippet
  } = $props()
  let dialog: HTMLDialogElement
  const heading = $props.id()
  onMount(() => {
    const opener = document.activeElement
    dialog.showModal()
    return () => {
      dialog.close()
      if (opener instanceof HTMLElement && opener.isConnected) opener.focus({ preventScroll:true })
    }
  })
</script>

<dialog bind:this={dialog} aria-labelledby={heading} class={{ drawer, wide }}
  oncancel={e => { e.preventDefault(); if (!busy) close() }}>
  <div class="between mb-4">
    <h2 class="flex-1" id={heading}>{title}</h2>
    <button class="icon" aria-label="Close" onclick={close} disabled={busy}><X size={20}/></button>
  </div>
  {@render children()}
</dialog>

<style>
  dialog { margin:auto; padding:24px; width:min(520px,calc(100% - 24px)); max-width:100%; max-height:calc(100dvh - 24px); background:var(--surface-raised); border:1px solid var(--border); color:var(--ink); border-radius:var(--radius-dialog); overscroll-behavior:contain }
  .wide { width:min(560px,calc(100% - 24px)) }
  dialog::backdrop { background:rgb(0 0 0 / 58%) }
  .drawer { margin:0 0 0 auto; max-height:none; height:100dvh; border-radius:0; padding-bottom:calc(24px + env(safe-area-inset-bottom)); animation:enter var(--motion-panel) var(--ease-out) }
  @keyframes enter { from { opacity:0; transform:translateX(8px) } }
  @media(max-width:480px) { dialog { padding:16px } }
</style>
