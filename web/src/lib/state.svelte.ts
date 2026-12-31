import { getManagedSettings, managedItemStreamUrl, type ImportItem, type ImportStatus } from './managed'
import { tick } from 'svelte'
import type { PeerDetails, Results } from './api'
import { api, ApiError, message, resetSession, type User, type Setup, type Session, type Job, type Shelf, type Track } from './api'

export const pages = ['dashboard', 'libraries', 'catalog', 'accounts', 'federation', 'inbox'] as const
export const canVisit = (page:string) => app.user?.role === 'admin' || (app.user?.role === 'curator' && ['inbox','catalog'].includes(page))
const authorized = (path: string) => /^\/(dashboard|libraries|accounts|federation|inbox(\/[\w-]+)?|catalog(\/(artist|album)\/[\w-]+)?)$/.test(path)
let requested = authorized(location.pathname) ? location.pathname + location.search : '/dashboard'
export const app = $state({
  server: null as Setup | null, user: null as User | null, loading: true, problem: '', notice: '',
  path: location.pathname, query: location.search, ffmpeg: false,
  remote: {} as Record<string, { name: string; offline: boolean; synced: string | null }>,
  curatable: [] as string[], libraries: [] as Shelf[], jobs: [] as Job[], queued: {} as Record<string, string>,
  jobsOpen: false, selectedJob: '', refreshed: '', stale: '', announcement: '', revision: 0,
  dirty: false, restoring: false
})
export function libraryName(id: string) {
  return app.libraries.find(l => l.id === id)?.name ?? 'Unknown library'
}
export function active(job: Job) { return job.status === 'running' || job.status === 'queued' }
export function phase(job: Job) {
  if (job.status === 'running') return job.files_discovered ? 'Reading tags' : 'Discovering'
  return job.status[0].toUpperCase() + job.status.slice(1)
}
export function showJobs(id = '') {
  app.selectedJob = id
  app.jobsOpen = true
}

export function focusHeading() {
  document.querySelector<HTMLElement>('h1')?.focus({ preventScroll: true })
}
export function confirmLeave() {
  return !app.dirty || confirm('Discard unsaved changes?')
}
const positions = new Map<string, { y: number; inbox?: { library:string; status:ImportStatus | '' }; focus?: string; search?: string; results?: Results; more?: Record<keyof Results, boolean> }>()
let nextEntry = 0
let entry = String(++nextEntry)
export function saved() { return positions.get(entry) }
export function remember(fields: Partial<NonNullable<ReturnType<typeof saved>>>) {
  positions.set(entry, { y: scrollY, ...saved(), ...fields })
  if (positions.size > 50) positions.delete(positions.keys().next().value!)
}
export async function restore() {
  const key = entry
  await tick()
  if (key !== entry || !app.restoring) return
  const snapshot = saved()
  if (snapshot?.focus) document.getElementById(snapshot.focus)?.focus({ preventScroll: true })
  scrollTo(0, snapshot?.y ?? 0)
  app.restoring = false
}
export function navigate(to: string, replace = false, pop = false) {
  if (!replace && to === app.path + app.query) {
    app.jobsOpen = false
    focusHeading()
    scrollTo(0,0)
    return
  }
  if (!replace && !confirmLeave()) return
  app.dirty = false
  if (!replace) remember({ y:scrollY, focus: document.activeElement?.id })
  const dest = new URL(to, location.origin)
  const path = app.server?.needs_setup ? '/setup'
    : !app.user || app.user.role === 'listener' ? '/login'
    : app.user.role === 'curator' && (!authorized(dest.pathname) || !canVisit(dest.pathname.split('/')[1])) ? '/inbox'
    : authorized(dest.pathname) || (dest.pathname === '/setup' && app.path === '/setup') ? dest.pathname : '/dashboard'
  const params = new URLSearchParams()
  for (const key of ['library','job','add','edit','access','tab']) {
    const value = dest.searchParams.get(key)
    if (authorized(path) && value && /^[\w-]+$/.test(value)) params.set(key, value)
  }
  const query = params.size ? '?' + params : ''
  entry = pop && history.state?.key ? history.state.key : String(++nextEntry)
  history[replace ? 'replaceState' : 'pushState']({ key: entry }, '', path + query)
  app.restoring = pop
  app.jobsOpen = false
  app.path = path
  app.query = query
  document.title = (path.split('/')[1] || 'Butyrka').replace(/^./, c => c.toUpperCase()) + ' · Butyrka'
  void tick().then(() => {
    focusHeading()
    if (!pop) scrollTo(0, 0)
    else if (!path.startsWith('/catalog') && path !== '/inbox') void restore()
  })
}
export function follow(event: MouseEvent) {
  if (event.defaultPrevented || event.button || event.metaKey || event.ctrlKey || event.shiftKey || event.altKey) return
  const link = (event.target as Element).closest('a')
  if (!link || link.target || link.origin !== location.origin || link.hash || !authorized(link.pathname)) return
  event.preventDefault()
  navigate(link.pathname + link.search)
}
export function back() {
  if (!confirmLeave()) {
    history.pushState({ key: entry }, '', app.path + app.query)
    return
  }
  remember({ y:scrollY })
  navigate(location.pathname + location.search, true, true)
}

let timer: ReturnType<typeof setTimeout>
let sequence = 0
export async function refreshJobs() {
  if (!app.user || app.user.role === 'listener') return
  const seq = ++sequence
  clearTimeout(timer)
  try {
    if (app.user.role === 'curator') {
      await loadLibraries()
      if (seq === sequence) {
        app.refreshed = new Date().toISOString()
        app.stale = ''
      }
      return
    }
    const { jobs } = await api.jobs({ limit: 100 })
    if (seq !== sequence) return
    const changes = jobs.filter(j => {
      const prev = app.jobs.find(old => old.id === j.id)
      return prev ? phase(prev) !== phase(j) : active(j) || !!app.refreshed
    })
    for (const job of jobs) {
      if (job.library_id in app.queued && job.id !== app.queued[job.library_id] &&
        !app.jobs.some(old => old.id === job.id)) delete app.queued[job.library_id]
    }
    const changed = changes.some(j => !active(j))
    if (changes.length) app.announcement = changes.map(j => libraryName(j.library_id) + ' · ' + phase(j)).join('. ')
    app.jobs = jobs
    app.stale = ''
    app.refreshed = new Date().toISOString()
    if (changed) app.revision++
    if (changed || (app.path !== '/federation' && !jobs.some(active) && app.libraries.some(isRemote))) {
      await loadLibraries()
    }
  } catch (error) {
    if (seq === sequence) app.stale = message(error)
  } finally {
    if (seq === sequence) timer = setTimeout(refreshJobs, app.jobs.some(active) || Object.keys(app.queued).length ? 2000 : 30000)
  }
}
export function queued(id: string) {
  app.queued[id] = app.jobs.find(j => j.library_id === id)?.id ?? ''
  void refreshJobs()
}
let librarySequence = 0
export function isRemote(lib: Shelf) {
  return lib.kind === 'remote' || lib.kind === 'peer' || !!lib.remote_library_id
}
export function sourceName(lib: Shelf) {
  const name = app.remote[lib.id]?.name
  if (lib.kind === 'managed') return 'Managed · ' + lib.name
  return isRemote(lib) ? 'Peer · ' + (name ? name + ' / ' : '') + lib.name : lib.name
}
export async function loadLibraries(peers?: PeerDetails[]) {
  const seq = ++librarySequence
  const result = await api.libraries()
  const libraries = result.libraries.filter(lib => !isRemote(lib) || lib.is_available)
  const remote: typeof app.remote = {}
  // The settings endpoint enforces the curate grant, unlike read-only catalog access.
  const curator = app.user?.role === 'curator'
  const managed = libraries.filter(l => l.kind === 'managed')
  const curatable = await Promise.all(managed.map(async lib => {
    if (curator) {
      try { await getManagedSettings(lib.id) }
      catch (e) { if (e instanceof ApiError && e.status === 403) return null; throw e }
    }
    return lib.id
  }))
  if (!curator && libraries.some(isRemote)) {
    const connections = peers ?? (await api.listPeers()).peers
    for (const { peer, inbound_grants } of connections) {
      if (peer.status !== 'active') continue
      for (const grant of inbound_grants) {
        if (grant.status === 'active') remote[grant.local_library_id] = {
          name: peer.peer_name, offline: !!peer.last_error, synced: grant.last_synced_at
        }
      }
    }
  }
  if (seq !== librarySequence) return
  const playing = player.track?.library_id
  if (curator && playing && (!libraries.some(l => l.id === playing) ||
    (player.track?.incoming && !curatable.includes(playing)))) closePlayer()
  if (playing && app.remote[playing] && !remote[playing]) closePlayer()
  if (Object.keys(app.remote).some(id => !remote[id])) {
    // Drop saved searches containing music the peer no longer shares.
    for (const position of positions.values()) delete position.results
    app.revision++
  }
  app.remote = remote
  app.curatable = curatable.filter(id => id !== null)
  app.libraries = libraries
}
function start() {
  if (!app.user || app.user.role === 'listener') return
  void refreshJobs()
  if (app.user.role === 'curator') return
  void api.health().then(data => { app.ffmpeg = data.ffmpeg_available }).catch(() => {})
  void loadLibraries().catch(error => { if (app.user) app.stale = message(error) })
}
export function authenticated(result: Session, setup = false) {
  resetSession(result.token)
  app.user = result.user
  app.server = { ...app.server!, server_name: result.server_name, needs_setup: false }
  app.notice = ''
  if (!setup) navigate(result.user.role === 'curator' ? '/inbox' : requested, true)
  start()
}
export async function boot() {
  app.loading = true
  app.problem = ''
  try {
    app.server = await api.setupStatus()
    if (!app.server.needs_setup) {
      try { app.user = (await api.me()).user }
      catch (error) { if (!(error instanceof ApiError && error.status === 401)) throw error }
    }
    navigate(requested, true)
    start()
  } catch (error) { app.problem = message(error) }
  finally { app.loading = false }
}
export function expire(manual = false) {
  if (!app.user) return
  requested = !manual && authorized(app.path) ? app.path + app.query : '/dashboard'
  resetSession()
  closePlayer()
  player.format = 'original'
  positions.clear()
  ++sequence
  ++librarySequence
  clearTimeout(timer)
  Object.assign(app, { user:null, curatable:[], libraries:[], remote:{}, jobs:[], queued:{}, stale:'', refreshed:'', announcement:'',
    selectedJob:'', ffmpeg:false, notice:manual ? '' : 'Your session expired. Sign in again.' })
  navigate('/login', true)
}
export async function logout() {
  if (!confirmLeave()) return
  await api.logout()
  expire(true)
}

type PreviewTrack = Pick<Track,'id'|'library_id'|'title'|'artist_name'|'cover_art_id'|'duration_ms'|'codec'|'bitrate_kbps'> & { incoming?:boolean }
export function previewItem(item:ImportItem, library_id:string) {
  const { title, artist, duration_ms, codec, bitrate_kbps } = item.original_meta
  preview({ id:item.id, library_id, title, artist_name:artist, duration_ms, codec, bitrate_kbps, cover_art_id:null, incoming:true })
}
export const player = $state({
  audio: undefined as HTMLAudioElement | undefined, track: null as PreviewTrack | null, playing:false, time:0,
  duration:0, volume:0.8, format:'original' as 'original'|'mp3'|'opus', bitrate:192, error:'', expanded:false
})
export function closePlayer() {
  const audio = player.audio
  player.track = null
  player.error = ''
  player.playing = player.expanded = false
  audio?.pause()
  audio?.removeAttribute('src')
  audio?.load()
}
export function preview(track: PreviewTrack) {
  const audio = player.audio
  if (!audio) return
  audio.pause()
  player.track = track
  player.error = ''
  player.time = 0
  player.duration = track.duration_ms / 1000
  audio.volume = player.volume
  if (track.incoming) player.format = 'original'
  audio.src = track.incoming ? managedItemStreamUrl(track.id) : api.stream(track.id, player.format === 'original' ? {} : { format: player.format, max_bitrate: player.bitrate })
  audio.load()
  play()
}
export function play() {
  const audio = player.audio
  if (!audio) return
  if (!audio.paused) { audio.pause(); return }
  void audio.play().catch(error => {
    if (error.name !== 'AbortError' && player.track) playbackError()
  })
}
export function playbackError() {
  if (!player.track || player.error) return
  player.error = player.format === 'original'
    ? 'Cannot play this file.' + (app.ffmpeg && !player.track.incoming ? ' Try MP3 or Opus.' : ' Check browser support and file availability.')
    : 'Transcoding failed. The encoder may be busy. Try again.'
  player.expanded = true
  void api.me().catch(() => {})
}
