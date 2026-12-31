<script lang="ts">
  import { Eye, EyeOff } from 'lucide-svelte'
  let { login=false, optional=false, error }: { login?:boolean; optional?:boolean; error?:string } = $props()
  let visible = $state(false)
  const id = $props.id()
</script>

<div>
  <label for={id}>{optional ? 'New password (optional)' : 'Password'}</label>
  <div class="input-row mt-1.5">
    <input {id} type={visible ? 'text' : 'password'} name="password" required={!optional} minlength={login ? undefined : 6}
      autocomplete={login ? 'current-password' : 'new-password'} aria-describedby={error}/>
    <button type="button" class="icon" aria-label={visible ? 'Hide password' : 'Show password'} onclick={() => visible = !visible}>
      {#if visible}<EyeOff size={18}/>{:else}<Eye size={18}/>{/if}
    </button>
  </div>
  {#if !login}<small>Use at least 6 characters.</small>{/if}
</div>
