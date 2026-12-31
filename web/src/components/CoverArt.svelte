<script lang="ts">
  import { api } from '../lib/api'
  let { art, artist, title, size = 56 }: { art?: string | null; artist: string; title: string; size?: number } = $props()
  let failed = $state<string | null>()
</script>

<span class="sleeve" style:width={size + 'px'} aria-hidden="true">
  {#if art && failed !== art}
    <img src={api.artwork(art, size * 2)} alt="" loading="lazy" onerror={() => failed = art} />
  {:else}
    <span class="typeset"><strong>{artist}</strong><span>{title}</span></span>
  {/if}
</span>

<style>
  .sleeve { aspect-ratio:1; display:block; flex:none; max-width:100%; overflow:hidden; background:var(--surface-selected); border-radius:var(--radius-cover); container-type:inline-size }
  img { width:100%; height:100%; object-fit:contain; background:var(--surface-panel) }
  .typeset { display:flex; flex-direction:column; justify-content:space-between; height:100%; padding:8%; font:600 13cqw/1.14 var(--font-display) }
  strong { font:700 10cqw/1.1 var(--font-ui); color:var(--accent) }
  .typeset > * { display:-webkit-box; -webkit-box-orient:vertical; line-clamp:3; -webkit-line-clamp:3; overflow:hidden }
</style>
