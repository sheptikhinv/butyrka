type Nullable<T> = T | null
type Text = Nullable<string>
type Count = Nullable<number>
type Identity = { id: string; created_at: string; updated_at: string }
export type User = Identity & {
  username: string; display_name: Text; email: Text; role: 'admin' | 'listener' | 'curator'; is_active: boolean
}
export type Grant = {
  library_id: string; user_id: string; can_curate: boolean; can_delete_originals: boolean; granted_at: string
}
export type Account = { user: User; grants: Grant[] }
export type Library = Identity & {
  name: string; kind: string; root_path: Text; owner_instance_id: string; remote_library_id: Text
  is_available: boolean; last_scanned_at: Text
}
export type Shelf = Library & { track_count: number; album_count: number; artist_count: number }
export type Mount = {
  exists: boolean; is_dir: boolean; readable: boolean; canonical_path: Text
  overlaps: { id: string; name: string; root_path: string }[]
}
export type Job = {
  id: string; library_id: string; status: string; files_discovered: number; files_scanned: number
  tracks_added: number; tracks_updated: number; tracks_missing: number; error: Text
  started_at: string; finished_at: Text
}
type CatalogItem = { id: string; cover_art_id: Text; origin_instance_id: string; remote_id: Text; created_at: string }
export type Artist = Identity & CatalogItem & {
  name: string; sort_name: string; musicbrainz_id: Text; album_count: number
}
type Release = CatalogItem & {
  title: string; library_id: string; year: Count; genre: Text; is_available: boolean; duration_ms: number
}
export type Album = Identity & Release & {
  sort_title: string; album_artist_id: Text; album_artist_name: string; musicbrainz_id: Text; song_count: number
}
export type Track = Release & {
  album_id: Text; artist_id: Text; artist_name: string; album_title: string; track_number: Count
  disc_number: Count; musicbrainz_recording_id: Text; source_id: Text; source_kind: Text
  file_size: Count; codec: Text; container: Text; mime_type: Text; bitrate_kbps: Count
  sample_rate: Count; channels: Count; relative_path: Text
}
export type Results = { artists: Artist[]; albums: Album[]; tracks: Track[] }
export type Server = { server_name: string; instance_id: string; version: string }
export type Setup = Server & { needs_setup: boolean }
export type Session = { user: User; server_name: string; token: string }
export type Dashboard = Server & {
  ffmpeg_available: boolean; libraries: Shelf[]; active_jobs: Job[]; recent_jobs: Job[]
  stats: { library_count: number; artist_count: number; album_count: number; track_count: number
    playlist_count: number; play_count: number; total_duration_ms: number; total_size_bytes: number }
  storage: { db_bytes: number; artwork_bytes: number; cache_bytes: number; total_data_bytes: number }
}
type Playlist = Identity & { user_id: string; name: string; comment: Text; is_public: boolean
  owner_username: string; song_count: number; duration_ms: number }
type PlaylistDetail = { summary: Playlist; tracks: Track[] }
type Play = { id: string; user_id: string; track_id: string; source_id: Text; client_name: Text
  played_duration_ms: Count; played_at: string }
type Credentials = { username: string; password: string }
type Settings = { display_name?: string; email?: string; role?: User['role']; library_ids?: string[] }
type LibraryInput = { name: string; root_path: string }
type Filter = { library_id?: string }
type Search = Filter & { q: string } & Partial<Record<`${'artist'|'album'|'track'}_${'offset'|'limit'}`, number>>
export type Delivery = { format?: 'mp3' | 'opus'; max_bitrate?: number; time_offset?: number }

export class ApiError extends Error {
  constructor(public status: number, message: string, public code = '') { super(message) }
}
export const message = (error: unknown) => error instanceof Error ? error.message : 'Something went wrong. Try again.'
const id = encodeURIComponent
function url(path: string, query: Record<string, string | number | boolean | undefined> = {}) {
  const params = new URLSearchParams()
  for (const [k,v] of Object.entries(query)) if (v !== undefined && v !== '') params.set(k, String(v))
  return '/api/v1/' + path + (params.size ? '?' + params : '')
}

// Bearer credentials live only in memory. Native media requests use the HttpOnly cookie.
let token = ''
let session = new AbortController()
export function resetSession(bearer = '') {
  session.abort()
  session = new AbortController()
  token = bearer
}
async function request<T>(path: string, method = 'GET', body?: unknown, signal?: AbortSignal): Promise<T> {
  const current = session.signal
  const headers = new Headers()
  if (token) headers.set('Authorization', 'Bearer ' + token)
  if (body !== undefined) headers.set('Content-Type', 'application/json')
  let response: Response
  try {
    response = await fetch(path, { method, headers, credentials: 'same-origin',
      signal: signal ? AbortSignal.any([current, signal]) : current, body: JSON.stringify(body) })
  } catch (error) {
    if (signal?.aborted || current.aborted) throw error
    throw new ApiError(0, 'Cannot reach the server. Check your connection and try again.')
  }
  current.throwIfAborted()
  if (!response.ok) {
    const data = await response.json().catch(() => null)
    if (response.status === 401 && !current.aborted && path !== url('auth/login')) {
      window.dispatchEvent(new Event('sessionexpired'))
    }
    throw new ApiError(response.status, data?.error?.message || 'Request failed (' + response.status + ').', data?.error?.code)
  }
  if (response.status === 204) return undefined as T
  const data = await response.json()
  current.throwIfAborted()
  return data
}

export const api = {
  health: () => request<Setup & { status: string; ffmpeg_available: boolean }>(url('health')),
  setupStatus: () => request<Setup>(url('setup/status')),
  setup: (body: Credentials & { server_name?: string; display_name?: string }) => request<Session>(url('setup/admin'), 'POST', body),
  login: (body: Credentials) => request<Session>(url('auth/login'), 'POST', body),
  logout: () => request<{ ok: boolean }>(url('auth/logout'), 'POST'),
  me: () => request<Server & { user: User; library_count: number }>(url('auth/me')),
  dashboard: () => request<Dashboard>(url('dashboard')),
  jobs: (query: Filter & { limit?: number } = {}) => request<{ jobs: Job[] }>(url('jobs', query)),
  libraries: () => request<{ libraries: Shelf[] }>(url('libraries')),
  checkPath: (path: string) => request<Mount>(url('libraries/check-path'), 'POST', { path }),
  createLibrary: (body: LibraryInput & { kind?: 'external'; scan_now?: boolean }) =>
    request<{ library: Library }>(url('libraries'), 'POST', body),
  updateLibrary: (key: string, body: Partial<LibraryInput>) => request<{ library: Library }>(url('libraries/'+id(key)), 'PATCH', body),
  deleteLibrary: (key: string) => request<void>(url('libraries/'+id(key)), 'DELETE'),
  scan: (key: string) => request<{ status: 'queued'; library_id: string }>(url('libraries/'+id(key)+'/scan'), 'POST'),
  scanSync: (key: string) => request<{ job: Job }>(url('libraries/'+id(key)+'/scan', { sync: true }), 'POST'),
  access: (key: string) => request<{ grants: Grant[] }>(url('libraries/'+id(key)+'/access')),
  saveAccess: (key: string, grants: Pick<Grant,'user_id'|'can_curate'|'can_delete_originals'>[]) =>
    request<{ grants: Grant[] }>(url('libraries/'+id(key)+'/access'), 'PUT', { grants }),
  users: () => request<{ users: Account[] }>(url('users')),
  createUser: (body: Credentials & Settings) => request<Account>(url('users'), 'POST', body),
  updateUser: (key: string, body: Settings & { password?: string; is_active?: boolean }) =>
    request<Account>(url('users/'+id(key)), 'PATCH', body),
  deleteUser: (key: string) => request<void>(url('users/'+id(key)), 'DELETE'),
  artists: (library_id?: string, signal?: AbortSignal) =>
    request<{ artists: Artist[] }>(url('catalog/artists', { library_id }), 'GET', undefined, signal),
  artist: (key: string) => request<{ artist: Artist; albums: Album[] }>(url('catalog/artists/'+id(key))),
  albums: (query: Filter & { type?: string; size?: number; offset?: number } = {}) =>
    request<{ albums: Album[] }>(url('catalog/albums', query)),
  album: (key: string) => request<{ album: Album; tracks: Track[] }>(url('catalog/albums/'+id(key))),
  track: (key: string) => request<{ track: Track }>(url('catalog/tracks/'+id(key))),
  search: (query: Search, signal?: AbortSignal) => request<Results>(url('catalog/search', query), 'GET', undefined, signal),
  artwork: (key: string, size?: number) => url('catalog/artwork/'+id(key), { size }),
  stream: (key: string, query: Delivery = {}) => url('catalog/stream/'+id(key), query),
  playlists: () => request<{ playlists: Playlist[] }>(url('playlists')),
  createPlaylist: (body: { name: string; comment?: string; is_public?: boolean; track_ids: string[] }) =>
    request<PlaylistDetail>(url('playlists'), 'POST', body),
  playlist: (key: string) => request<PlaylistDetail>(url('playlists/'+id(key))),
  deletePlaylist: (key: string) => request<void>(url('playlists/'+id(key)), 'DELETE'),
  history: () => request<{ plays: Play[] }>(url('history'))
}
