import { invoke } from "@tauri-apps/api/core";
import { convertFileSrc } from "@tauri-apps/api/core";

export interface MediaItem {
  id: number;
  path: string;
  filename: string;
  kind: "image" | "video";
  sizeBytes: number;
  thumb: string | null;
  preview: string | null;
  width: number | null;
  height: number | null;
  dupGroup: number | null;
  decision: "keep" | "reject" | "pending" | null;
  stars: number | null;
  effTime: number;
  timeSource: string;
  timeConfidence: number;
  quality: number | null;
  sharpness: number | null;
  exposure: number | null;
  burstGroup: number | null;
  burstBest: number | null;
  /** 场景键（场景首张照片的 id）；还没建场景索引时为 null */
  sceneGroup: number | null;
  /** 统一素材池：逻辑素材 / 来源 / 设备 / 同素材物理副本数 */
  assetId: number | null;
  sourceId: number | null;
  deviceId: number | null;
  carrierCount: number;
  /** 当前生效的标签名列表 */
  tags?: string[];
  /** 相机 / GPS / 来源系统元数据（Photos 等） */
  metadata?: MediaMetadata | null;
}

export interface SourceMeta {
  uuid?: string | null;
  favorite?: boolean | null;
  albums?: string[] | null;
  keywords?: string[] | null;
  persons?: (string | { name?: string })[] | null;
  location?: unknown;
  title?: string | null;
  description?: string | null;
  date?: string | null;
  date_added?: string | null;
  isphoto?: boolean | null;
  ismovie?: boolean | null;
  width?: number | null;
  height?: number | null;
  [key: string]: unknown;
}

export interface MetaFacet {
  name: string;
  count: number;
}

export interface PhotosMetaFacets {
  albums: MetaFacet[];
  keywords: MetaFacet[];
  persons: MetaFacet[];
}

export interface MediaMetadata {
  cameraMake: string | null;
  cameraModel: string | null;
  software: string | null;
  exifOffsetMin: number | null;
  gpsLat: number | null;
  gpsLon: number | null;
  sourceMeta: SourceMeta | null;
}

export interface ListResult {
  items: MediaItem[];
  total: number;
}

export interface CarrierItem {
  id: number;
  assetId: number;
  mediaId: number | null;
  sourceId: number | null;
  sourceLabel: string | null;
  sourceKind: string | null;
  deviceId: number | null;
  deviceName: string | null;
  locator: string;
  locatorKind: string;
  cachedPath: string | null;
  sizeBytes: number;
  mtime: number | null;
  etag: string | null;
  availability: string;
  isPrimary: boolean;
  batchId: number | null;
  lastSeenAt: number | null;
  mediaPath: string | null;
}

export interface RebuildScenesStats {
  scenes: number;
  images: number;
  withEmb: number;
  missingEmb: number;
  changed: number;
}

export interface ScanStatus {
  running: boolean;
  phase: string;
  done: number;
  total: number;
  current: string;
}

export interface ScanSummary {
  inserted: number;
  updated: number;
  unchanged: number;
  skipped: number;
  images: number;
  videos: number;
  dupGroups: number | null;
  /** 用户中途点了停止：已处理的部分保留 */
  cancelled?: boolean;
}

export interface Stats {
  total: number;
  images: number;
  videos: number;
  bytes: number;
  keeps: number;
  rejects: number;
  pendings: number;
  unreviewed: number;
  dupGroups: number;
  lastScan: number;
}

export interface HistoryEntry {
  id: number;
  label: string;
  kind: string;
  undone: boolean;
  createdAt: number;
  /** 同步合并产生的操作会带上来源设备的称呼；本机操作是 null */
  actor?: string | null;
}

export type SyncTransport = "folder" | "webdav" | "cloud";

export interface SyncPeer {
  deviceUid: string;
  actor: string;
  deviceName: string;
  platform: string;
  updatedAt: number;
  opCount: number;
  isSelf: boolean;
}

export interface SyncAppliedCounts {
  decisions: number;
  stars: number;
  times: number;
  tags: number;
  albums: number;
  projects: number;
}

export interface SyncReport {
  at: number;
  transport: string;
  pushed: number;
  pulled: number;
  applied: SyncAppliedCounts;
  skipped: number;
  peers: number;
  message: string;
}

export interface SyncStatus {
  configured: boolean;
  transport: SyncTransport | null;
  actor: string;
  deviceUid: string;
  deviceName: string;
  platform: string;
  workspaceId: string | null;
  workspaceName: string | null;
  folderPath: string | null;
  url: string | null;
  username: string | null;
  remotePath: string | null;
  cloudUrl: string | null;
  hasSecret: boolean;
  lastSyncAt: number | null;
  lastReport: SyncReport | null;
  peers: SyncPeer[];
  opCount: number;
}

export interface SyncConfigInput {
  transport: SyncTransport;
  actor?: string;
  deviceName?: string;
  folderPath?: string;
  url?: string;
  username?: string;
  password?: string;
  remotePath?: string;
  cloudUrl?: string;
  token?: string;
  workspaceId?: string;
  workspaceName?: string;
}

export interface TimeDiffRow {
  id: number;
  filename: string;
  oldTime: number;
  oldSource: string;
  newTime: number | null;
  changed: boolean;
  note: string | null;
}

export interface DeviceTimePreview {
  deviceId: number;
  deviceName: string;
  offsetSec: number;
  total: number;
  changed: number;
  skipped: number;
  rows: TimeDiffRow[];
}

export interface BatchTimeSpec {
  ids: number[];
  mode: "offset" | "reparse" | "anchor";
  hours?: number;
  minutes?: number;
  anchorMedia?: number;
  anchorNewTime?: number;
}

export interface AnalyzeSummary {
  scored: number;
  bursts: number;
  suggestions: number;
}

export type SuggestionRule = "blur" | "exposure" | "burst";

export interface SuggestionItem {
  id: number;
  mediaId: number;
  rule: SuggestionRule;
  reason: string;
  proposed: string;
  filename: string;
  thumb: string | null;
  quality: number | null;
}

export interface WebdavConfig {
  url: string;
  username: string;
  password: string;
  remotePath: string;
}

export interface AiStatus {
  modelsReady: boolean;
  embCount: number;
  imageCount: number;
  ollamaReady: boolean;
  ollamaModels: string[];
}

export interface QualityModelStatus {
  ready: boolean;
  mode: "onnx" | "cv";
  modelName: string;
  modelPath: string;
  fileBytes: number;
}

export interface ScoredMedia {
  score: number;
  id: number;
  path: string;
  filename: string;
  kind: "image" | "video";
  sizeBytes: number;
  thumb: string | null;
  preview: string | null;
  width: number | null;
  height: number | null;
  dupGroup: number | null;
  decision: "keep" | "reject" | "pending" | null;
  stars: number | null;
  effTime: number;
  timeSource: string;
  timeConfidence: number;
  quality: number | null;
  sharpness: number | null;
  exposure: number | null;
  burstGroup: number | null;
  burstBest: number | null;
  /** 场景键（场景首张照片的 id）；还没建场景索引时为 null */
  sceneGroup: number | null;
  /** 统一素材池字段 */
  assetId: number | null;
  sourceId: number | null;
  deviceId: number | null;
  carrierCount: number;
  /** 当前生效的标签名列表 */
  tags?: string[];
}

export interface SmartSelectResult {
  count: number;
  parsedCount: number;
  parsedText: string;
  items: ScoredMedia[];
}

export interface AlbumItem {
  id: number;
  name: string;
  count: number;
  createdAt: number;
}
export interface ProjectQuery {
  decision?: "unreviewed" | "keep" | "reject" | "pending" | null;
  dupOnly?: boolean | null;
  tagId?: number | null;
  albumId?: number | null;
  personId?: number | null;
  sourceId?: number | null;
  deviceId?: number | null;
  favoriteOnly?: boolean | null;
  photosAlbum?: string | null;
  photosKeyword?: string | null;
  photosPerson?: string | null;
}

export interface ProjectItem {
  id: number;
  name: string;
  note: string | null;
  kind: "manual" | "smart";
  query: ProjectQuery | null;
  count: number;
  createdAt: number;
  updatedAt: number;
}

export interface TagItem {
  id: number;
  name: string;
  count: number;
}

export interface ExportOptions {
  destDir: string;
  scope: "album" | "keeps" | "selection";
  albumId?: number;
  ids?: number[];
  layout: "flat" | "year" | "month" | "album";
  nameTemplate: string;
  stripMetadata: boolean;
  rewriteTime: boolean;
  includeVideos: boolean;
}

export interface ExportRow {
  id: number;
  src: string;
  dest: string;
  filename: string;
  kind: string;
  sizeBytes: number;
  action: "copy" | "skip";
  reason: string | null;
}

export interface ExportPlan {
  rows: ExportRow[];
  copyCount: number;
  skipCount: number;
  copyBytes: number;
  destDir: string;
  notes: string[];
}

export interface ExportSummary {
  copied: number;
  skipped: number;
  failed: number;
  bytes: number;
  destDir: string;
  durationMs: number;
}

export interface FamilyIndexSummary {
  photos: number;
  faces: number;
  clusters: number;
  autoAssigned: number;
}

export interface ClusterItem {
  cluster: number;
  faceCount: number;
  photoCount: number;
  repThumb: string | null;
  personId: number | null;
  personName: string | null;
  isFamily: boolean;
}

export interface FamilyMember {
  id: number;
  name: string;
  faceCount: number;
  photoCount: number;
}

export interface AgentSelectResult {
  items: ScoredMedia[];
  reason: string;
  model: string;
  candidates: number;
}

export interface SourceItem {
  id: number;
  kind: "folder" | "photos" | "webdav" | "qq" | "mobile";
  label: string;
  rootPath: string | null;
  url: string | null;
  lastScanned: number | null;
  mediaCount: number;
  /** 来源能力（list / metadata / incremental / reference / thumb / original / remote） */
  capabilities: string[];
  deviceId: number | null;
  deviceName: string | null;
  /** 旧版重复导入的来源：指向最早那一条的 id（仅提示，UI 不自动删） */
  duplicateOf: number | null;
}

export interface DeviceItem {
  id: number;
  name: string;
  ownerPersonId: number | null;
  ownerName: string | null;
  platform: string | null;
  timezone: string | null;
  clockOffsetSec: number;
  createdAt: number;
  lastSeenAt: number | null;
}

export interface UpdateCheckResult {
  current: string;
  latest: string | null;
  newer: boolean;
  url: string | null;
  error: string | null;
}

/** 语义化版本比较：>0 表示 a 更新 */
function cmpSemver(a: string, b: string): number {
  const pa = a.replace(/^v/, "").split(".").map((n) => parseInt(n, 10) || 0);
  const pb = b.replace(/^v/, "").split(".").map((n) => parseInt(n, 10) || 0);
  for (let i = 0; i < Math.max(pa.length, pb.length); i++) {
    const d = (pa[i] ?? 0) - (pb[i] ?? 0);
    if (d) return d;
  }
  return 0;
}


// —— .wanpack 整库打包 ——

export interface WanpackStats {
  media: number;
  actions: number;
  tags: number;
  albums: number;
  faces: number;
}

export interface WanpackSource {
  id: number;
  kind: string;
  label: string;
  root: string | null;
}

export interface WanpackFile {
  path: string;
  bytes: number;
  sha256: string;
}

export interface WanpackMediaEntry {
  mediaId: number;
  zipPath: string;
  origPath: string;
  bytes: number;
  sha256: string;
}

export interface WanpackManifest {
  wanpackVersion: number;
  appVersion: string;
  schemaVersion: number;
  createdAt: number;
  stats: WanpackStats;
  sources: WanpackSource[];
  files: WanpackFile[];
  includesMedia?: boolean;
  mediaBytes?: number;
  mediaEntries?: WanpackMediaEntry[];
}

export interface WanpackPlan {
  dest: string;
  dbBytes: number;
  stats: WanpackStats;
  sources: WanpackSource[];
  blocked: string[];
  withMedia: boolean;
  mediaCount: number;
  mediaBytes: number;
  missingMedia: number;
}

export interface WanpackOutcome {
  dest: string;
  packBytes: number;
  dbBytes: number;
  stats: WanpackStats;
  sha256: string;
  withMedia: boolean;
  mediaPacked: number;
  mediaBytes: number;
  mediaSkipped: number;
}

export interface WanpackRestoreOutcome {
  dest: string;
  stats: WanpackStats;
  mediaRewritten: number;
  sourcesRewritten: number;
  mediaUnmapped: number;
  mediaExtracted: number;
  mediaExtractBytes: number;
  dryRun: boolean;
}

export interface WanpackRemap {
  from: string;
  to: string;
}

export interface WanpackSwapReport {
  at: number;
  backup: string;
  media: number;
  tags: number;
}

export const api = {
  wanpackPlan: (dest: string, withMedia = false) =>
    invoke<WanpackPlan>("wanpack_plan", { dest, withMedia }),
  wanpackPack: (dest: string, dryRun = false, overwrite = false, withMedia = false) =>
    invoke<WanpackOutcome>("wanpack_pack", { dest, dryRun, overwrite, withMedia }),
  wanpackInspect: (pack: string) => invoke<WanpackManifest>("wanpack_inspect", { pack }),
  wanpackRestore: (
    pack: string,
    dest: string,
    remap: WanpackRemap[],
    dryRun = false,
    overwrite = false,
    mediaDest?: string,
  ) => invoke<WanpackRestoreOutcome>("wanpack_restore", { pack, dest, remap, dryRun, overwrite, mediaDest }),
  wanpackRestoreLive: (pack: string, remap: WanpackRemap[], dryRun = false, mediaDest?: string) =>
    invoke<WanpackRestoreOutcome>("wanpack_restore_live", { pack, remap, dryRun, mediaDest }),
  wanpackLastSwap: () => invoke<WanpackSwapReport | null>("wanpack_last_swap"),
  restartApp: () => invoke<void>("restart_app"),
  importFolder: (path: string, kind: "folder" | "qq", label: string) =>
    invoke<void>("import_folder", { path, kind, label }),
  importMobileMedia: (paths: string[]) => invoke<void>("import_mobile_media", { paths }),
  importPhotosLibrary: (libraryPath?: string) =>
    libraryPath
      ? invoke<void>("import_photos_library_at", { libraryPath })
      : invoke<void>("import_photos_library"),
  importWebdav: (config: WebdavConfig) => invoke<void>("import_webdav", { config }),
  rescanSource: (id: number) => invoke<void>("rescan_source", { id }),
  unlinkSource: (id: number) => invoke<void>("unlink_source", { id }),
  listSources: () => invoke<SourceItem[]>("list_sources"),
  listDevices: () => invoke<DeviceItem[]>("list_devices"),
  createDevice: (name: string, ownerPersonId?: number | null) =>
    invoke<number>("create_device", { name, ownerPersonId: ownerPersonId ?? null }),
  setDeviceName: (id: number, name: string) => invoke<void>("set_device_name", { id, name }),
  setDeviceOwner: (id: number, ownerPersonId: number | null) =>
    invoke<void>("set_device_owner", { id, ownerPersonId }),
  setSourceDevice: (sourceId: number, deviceId: number) =>
    invoke<void>("set_source_device", { sourceId, deviceId }),
  getScanStatus: () => invoke<ScanStatus>("get_scan_status"),
  /** 请求停止导入/分析；真正的停止发生在下一块边界 */
  cancelTask: (kind: "scan" | "analyze") => invoke<boolean>("cancel_task", { kind }),
  listMedia: (query: {
    decision?: string;
    sort?: string;
    dir?: string;
    dupOnly?: boolean;
    tagId?: number;
    albumId?: number;
    personId?: number;
    sourceId?: number;
    deviceId?: number;
    projectId?: number;
    favoriteOnly?: boolean;
    photosAlbum?: string;
    photosKeyword?: string;
    photosPerson?: string;
    collapseDuplicates?: boolean;
    offset?: number;
    limit?: number;
  }) => invoke<ListResult>("list_media", { query }),
  assetCarriers: (assetId: number) => invoke<CarrierItem[]>("asset_carriers", { assetId }),
  photosMetaFacets: () => invoke<PhotosMetaFacets>("photos_meta_facets"),
  stats: () => invoke<Stats>("stats"),
  rebuildScenes: () => invoke<RebuildScenesStats>("rebuild_scenes"),
  setDecision: (ids: number[], decision: string | null, stars: number | null) =>
    invoke<string>("set_decision", { ids, decision, stars }),
  developPage: (keepIds: number[], restIds: number[]) =>
    invoke<string>("develop_page", { keepIds, restIds }),
  undoLast: () => invoke<string | null>("undo_last"),
  redoLast: () => invoke<string | null>("redo_last"),
  /** 历史抽屉里点某一条：撤销到这条之前 / 重做到这一条 */
  undoTo: (actionId: number) => invoke<string | null>("undo_to", { actionId }),
  history: (limit?: number) => invoke<HistoryEntry[]>("history", { limit }),
  syncStatus: () => invoke<SyncStatus>("sync_status"),
  syncConfigure: (config: SyncConfigInput) => invoke<SyncStatus>("sync_configure", { config }),
  syncNow: () => invoke<SyncReport>("sync_now"),
  syncDisconnect: () => invoke<SyncStatus>("sync_disconnect"),
  batchTimePreview: (spec: BatchTimeSpec) => invoke<TimeDiffRow[]>("batch_time_preview", { spec }),
  batchTimeApply: (spec: BatchTimeSpec) => invoke<string>("batch_time_apply", { spec }),
  setDeviceClockOffset: (id: number, offsetSec: number) =>
    invoke<void>("set_device_clock_offset", { id, offsetSec }),
  deviceTimePreview: (deviceId: number, offsetSec: number) =>
    invoke<DeviceTimePreview>("device_time_preview", { deviceId, offsetSec }),
  deviceTimeApply: (deviceId: number, offsetSec: number) =>
    invoke<string>("device_time_apply", { deviceId, offsetSec }),
  dupMembers: (group: number) => invoke<MediaItem[]>("dup_members", { group }),
  burstMembers: (group: number) => invoke<MediaItem[]>("burst_members", { group }),
  analyzeAll: () => invoke<void>("analyze_all"),
  qualityModelStatus: () => invoke<QualityModelStatus>("quality_model_status"),
  qualityModelDownload: () => invoke<QualityModelStatus>("quality_model_download"),
  qualityModelImport: (path: string) => invoke<QualityModelStatus>("quality_model_import", { path }),
  getSuggestions: () => invoke<SuggestionItem[]>("get_suggestions"),
  clipStatus: () => invoke<AiStatus>("clip_status"),
  clipDownload: () => invoke<void>("clip_download"),
  embedAll: () => invoke<void>("embed_all"),
  semanticSearch: (query: string, limit?: number) =>
    invoke<ScoredMedia[]>("semantic_search", { query, limit }),
  smartSelect: (prompt: string, pool?: string) =>
    invoke<SmartSelectResult>("smart_select", { query: { prompt, pool } }),
  listAlbums: () => invoke<AlbumItem[]>("list_albums"),
  listTags: () => invoke<TagItem[]>("tag_list"),
  assignTags: (ids: number[], name: string, remove = false) =>
    invoke<string>("tag_assign", { ids, name, remove }),
  createAlbum: (name: string, ids: number[], scores?: number[]) =>
    invoke<number>("create_album", { name, ids, scores }),
  deleteAlbum: (id: number) => invoke<void>("delete_album", { id }),
  addToAlbum: (albumId: number, ids: number[]) =>
    invoke<number>("add_to_album", { albumId, ids }),
  removeFromAlbum: (albumId: number, ids: number[]) =>
    invoke<number>("remove_from_album", { albumId, ids }),
  albumMedia: (id: number) => invoke<ScoredMedia[]>("album_media", { id }),
  listProjects: () => invoke<ProjectItem[]>("list_projects"),
  createProject: (name: string, note?: string | null, query?: ProjectQuery | null) =>
    invoke<number>("create_project", { name, note: note ?? null, query: query ?? null }),
  updateProject: (id: number, name: string, note?: string | null) =>
    invoke<void>("update_project", { id, name, note: note ?? null }),
  deleteProject: (id: number) => invoke<void>("delete_project", { id }),
  addToProject: (projectId: number, ids: number[]) =>
    invoke<number>("add_to_project", { projectId, ids }),
  removeFromProject: (projectId: number, ids: number[]) =>
    invoke<number>("remove_from_project", { projectId, ids }),
  familyIndexAll: () => invoke<void>("family_index_all"),
  familyClusters: () => invoke<ClusterItem[]>("family_clusters"),
  familyMembers: () => invoke<FamilyMember[]>("family_members"),
  familyRegister: (cluster: number, name: string) =>
    invoke<number>("family_register", { cluster, name }),
  familyAssignCluster: (cluster: number, personId: number) =>
    invoke<void>("family_assign_cluster", { cluster, personId }),
  familyRemove: (personId: number) => invoke<void>("family_remove", { personId }),
  agentSelect: (prompt: string, pool?: string) =>
    invoke<AgentSelectResult>("agent_select", { query: { prompt, pool } }),
  resolveSuggestions: (ids: number[], apply: boolean) =>
    invoke<string>("resolve_suggestions", { ids, apply }),
  exportPreview: (opts: ExportOptions) => invoke<ExportPlan>("export_preview", { opts }),
  exportApply: (opts: ExportOptions) => invoke<void>("export_apply", { opts }),
  exportStatus: () => invoke<ScanStatus>("export_status"),
  // 检查更新：匿名调 GitHub Releases API（仓库公开；限流/断网时给出原因）
  appPlatform: () => invoke<string>("app_platform"),
  /** 移动端顶栏延伸到状态栏下方，主题切换时同步系统栏图标明暗 */
  setSystemBars: (dark: boolean) => invoke<void>("set_system_bars", { dark }),
  checkUpdate: async (): Promise<UpdateCheckResult> => {
    const current = __APP_VERSION__;
    try {
      const res = await fetch(
        "https://api.github.com/repos/sevenaaaaaaaaa/wanflow/releases/latest",
        { headers: { Accept: "application/vnd.github+json" } },
      );
      if (!res.ok) {
        return { current, latest: null, newer: false, url: null, error: `GitHub ${res.status}（可能限流，稍后再试）` };
      }
      const rel = (await res.json()) as {
        tag_name?: string;
        html_url?: string;
        assets?: { name: string; browser_download_url: string }[];
      };
      const latest = (rel.tag_name ?? "").replace(/^v/, "") || null;
      const assets = rel.assets ?? [];
      const ua = typeof navigator !== "undefined" ? navigator.userAgent : "";
      const mobile = /iPhone|iPad|iPod|Android/i.test(ua);
      const wanted = mobile
        ? []
        : /Windows/i.test(ua)
          ? [/\.exe$/i, /\.msi$/i]
          : /Mac/i.test(ua)
            ? [/\.dmg$/i]
            : [/\.AppImage$/i, /\.deb$/i];
      let url: string | null = null;
      for (const re of wanted) {
        const hit = assets.find((a) => re.test(a.name));
        if (hit) {
          url = hit.browser_download_url;
          break;
        }
      }
      url ??= rel.html_url ?? null;
      return { current, latest, newer: !!latest && cmpSemver(latest, current) > 0, url, error: null };
    } catch (e) {
      return { current, latest: null, newer: false, url: null, error: e instanceof Error ? e.message : String(e) };
    }
  },
};

function readable(path: string | null): string {
  if (!path) return "";
  // 演示数据 / 远程图直接可用；Tauri 本地路径交给 asset 协议。
  if (path.startsWith("data:") || path.startsWith("http:") || path.startsWith("https:")) return path;
  return convertFileSrc(path);
}

export function thumbUrl(m: MediaItem): string {
  return readable(m.thumb);
}

export function previewUrl(m: MediaItem): string {
  return readable(m.preview || m.thumb);
}

export function assetUrl(path: string): string {
  return convertFileSrc(path);
}

// 库里的 base_time 是「拍摄地当时的钟面时间」按 UTC 编码（EXIF 本身没有时区）。
// 所以显示必须按 UTC 还原，不能用本地时区——否则 +08:00 下每张照片都会晚 8 小时。
export function fmtTime(secs: number): string {
  return new Date(secs * 1000).toLocaleString("zh-CN", {
    year: "numeric",
    month: "2-digit",
    day: "2-digit",
    hour: "2-digit",
    minute: "2-digit",
    timeZone: "UTC",
  });
}

export function fmtBytes(b: number): string {
  if (b > 1 << 30) return (b / (1 << 30)).toFixed(1) + " GB";
  if (b > 1 << 20) return (b / (1 << 20)).toFixed(1) + " MB";
  return (b / 1024).toFixed(0) + " KB";
}
