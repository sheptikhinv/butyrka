import { duration, pad } from './format'
import type { Candidate, Decision, DecisionMode, DuplicateAction, ImportItem, ImportJob, Mapping, Metadata } from './managed'

export const fields = {
  album:'Album', album_artist:'Album artist', year:'Year', title:'Title', artist:'Artist',
  disc_number:'Disc', track_number:'Track', genre:'Genre', musicbrainz_recording_id:'Recording ID'
} as const
export const keys = Object.keys(fields) as (keyof typeof fields)[]
export type Row = {
  item:ImportItem; meta:Metadata; action:DuplicateAction; target:number | null
}
export type Review = {
  mode:DecisionMode; candidate?:Candidate; mappings:Mapping[]; rows:Row[]; acknowledged:boolean
}
export function delta(item:ImportItem, mapping?:Mapping) {
  if (!mapping) return '—'
  const diff = mapping.item_id === item.id && mapping.duration_diff_ms != null
    ? mapping.duration_diff_ms : mapping.duration_ms == null ? null : mapping.duration_ms - item.original_meta.duration_ms
  if (diff == null) return '—'
  return (diff < 0 ? '−' : '+') + duration(Math.round(Math.abs(diff)/1000))
}
export function trackLabel(meta:Mapping | Metadata) {
  return (meta.disc_number ?? 1) + '.' + (meta.track_number == null ? '—' : pad(meta.track_number)) + ' ' + meta.title
}
export function proposal(item:ImportItem, candidate?:Candidate, mapping?:Mapping):Metadata {
  const meta = { ...item.original_meta }
  if (!candidate || !mapping) return meta
  meta.album_artist = candidate.album_artist
  meta.album = candidate.release_title
  meta.year = candidate.year ?? meta.year
  meta.musicbrainz_album_id = candidate.musicbrainz_release_id ?? meta.musicbrainz_album_id
  meta.title = mapping.title
  meta.artist = mapping.artist
  meta.track_number = mapping.track_number ?? meta.track_number
  meta.disc_number = mapping.disc_number ?? meta.disc_number
  meta.musicbrainz_recording_id = mapping.musicbrainz_recording_id ?? meta.musicbrainz_recording_id
  return meta
}

type SavedDraft = { targets?:Record<string,number | null>; acknowledged?:boolean }
// A negative target means the curator explicitly chose this input's original tags.
export function reviewFor(job:ImportJob, choice?:Candidate | null):Review {
  const { summary, candidates, items } = job
  const restore = choice === undefined
  const saved:SavedDraft = restore && summary.manual_draft_json ? JSON.parse(summary.manual_draft_json) ?? {} : {}
  const candidate = restore ? candidates.find(c => c.id === summary.selected_candidate_id) : choice ?? undefined
  const mappings:Mapping[] = candidate ? JSON.parse(candidate.track_mappings_json) : []
  const mode = restore && summary.decision_mode === 'manual' ? 'manual' : candidate ? 'candidate' : 'as_is'
  const rows = items.map(item => {
    const index = mappings.findIndex(m => m.item_id === item.id)
    const unmapped = index < 0 || (candidate?.extra_tracks_count && mappings[index].duration_diff_ms == null)
    const target = saved.targets && item.id in saved.targets ? saved.targets[item.id]
      : !candidate ? -1 : unmapped ? null : index
    const meta:Metadata = restore && item.proposed_meta_json ? JSON.parse(item.proposed_meta_json)
      : proposal(item,candidate,mappings[target ?? -1])
    return { item, meta, target, action:item.duplicate_action }
  })
  return { mode,candidate,mappings,rows,acknowledged:saved.acknowledged ?? false }
}

export function decision(review:Review, revision:number):Decision {
  return {
    decision_mode:review.mode, expected_revision:revision, selected_candidate_id:review.candidate?.id ?? null,
    manual_draft:{
      acknowledged:review.acknowledged,
      targets:Object.fromEntries(review.rows.map(row => [row.item.id,row.target]))
    },
    items:review.rows.map(({ item, meta, action, target }, index) => {
      const base = { item_id:item.id, duplicate_action:action, mapped_track_index:review.mode !== 'manual' && target != null && target >= 0 ? target : index }
      // The server resolves untouched worker proposals by item ID. Remaps need explicit tags.
      const mapping = review.mappings[target ?? -1]
      if (!item.proposed_meta_json && review.mode !== 'manual' && (!review.candidate || mapping?.item_id === item.id)) return base
      const { title,artist,album_artist,album,track_number,disc_number,year,genre } = meta
      return { ...base,title,artist,album_artist,album,track_number,disc_number,year,genre }
    })
  }
}

// Mirror the renderer for unsaved edits. Saved drafts use the server's preview_dest_path.
function clean(value:string, fallback:string) {
  const text = value.trim().replace(/[\\/:*?"<>|\0]/g,'_').replace(/\p{Cc}/gu,' ').trim().replace(/^\.+|\.+$/g,'').trim()
  return [...text].slice(0,120).join('') || fallback
}
export function destination(row:Row, template:string) {
  const { item,meta } = row
  if (item.dest_relative_path) return item.dest_relative_path
  const album_artist = clean(meta.album_artist,'Unknown Artist')
  const parts = {
    album_artist, artist:clean(meta.artist,album_artist), album:clean(meta.album,'Unknown Album'),
    year:String(meta.year ?? '0000'), disc:String(meta.disc_number ?? 1), track:pad(meta.track_number ?? 0),
    title:clean(meta.title,'Untitled'), ext:(item.relative_path.split('.').pop() || meta.container).replace(/[^a-z0-9]/gi,'').toLowerCase() || 'audio'
  }
  for (const [key,value] of Object.entries(parts)) template = template.replaceAll('{'+key+'}',() => value)
  return template.split(/[\\/]/).map(s => s.trim()).filter(s => s && s !== '.' && s !== '..')
    .map(s => clean(s,'_')).join('/') || [album_artist,parts.album,parts.track+' - '+parts.title+'.'+parts.ext].join('/')
}
