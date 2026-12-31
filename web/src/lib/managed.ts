import { request, upload, url, type Track } from './api'

type Text = string | null
type Count = number | null
export type LibrarySettings = {
  inbox_path: Text
  path_template: string
  write_tags: boolean
  enable_metadata_worker: boolean
  enable_chroma: boolean
  auto_accept_max_distance: Count
}
type Settings = LibrarySettings & { library_id:string; updated_at:string }
export const statuses = ['uploading','queued','inspecting','matching','needs_review','applying','published','failed','skipped'] as const
export type ImportStatus = typeof statuses[number]
export const stages = ['rechecked','staged','files_placed','published'] as const
export type DecisionMode = 'candidate' | 'as_is' | 'manual' | 'skip'
export const actions = {
  keep_both:'Keep both sources', prefer_existing:'Prefer existing', prefer_incoming:'Prefer incoming', skip:'Skip incoming'
}
export type DuplicateAction = keyof typeof actions
export type ImportSummary = {
  id:string; library_id:string; library_name:string; uploader_user_id:Text; uploader_username:Text
  group_name:string; source_dir:string; status:ImportStatus; apply_stage:typeof stages[number] | null
  decision_revision:number; selected_candidate_id:Text; decision_mode:DecisionMode | null
  manual_draft_json:Text; worker_recommendation:Text; published_album_id:Text; error:Text
  created_at:string; updated_at:string; track_count:number; duplicate_count:number; candidate_count:number
}
export type Tags = {
  title:string; artist:string; album_artist:string; album:string; track_number:Count; disc_number:Count
  year:Count; genre:Text
}
export type Metadata = Tags & {
  duration_ms:number; bitrate_kbps:Count; sample_rate:Count; channels:Count; codec:string; container:string
  mime_type:string; musicbrainz_recording_id:Text; musicbrainz_album_id:Text; musicbrainz_artist_id:Text
}
export type ImportItem = {
  id:string; job_id:string; relative_path:string; source_path:string; file_size:number; mtime_secs:number
  content_hash:string; original_meta_json:string; original_meta:Metadata; proposed_meta_json:Text
  duplicate_of_track_id:Text; duplicate_kind:'none' | 'exact_hash' | 'recording_match'
  duplicate_action:DuplicateAction; duplicate_track:Track | null; mapped_track_index:Count
  staged_path:Text; dest_relative_path:Text; preview_dest_path:string; placed:boolean; published_track_id:Text
}
export type Mapping = Pick<Tags,'title'|'artist'|'disc_number'|'track_number'> & {
  item_id:string; duration_ms:Count; duration_diff_ms:Count; musicbrainz_recording_id:Text
}
export type Candidate = {
  id:string; job_id:string; source:string; distance:number; recommendation:string; release_title:string
  album_artist:string; year:Count; country:Text; edition:Text; medium:Text; musicbrainz_release_id:Text
  missing_tracks_count:number; extra_tracks_count:number; track_mappings_json:string; created_at:string
}
export type ImportJob = { summary:ImportSummary; settings:Settings; items:ImportItem[]; candidates:Candidate[] }
export type DecisionItem = Partial<Tags> & { item_id:string; duplicate_action?:DuplicateAction; mapped_track_index?:Count }
export type Decision = {
  expected_revision?:number; decision_mode:DecisionMode; selected_candidate_id?:Text
  manual_draft?:unknown; items:DecisionItem[]
}
export type TrackOverride = Partial<Pick<Track,'title'|'artist_name'|'album_title'|'track_number'|'disc_number'|'year'|'genre'>>
type Sample = Partial<Omit<Tags,'genre'>> & { path_template:string; ext?:string }
const library = (id:string, action:string) => url('managed/libraries/'+encodeURIComponent(id)+'/'+action)
const job = (id:string, suffix = '') => url('managed/jobs/'+encodeURIComponent(id)+suffix)
type JobResponse = { job:ImportJob }

export const previewTemplate = (sample:Sample, signal?:AbortSignal) =>
  request<{ preview_path:string }>(url('managed/preview-template'), 'POST', sample, signal)
export const getManagedSettings = (id:string) => request<{settings:Settings}>(library(id,'settings'))
export const updateManagedSettings = (id:string, settings:Partial<LibrarySettings>) =>
  request<{settings:Settings}>(library(id,'settings'), 'PUT', settings)
export function uploadManagedBatch(id:string, files:File[], group:string, progress:(fraction:number) => void, signal:AbortSignal) {
  const data = new FormData()
  if (group.trim()) data.append('group_name', group.trim())
  for (const file of files) data.append('files', file, file.webkitRelativePath || file.name)
  return upload<JobResponse>(library(id,'upload'), data, progress, signal)
}
export const scanInbox = (id:string) => request<{created_jobs:ImportJob[]}>(library(id,'scan-inbox'),'POST')
export const listImportJobs = (query:{library_id?:string; status?:ImportStatus} = {}) =>
  request<{jobs:ImportSummary[]}>(url('managed/jobs',query))
export const getImportJob = (id:string) => request<JobResponse>(job(id))
export const matchImportJob = (id:string) => request<JobResponse>(job(id,'/match'),'POST')
export const splitImportJob = (id:string) => request<{jobs:ImportSummary[]}>(job(id,'/split'),'POST')
export const saveImportDecision = (id:string, decision:Decision) => request<JobResponse>(job(id,'/decision'),'PUT',decision)
export const applyImportJob = (id:string) => request<JobResponse>(job(id,'/apply'),'POST')
export const skipImportJob = (id:string) => request<JobResponse>(job(id,'/skip'),'POST')
export const deleteJobOriginals = (id:string) => request<{removed_files:number}>(job(id,'/originals'),'DELETE')
export const managedItemStreamUrl = (id:string) => url('managed/items/'+encodeURIComponent(id)+'/stream')
export const overrideTrackMetadata = (id:string, fields:TrackOverride) =>
  request<{track:Track}>(url('catalog/tracks/'+encodeURIComponent(id)+'/override'),'PATCH',fields)
