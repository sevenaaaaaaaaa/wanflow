<script setup lang="ts">
import { computed, nextTick, onMounted, onUnmounted, ref } from "vue";
import { listen } from "@tauri-apps/api/event";
import { exit as exitApp, onBackButtonPress } from "@tauri-apps/api/app";
import {
  api, fmtBytes, type AlbumItem, type MediaItem, type ScanStatus, type Stats, type HistoryEntry, type SuggestionItem, type TagItem,
  type ProjectItem, type ProjectQuery, type PhotosMetaFacets, type SyncReport,
} from "./api";
import EmptyState from "./components/EmptyState.vue";
import PhotoGrid from "./components/PhotoGrid.vue";
import Lightbox from "./components/Lightbox.vue";
import DupPanel from "./components/DupPanel.vue";
import TimeModal from "./components/TimeModal.vue";
import HistoryDrawer from "./components/HistoryDrawer.vue";
import SuggestionsPanel from "./components/SuggestionsPanel.vue";
import ImportModal from "./components/ImportModal.vue";
import SmartPanel from "./components/SmartPanel.vue";
import FamilyPanel from "./components/FamilyPanel.vue";
import AlbumModal from "./components/AlbumModal.vue";
import ProjectModal from "./components/ProjectModal.vue";
import DeviceTimeModal from "./components/DeviceTimeModal.vue";
import TagModal from "./components/TagModal.vue";
import Arena from "./components/Arena.vue";
import ExportModal from "./components/ExportModal.vue";
import WanpackModal from "./components/WanpackModal.vue";
import SyncModal from "./components/SyncModal.vue";
import CommandPalette from "./components/CommandPalette.vue";
import Storyline from "./components/Storyline.vue";
import TaskProgress from "./components/TaskProgress.vue";
import ConfirmDialog from "./components/ConfirmDialog.vue";
import type { Cmd } from "./types";
import Icon from "./components/Icon.vue";
import { errText } from "./errors";

// —— 库状态 ——
const items = ref<MediaItem[]>([]);
const total = ref(0);
const stats = ref<Stats | null>(null);
type Filter = "all" | "unreviewed" | "keep" | "reject" | "pending";
const filter = ref<Filter>("all");
const sort = ref<"time" | "name" | "size" | "stars" | "quality" | "added">("time");
const dir = ref<"asc" | "desc">("desc");
const dupOnly = ref(false);
const favoriteOnly = ref(false);
const collapseDuplicates = ref(false);
const tags = ref<TagItem[]>([]);
const tagFilter = ref<TagItem | null>(null);
const albums = ref<AlbumItem[]>([]);
const albumFilter = ref<AlbumItem | null>(null);
const projects = ref<ProjectItem[]>([]);
const projectFilter = ref<ProjectItem | null>(null);
const photosFacets = ref<PhotosMetaFacets>({ albums: [], keywords: [], persons: [] });
const photosAlbum = ref<string | null>(null);
const photosKeyword = ref<string | null>(null);
const photosPerson = ref<string | null>(null);
const personFilter = ref<{ id: number; name: string } | null>(null);
const sourceFilter = ref<{ id: number; label: string } | null>(null);
const deviceFilter = ref<{ id: number; name: string } | null>(null);
const loading = ref(false);

// —— 选择与灯箱 ——
const selection = ref<Set<number>>(new Set());
const lightboxIdx = ref<number | null>(null);

// —— 扫描与分析 ——
const scan = ref<ScanStatus>({ running: false, phase: "", done: 0, total: 0, current: "" });
const analyze = ref<ScanStatus>({ running: false, phase: "", done: 0, total: 0, current: "" });
// 后端事件里的摘要是 Rust 结构体直出（snake_case），与 api.ts 的类型不是同一来源
interface ScanDone {
  inserted: number;
  updated: number;
  unchanged: number;
  skipped: number;
  failed: number;
  images: number;
  videos: number;
  dup_groups: number | null;
  cancelled?: boolean;
}
interface AnalyzeDone {
  scored: number;
  bursts: number;
  suggestions: number;
  stopped?: boolean;
}
const suggestionCount = ref(0);
let scanTimer: number | undefined;
// 已点过「停止」，等块边界生效
const scanStopping = ref(false);
const analyzeStopping = ref(false);
let unlisteners: (() => void)[] = [];

// —— 撤销 toast ——
const undoToast = ref<string | null>(null);
const undoSteps = ref(1);
const redoSteps = ref(1);
let undoTimer: number | undefined;

// —— 浮层 ——
const showTimeModal = ref(false);
const showHistory = ref(false);
const history = ref<HistoryEntry[]>([]);
const dupGroup = ref<number | null>(null);
const showSuggestions = ref(false);
const showImport = ref(false);
const showSmart = ref(false);
const showFamily = ref(false);
const showWanpack = ref<null | "pack" | "restore">(null);
const showSync = ref(false);
const showAlbum = ref(false);
const showProject = ref(false);
const deviceTimeId = ref<number | null>(null);
const showTag = ref(false);
const suggestions = ref<SuggestionItem[]>([]);
const arenaGroup = ref<number | null>(null);
const showExport = ref(false);
const importTab = ref<"folder" | "photos" | "webdav" | "qq" | "manage">("folder");
const storyRef = ref<{ startTour: () => void } | null>(null);
const platform = ref("");
const isMobile = ref(false);

// —— 命令面板 ——
const paletteOpen = ref(false);

// —— 视图：故事线（默认）/ 网格 ——
type View = "story" | "grid";
const view = ref<View>("story");
const revision = ref(0);
function setView(v: View) {
  view.value = v;
  localStorage.setItem("wanflow-view", v);
}

// —— 主题 ——
const theme = ref<"dark" | "light">("light");
function applyTheme() {
  document.documentElement.dataset.theme = theme.value;
  localStorage.setItem("wanflow-theme", theme.value);
  api.setSystemBars(theme.value === "dark").catch(() => {});
}
function toggleTheme() {
  theme.value = theme.value === "dark" ? "light" : "dark";
  applyTheme();
}

const hasLibrary = computed(() => (stats.value?.total ?? 0) > 0);
const selectedIds = computed(() => [...selection.value]);
const focusHint = computed(() => (selection.value.size > 0 ? `${selection.value.size} 张选中` : ""));

const FILTERS: { key: Filter; label: string }[] = [
  { key: "all", label: "全部" },
  { key: "unreviewed", label: "未处理" },
  { key: "keep", label: "保留" },
  { key: "pending", label: "待定" },
  { key: "reject", label: "淘汰" },
];

const loadError = ref("");

async function refresh() {
  loading.value = true;
  try {
    const ps = await api.listProjects();
    projects.value = ps;
    if (projectFilter.value) {
      const updated = ps.find((p) => p.id === projectFilter.value?.id) ?? null;
      projectFilter.value = updated;
    }
    const facets = await api.photosMetaFacets();
    photosFacets.value = facets;
    if (photosAlbum.value && !facets.albums.some((a) => a.name === photosAlbum.value)) {
      photosAlbum.value = null;
    }
    if (photosKeyword.value && !facets.keywords.some((k) => k.name === photosKeyword.value)) {
      photosKeyword.value = null;
    }
    if (photosPerson.value && !facets.persons.some((p) => p.name === photosPerson.value)) {
      photosPerson.value = null;
    }
    const r = await api.listMedia({
      decision: filter.value === "all" ? undefined : filter.value,
      sort: sort.value,
      dir: dir.value,
      dupOnly: dupOnly.value || undefined,
      collapseDuplicates: collapseDuplicates.value || undefined,
      tagId: tagFilter.value?.id,
      albumId: albumFilter.value?.id,
      personId: personFilter.value?.id,
      sourceId: sourceFilter.value?.id,
      deviceId: deviceFilter.value?.id,
      projectId: projectFilter.value?.id,
      favoriteOnly: favoriteOnly.value || undefined,
      photosAlbum: photosAlbum.value ?? undefined,
      photosKeyword: photosKeyword.value ?? undefined,
      photosPerson: photosPerson.value ?? undefined,
      limit: 500,
    });
    items.value = r.items;
    total.value = r.total;
    stats.value = await api.stats();
    tags.value = await api.listTags();
    albums.value = await api.listAlbums();
    if (tagFilter.value) {
      const updated = tags.value.find((t) => t.id === tagFilter.value?.id) ?? null;
      tagFilter.value = updated;
    }
    if (albumFilter.value) {
      const updated = albums.value.find((a) => a.id === albumFilter.value?.id) ?? null;
      albumFilter.value = updated;
    }
    refreshSuggestionCount();
    loadError.value = "";
  } catch (e) {
    // 不要静默：读库失败时如果不清空判断，界面会回到欢迎页，用户会以为照片被删了
    loadError.value = errText(e);
  } finally {
    loading.value = false;
  }
}

async function refreshSuggestionCount() {
  try { suggestionCount.value = (await api.getSuggestions()).length; } catch { /* 忽略 */ }
}

async function openSuggestions() {
  suggestions.value = await api.getSuggestions();
  showSuggestions.value = true;
}

function pickAndScan(kind: "folder" | "photos" = "folder") {
  importTab.value = kind;
  showImport.value = true;
}

// 单一动作入口：还有没挑的就回故事线，挑完了就去精选
function continueReview() {
  if ((stats.value?.unreviewed ?? 0) > 0) {
    setView("story");
    refresh();
  } else {
    showSmart.value = true;
  }
}

function startTour() {
  if (!hasLibrary.value) return;
  if (view.value !== "story") setView("story");
  nextTick(() => storyRef.value?.startTour());
}

function pollScan() {
  if (scanTimer) return;
  scanTimer = window.setInterval(async () => {
    scan.value = await api.getScanStatus();
    if (!scan.value.running) {
      window.clearInterval(scanTimer);
      scanTimer = undefined;
      scanStopping.value = false;
      if (scan.value.phase && scan.value.phase !== "完成") showToast(`导入失败: ${scan.value.phase}`);
      await refresh();
    }
  }, 400);
}

async function stopScan() {
  scanStopping.value = true;
  try {
    const accepted = await api.cancelTask("scan");
    if (!accepted) scanStopping.value = false;
  } catch (e) {
    scanStopping.value = false;
    showToast(`停止失败：${errText(e)}`);
  }
}

async function stopAnalyze() {
  analyzeStopping.value = true;
  try {
    const accepted = await api.cancelTask("analyze");
    if (!accepted) analyzeStopping.value = false;
  } catch (e) {
    analyzeStopping.value = false;
    showToast(`停止失败：${errText(e)}`);
  }
}

async function runAnalyze() {
  if (analyze.value.running) return;
  // 事件是异步回来的：先乐观置位，否则用户连点两下，第二下会撞上「已有任务」
  analyze.value = { running: true, phase: "准备中", done: 0, total: 0, current: "" };
  try {
    await api.analyzeAll();
  } catch (e) {
    analyze.value = { running: false, phase: "", done: 0, total: 0, current: "" };
    showToast(`分析没有开始：${errText(e)}`);
  }
}

function setFilter(f: Filter) {
  filter.value = f;
  selection.value = new Set();
  refresh();
}

/// 折叠同一素材的多个物理副本：只影响网格显示，不改动任何 media 的决策与标签。
function toggleCollapseDuplicates() {
  collapseDuplicates.value = !collapseDuplicates.value;
  localStorage.setItem("wanflow-collapse-dups", collapseDuplicates.value ? "1" : "0");
  selection.value = new Set();
  refresh();
}

// 空结果的一条出路：把「筛选 / 标签 / 精选集 / 只看重复」全部复位
function resetFilters() {
  filter.value = "all";
  tagFilter.value = null;
  albumFilter.value = null;
  personFilter.value = null;
  sourceFilter.value = null;
  deviceFilter.value = null;
  projectFilter.value = null;
  dupOnly.value = false;
  favoriteOnly.value = false;
  photosAlbum.value = null;
  photosKeyword.value = null;
  photosPerson.value = null;
  selection.value = new Set();
  refresh();
}

function setTagFilter(t: TagItem | null) {
  tagFilter.value = t;
  selection.value = new Set();
  refresh();
}

function setAlbumFilter(a: AlbumItem | null) {
  albumFilter.value = a;
  selection.value = new Set();
  if (a && view.value !== "grid") setView("grid");
  refresh();
}

function setPersonFilter(p: { id: number; name: string } | null) {
  personFilter.value = p;
  selection.value = new Set();
  if (p && view.value !== "grid") setView("grid");
  refresh();
}

function browsePerson(p: { id: number; name: string }) {
  showFamily.value = false;
  setPersonFilter(p);
}

function setSourceFilter(src: { id: number; label: string } | null) {
  sourceFilter.value = src;
  selection.value = new Set();
  if (src && view.value !== "grid") setView("grid");
  refresh();
}

function browseSource(src: { id: number; label: string }) {
  showImport.value = false;
  setSourceFilter(src);
}

function setDeviceFilter(dev: { id: number; name: string } | null) {
  deviceFilter.value = dev;
  selection.value = new Set();
  if (dev && view.value !== "grid") setView("grid");
  refresh();
}

function browseDevice(dev: { id: number; name: string }) {
  showImport.value = false;
  setDeviceFilter(dev);
}

function browseAlbumInGrid(a: AlbumItem) {
  showSmart.value = false;
  setAlbumFilter(a);
}

function setProjectFilter(p: ProjectItem | null) {
  projectFilter.value = p;
  selection.value = new Set();
  if (p && view.value !== "grid") setView("grid");
  refresh();
}

// 打开项目时清掉其它筛选，保证看到的是项目本身；之后仍可再叠筛选。
function setPhotosAlbum(v: string) {
  photosAlbum.value = v || null;
  selection.value = new Set();
  refresh();
}

function setPhotosKeyword(v: string) {
  photosKeyword.value = v || null;
  selection.value = new Set();
  refresh();
}

function setPhotosPerson(v: string) {
  photosPerson.value = v || null;
  selection.value = new Set();
  refresh();
}

function browseProject(p: ProjectItem) {
  showProject.value = false;
  filter.value = "all";
  dupOnly.value = false;
  tagFilter.value = null;
  albumFilter.value = null;
  personFilter.value = null;
  sourceFilter.value = null;
  deviceFilter.value = null;
  projectFilter.value = p;
  selection.value = new Set();
  if (view.value !== "grid") setView("grid");
  refresh();
}

async function removeSelectionFromCurrentAlbum() {
  const cur = albumFilter.value;
  const ids = selectedIds.value;
  if (!cur || !ids.length) return;
  try {
    const n = await api.removeFromAlbum(cur.id, ids);
    selection.value = new Set();
    showToast(
      n > 0 ? `已从「${cur.name}」移出 ${n} 张（原图与挑选结果保留）` : `选中的照片不在「${cur.name}」里`,
      0,
    );
    await refresh();
  } catch (e) {
    showToast(`移出失败：${errText(e)}`, 0);
  }
}

const activeTags = computed(() => tags.value.filter((t) => t.count > 0));
const activeAlbums = computed(() => albums.value.filter((a) => a.count > 0));
const activeProjects = computed(() => projects.value.filter((p) => p.count > 0));

const currentProjectQuery = computed<ProjectQuery | null>(() => {
  const q: ProjectQuery = {};
  if (filter.value !== "all") q.decision = filter.value;
  if (dupOnly.value) q.dupOnly = true;
  if (favoriteOnly.value) q.favoriteOnly = true;
  if (photosAlbum.value) q.photosAlbum = photosAlbum.value;
  if (photosKeyword.value) q.photosKeyword = photosKeyword.value;
  if (photosPerson.value) q.photosPerson = photosPerson.value;
  if (tagFilter.value) q.tagId = tagFilter.value.id;
  if (albumFilter.value) q.albumId = albumFilter.value.id;
  if (personFilter.value) q.personId = personFilter.value.id;
  if (sourceFilter.value) q.sourceId = sourceFilter.value.id;
  if (deviceFilter.value) q.deviceId = deviceFilter.value.id;
  return Object.keys(q).length > 0 ? q : null;
});
const currentFilterLabel = computed(() => {
  const parts: string[] = [];
  if (filter.value !== "all") {
    parts.push(FILTERS.find((f) => f.key === filter.value)?.label ?? filter.value);
  }
  if (dupOnly.value) parts.push("仅重复组");
  if (favoriteOnly.value) parts.push("仅图库收藏");
  if (photosAlbum.value) parts.push(`图库相簿：${photosAlbum.value}`);
  if (photosKeyword.value) parts.push(`图库关键词：${photosKeyword.value}`);
  if (photosPerson.value) parts.push(`图库人物：${photosPerson.value}`);
  if (personFilter.value) parts.push(`家人：${personFilter.value.name}`);
  if (sourceFilter.value) parts.push(`来源：${sourceFilter.value.label}`);
  if (deviceFilter.value) parts.push(`设备：${deviceFilter.value.name}`);
  if (albumFilter.value) parts.push(`精选集：${albumFilter.value.name}`);
  if (tagFilter.value) parts.push(`标签：#${tagFilter.value.name}`);
  return parts.join(" · ") || "全部照片";
});

function filterByTagName(name: string) {
  const found = tags.value.find((t) => t.name === name);
  if (!found) return;
  setTagFilter(tagFilter.value?.id === found.id ? null : found);
}

async function decide(decision: "keep" | "reject" | "pending" | null, stars?: number) {
  const ids = [...selection.value];
  const cur = lightboxIdx.value;
  const target = cur !== null && ids.length === 0 ? [items.value[cur].id] : ids;
  if (target.length === 0) return;
  await decideIds(target, decision, stars);
  if (cur !== null && ids.length === 0 && decision) advance(1);
}

async function decideIds(ids: number[], decision: "keep" | "reject" | "pending" | null, stars?: number) {
  if (ids.length === 0) return;
  try {
    const label = await api.setDecision(ids, decision, stars ?? null);
    showToast(`已标记 ${label}`);
    await refresh();
  } catch (e) {
    showToast(`操作失败: ${e}`);
  }
}

async function star(ids: number[], s: number) {
  if (ids.length === 0) return;
  try {
    await api.setDecision(ids, null, s);
    showToast(`已加星 ★${s}`);
    await refresh();
  } catch (e) {
    showToast(`操作失败: ${e}`);
  }
}

function advance(delta: number) {
  if (lightboxIdx.value === null) return;
  const next = lightboxIdx.value + delta;
  if (next >= 0 && next < items.value.length) lightboxIdx.value = next;
}

// 一次显影是两个批次（保留 + 其余转待定），撤销/重做要按整组走
async function undo(steps = undoSteps.value) {
  let label: string | null = null;
  for (let i = 0; i < steps; i++) label = await api.undoLast();
  revision.value++;
  undoSteps.value = 1;
  redoSteps.value = steps;
  announce(label ? `已撤销：${label}` : "没有可撤销的操作");
  await refresh();
  await refreshHistory();
}
async function redo(steps = redoSteps.value) {
  let label: string | null = null;
  for (let i = 0; i < steps; i++) label = await api.redoLast();
  revision.value++;
  undoSteps.value = steps;
  redoSteps.value = 1;
  announce(label ? `已重做：${label}` : "没有可重做的操作");
  await refresh();
  await refreshHistory();
}

// 历史抽屉里点某一条：撤销到它之前，或重做到它。
// 抽屉里那排 ○/● 以前是死的——撤销完不重新拉列表，标记永远停在打开抽屉那一刻。
async function undoTo(id: number) {
  try {
    const label = await api.undoTo(id);
    revision.value++;
    announce(label ?? "没有可撤销的操作");
    await refresh();
    await refreshHistory();
  } catch (e) {
    showToast(`撤回失败：${errText(e)}`);
  }
}

function announce(msg: string) {
  undoToast.value = msg;
  if (undoTimer) window.clearTimeout(undoTimer);
  undoTimer = window.setTimeout(() => (undoToast.value = null), 5000);
}

// 注意：默认不给「撤销」按钮。以前默认 steps=1，于是「导入失败」「检查更新」这类
// 与撤销毫无关系的提示也挂着一个可点的「撤销」，用户为了关提示点一下就把上一步显影撤了。
// 只有真正可撤销的动作（显影、打标签…）才显式传步数。
function showToast(msg: string, steps = 0) {
  undoSteps.value = steps;
  redoSteps.value = 1;
  announce(msg);
}

function onDeveloped(p: { label: string; steps: number }) {
  showToast(p.label, p.steps);
  refresh();
}

async function onSynced(report: SyncReport) {
  // 同步弹窗自己会展示本次结果；弹窗已关闭时才用 toast 兜底回执
  if (!showSync.value) showToast(report.message);
  await refresh();
  await refreshHistory();
}

async function refreshHistory() {
  if (!showHistory.value) return;
  try {
    history.value = await api.history(100);
  } catch {
    // 抽屉开着但读失败：保留旧列表，不打断眼前操作
  }
}
async function openHistory() {
  history.value = await api.history(100);
  showHistory.value = true;
}

// —— 检查更新（GitHub Release）——
const checkingUpdate = ref(false);
async function checkForUpdates() {
  if (checkingUpdate.value) return;
  checkingUpdate.value = true;
  try {
    const r = await api.checkUpdate();
    if (r.error) {
      showToast(`检查更新失败：${r.error}`);
    } else if (r.newer) {
      if (r.url) {
        let copied = false;
        try { await navigator.clipboard.writeText(r.url); copied = true; } catch { /* 剪贴板不可用则只提示 */ }
        showToast(
          isMobile.value
            ? `发现新版本 v${r.latest}（当前 v${r.current}），${copied ? "下载页面已复制到剪贴板" : "请到 GitHub Release 下载新版"}`
            : `发现新版本 v${r.latest}（当前 v${r.current}），${copied ? "下载地址已复制到剪贴板" : "请到 GitHub Release 下载新版"}`,
        );
      } else {
        showToast(`发现新版本 v${r.latest}（当前 v${r.current}）`);
      }
    } else {
      showToast(`已是最新版本 v${r.current}`);
    }
  } finally {
    checkingUpdate.value = false;
  }
}

function toggleId(id: number) {
  const next = new Set(selection.value);
  if (next.has(id)) next.delete(id);
  else next.add(id);
  selection.value = next;
}
function selectAll() {
  selection.value = new Set(items.value.map((m) => m.id));
}
function clearSelection() {
  selection.value = new Set();
}
function addRange(ids: number[]) {
  if (ids.length === 0) { selection.value = new Set(); return; }
  const next = new Set(selection.value);
  ids.forEach((id) => next.add(id));
  selection.value = next;
}
// 网格里的 Shift+方向键/Shift+点击走这里：replace 是「用这一段替换选区」，
// 所以往回缩能真的减少选中（以前只能加，永远缩不回去）。
function onRange(ids: number[], mode: "replace" | "add") {
  if (mode === "replace") {
    selection.value = new Set(ids);
    return;
  }
  addRange(ids);
}
// 智能面板的结果直接变成主网格的选区，接着就能用 Dock 的动作栏
function onSmartSelect(ids: number[]) {
  if (ids.length === 0) return;
  addRange(ids);
  showSmart.value = false;
  announce(`已加入选区 ${ids.length} 张（当前共 ${selection.value.size} 张）`);
}

function closeTop(): boolean {
  if (paletteOpen.value) { paletteOpen.value = false; return true; }
  if (lightboxIdx.value !== null) { lightboxIdx.value = null; return true; }
  if (dupGroup.value !== null) { dupGroup.value = null; return true; }
  if (arenaGroup.value !== null) { arenaGroup.value = null; return true; }
  if (showSuggestions.value) { showSuggestions.value = false; return true; }
  if (showWanpack.value) { showWanpack.value = null; return true; }
  if (showSync.value) { showSync.value = false; return true; }
  if (showFamily.value) { showFamily.value = false; return true; }
  if (showSmart.value) { showSmart.value = false; return true; }
  if (deviceTimeId.value !== null) { deviceTimeId.value = null; return true; }
  if (showExport.value) { showExport.value = false; return true; }
  if (showTimeModal.value) { showTimeModal.value = false; return true; }
  if (showAlbum.value) { showAlbum.value = false; return true; }
  if (showProject.value) { showProject.value = false; return true; }
  if (showTag.value) { showTag.value = false; return true; }
  if (showHistory.value) { showHistory.value = false; return true; }
  if (showImport.value) { showImport.value = false; return true; }
  if (selection.value.size > 0) { clearSelection(); return true; }
  return false;
}

function onKey(e: KeyboardEvent) {
  const el = e.target as HTMLElement | null;
  const typing = !!el && /^(input|textarea|select)$/i.test(el.tagName);

  if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === "k") {
    e.preventDefault();
    paletteOpen.value = !paletteOpen.value;
    return;
  }
  if ((e.metaKey || e.ctrlKey) && (e.key === "1" || e.key === "2")) {
    e.preventDefault();
    setView(e.key === "1" ? "story" : "grid");
    return;
  }
  if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === "z") {
    if (typing) return;
    e.preventDefault();
    if (e.shiftKey) redo();
    else undo();
    return;
  }
  if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === "a" && !typing && lightboxIdx.value === null) {
    e.preventDefault();
    selectAll();
    return;
  }
  if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === "i" && !typing) {
    e.preventDefault();
    showImport.value = true;
    return;
  }
  if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === "e" && !typing) {
    e.preventDefault();
    showExport.value = true;
    return;
  }
  if (e.key === "Escape") { closeTop(); return; }
  if (typing) return;

  const inLightbox = lightboxIdx.value !== null;
  const anyOverlay =
    paletteOpen.value || dupGroup.value !== null || arenaGroup.value !== null ||
    showSuggestions.value || showSmart.value || showImport.value || showExport.value ||
    showTimeModal.value || showAlbum.value || showProject.value || deviceTimeId.value !== null ||
    showTag.value || showHistory.value || showWanpack.value !== null || showSync.value;

  if (e.key === "/" && !inLightbox && !anyOverlay) {
    e.preventDefault();
    paletteOpen.value = true;
    return;
  }
  if (e.key === "?" && !inLightbox && !anyOverlay) {
    e.preventDefault();
    startTour();
    return;
  }
  if (!inLightbox || anyOverlay) return;

  if (e.key === "ArrowLeft" || e.key === "j" || e.key === "ArrowUp") { e.preventDefault(); advance(-1); }
  else if (e.key === "ArrowRight" || e.key === "k" || e.key === "ArrowDown" || e.key === " ") { e.preventDefault(); advance(1); }
  else if (e.key.toLowerCase() === "p") decide("keep");
  else if (e.key.toLowerCase() === "x") decide("reject");
  else if (e.key.toLowerCase() === "u") decide("pending");
  else if (/^[0-5]$/.test(e.key)) decide(null, parseInt(e.key, 10));
}

// —— 命令面板：与动作栏同源 ——
const commands = computed<Cmd[]>(() => {
  const sel = selectedIds.value;
  const out: Cmd[] = [
    { id: "continue", group: "挑图", label: stats.value?.unreviewed ? `继续整理（还剩 ${stats.value.unreviewed} 张）` : "挑完了，去精选", run: continueReview },
    { id: "keep", group: "挑图", label: "保留", kbd: "P", hint: sel.length ? `${sel.length} 张` : "", run: () => decide("keep") },
    { id: "pending", group: "挑图", label: "待定", kbd: "U", run: () => decide("pending") },
    { id: "reject", group: "挑图", label: "淘汰", kbd: "X", run: () => decide("reject") },
    ...[1, 2, 3, 4, 5].map<Cmd>((s) => ({ id: `star${s}`, group: "挑图", label: `加星 ★${s}`, kbd: String(s), run: () => decide(null, s) })),
    { id: "all", group: "挑图", label: "全选当前列表", kbd: "⌘A", run: selectAll },
    { id: "none", group: "挑图", label: "清空选择", kbd: "esc", run: clearSelection },
    { id: "import", group: "导入与分析", label: "导入照片/视频…", kbd: "⌘I", run: () => (showImport.value = true) },
    { id: "analyze", group: "导入与分析", label: analyze.value.running ? "质量分析（进行中…）" : "重新做质量分析", run: runAnalyze },
    { id: "suggest", group: "导入与分析", label: `智能初筛${suggestionCount.value ? `（${suggestionCount.value} 条建议）` : ""}`, run: openSuggestions },
    { id: "smart", group: "导入与分析", label: "智能精选…", run: () => (showSmart.value = true) },
    { id: "family", group: "导入与分析", label: "家人与面孔…", run: () => (showFamily.value = true) },
    { id: "sync", group: "协作", label: "跨设备同步与协作…", hint: "网盘 / WebDAV / 云服务", run: () => (showSync.value = true) },
    { id: "wanpack-out", group: "导入与分析", label: "打包整库…", hint: "生成 .wanpack", run: () => (showWanpack.value = "pack") },
    { id: "wanpack-in", group: "导入与分析", label: "从整库包恢复…", hint: "选 .wanpack", run: () => (showWanpack.value = "restore") },
    { id: "time", group: "整理", label: "修正拍摄时间…", hint: sel.length ? `${sel.length} 张` : "", run: () => (showTimeModal.value = true) },
    { id: "album", group: "整理", label: "加入 / 移出精选集…", hint: sel.length ? `${sel.length} 张` : "先选照片", run: () => { if (sel.length) showAlbum.value = true; } },
    { id: "project", group: "整理", label: "项目…（新建 / 打开 / 加入）", hint: sel.length ? `${sel.length} 张` : "项目", run: () => (showProject.value = true) },
    ...(albumFilter.value && sel.length
      ? [{ id: "album-remove-cur", group: "整理", label: `从「${albumFilter.value.name}」移出所选`, hint: `${sel.length} 张`, run: removeSelectionFromCurrentAlbum } as Cmd]
      : []),
    ...albums.value.map<Cmd>((a) => ({ id: `album-${a.id}`, group: "整理·精选集", label: `只看精选集「${a.name}」`, hint: `${a.count} 张`, run: () => setAlbumFilter(a) })),
    ...(albumFilter.value ? [{ id: "album-clear", group: "整理·精选集", label: "清除精选集筛选", run: () => setAlbumFilter(null) } as Cmd] : []),
    ...projects.value.map<Cmd>((p) => ({ id: `project-${p.id}`, group: "整理·项目", label: `只看项目「${p.name}」`, hint: `${p.count} 张`, run: () => browseProject(p) })),
    ...(projectFilter.value ? [{ id: "project-clear", group: "整理·项目", label: "清除项目筛选", run: () => setProjectFilter(null) } as Cmd] : []),
    ...(photosAlbum.value ? [{ id: "photos-album-clear", group: "整理·图库", label: "清除图库相簿筛选", run: () => setPhotosAlbum("") } as Cmd] : []),
    ...(photosKeyword.value ? [{ id: "photos-keyword-clear", group: "整理·图库", label: "清除图库关键词筛选", run: () => setPhotosKeyword("") } as Cmd] : []),
    ...(photosPerson.value ? [{ id: "photos-person-clear", group: "整理·图库", label: "清除图库人物筛选", run: () => setPhotosPerson("") } as Cmd] : []),
    { id: "tag", group: "整理", label: "打标签…", hint: sel.length ? `${sel.length} 张` : "先选照片", run: () => { if (sel.length) showTag.value = true; } },
    ...tags.value.map<Cmd>((t) => ({ id: `tag-${t.id}`, group: "整理·标签", label: `只看标签「${t.name}」`, hint: `${t.count} 张`, run: () => setTagFilter(t) })),
    ...(tagFilter.value ? [{ id: "tag-clear", group: "整理·标签", label: "清除标签筛选", run: () => setTagFilter(null) } as Cmd] : []),
    { id: "dup", group: "整理", label: dupOnly.value ? "显示全部（不限重复组）" : "只看重复组", run: () => { dupOnly.value = !dupOnly.value; refresh(); } },
    { id: "favorite", group: "整理", label: favoriteOnly.value ? "显示全部（不限图库收藏）" : "只看照片图库收藏", run: () => { favoriteOnly.value = !favoriteOnly.value; refresh(); } },
    { id: "collapse", group: "整理", label: collapseDuplicates.value ? "显示全部副本（不折叠）" : "折叠同一张照片的副本", run: toggleCollapseDuplicates },
    { id: "export", group: "输出", label: "导出精选集…", kbd: "⌘E", hint: sel.length ? `${sel.length} 张选中` : "按范围", run: () => (showExport.value = true) },
    { id: "undo", group: "输出", label: "撤销上一次操作", kbd: "⌘Z", run: undo },
    { id: "redo", group: "输出", label: "重做", kbd: "⇧⌘Z", run: redo },
    { id: "history", group: "输出", label: "操作历史…", run: openHistory },
    // iOS 暂未接原生状态栏样式桥，暗色会让顶部系统图标看不清，先不在 iOS 暴露切换
    ...(platform.value === "ios"
      ? []
      : [{ id: "theme", group: "界面", label: theme.value === "dark" ? "切到亮色" : "切到暗色", run: toggleTheme } as Cmd]),
    { id: "tour", group: "视图", label: "30 秒上手：一天一页", kbd: "?", run: startTour },
    { id: "view-story", group: "视图", label: "故事线：一天一页，定量显影", kbd: "⌘1", run: () => setView("story") },
    { id: "view-grid", group: "视图", label: "网格：逐张浏览", kbd: "⌘2", run: () => setView("grid") },
    ...FILTERS.map<Cmd>((f) => ({ id: `f-${f.key}`, group: "视图", label: `筛选：${f.label}`, run: () => setFilter(f.key) })),
    { id: "update", group: "帮助", label: "检查更新…", run: checkForUpdates },
  ];
  return out;
});

onMounted(async () => {
  const saved = localStorage.getItem("wanflow-theme");
  if (saved === "light" || saved === "dark") theme.value = saved;
  const savedView = localStorage.getItem("wanflow-view");
  if (savedView === "story" || savedView === "grid") view.value = savedView;
  collapseDuplicates.value = localStorage.getItem("wanflow-collapse-dups") === "1";
  applyTheme();
  // 首屏短暂露出工具条：让它被看见一次，然后自己隐入纸面
  window.setTimeout(() => { if (!topbarTouched) topbarHovered.value = false; }, 1800);

  // 上次启动前若换过库，提示一次（不带撤销）
  api.wanpackLastSwap()
    .then((r) => {
      if (r) showToast("已切换到恢复的库：" + r.media + " 张 · 旧库备份在 " + r.backup, 0);
    })
    .catch(() => {});

  api
    .appPlatform()
    .then(async (p) => {
      platform.value = p;
      isMobile.value = p === "ios" || p === "android";
      document.documentElement.classList.toggle("is-mobile-platform", isMobile.value);
      if (p === "android") {
        // Android 返回键：先关弹层/大图/选区 → 回到故事线 → 再按才退出
        try {
          const listener = await onBackButtonPress(async () => {
            if (closeTop()) return;
            if (view.value === "grid") {
              setView("story");
              return;
            }
            await exitApp(0);
          });
          unlisteners.push(() => listener.unregister());
        } catch {
          // 忽略：旧系统或非 Android 环境没有返回键监听
        }
      }
    })
    .catch(() => {});
  document.addEventListener("keydown", onKey);
  try {
    unlisteners = await Promise.all([
      listen<ScanStatus>("analyze://progress", (e) => (analyze.value = e.payload)),
      listen<AnalyzeDone>("analyze://done", async (e) => {
        analyze.value = { running: false, phase: "完成", done: 0, total: 0, current: "" };
        await refresh();
        analyzeStopping.value = false;
        const s = e.payload;
        if (s?.stopped) {
          showToast(`已停止分析：已完成 ${s.scored} 张评分，其余下次继续`);
          return;
        }
        // 说清「做了多少」，而不是只说「完成」
        const bits: string[] = [];
        if (s?.scored) bits.push(`评了 ${s.scored} 张`);
        if (s?.bursts) bits.push(`${s.bursts} 组连拍`);
        if (s?.suggestions) bits.push(`${s.suggestions} 条初筛建议`);
        showToast(bits.length ? `质量分析完成：${bits.join(" · ")}` : "质量分析完成，没有需要新分析的图片");
      }),
      listen<string>("analyze://error", async (e) => {
        analyze.value = { running: false, phase: e.payload, done: 0, total: 0, current: "" };
        showToast(`分析没有完成：${errText(e.payload)}`);
      }),
      listen<ScanDone>("scan://done", async (e) => {
        scanStopping.value = false;
        const s = e.payload;
        const err = scan.value.phase && scan.value.phase !== "完成" ? scan.value.phase : "";
        await refresh();
        if (err) return; // 失败由 pollScan 统一提示，避免两条 toast 打架
        if (!s) return;
        if (s.cancelled) {
          showToast(`已停止导入：新增 ${s.inserted} 张，其余下次继续`);
          return;
        }
        // 导入完成必须有回执：以前是静默刷新，用户不知道到底进了多少张
        const bits: string[] = [];
        if (s.inserted) bits.push(`新增 ${s.inserted} 张`);
        if (s.updated) bits.push(`更新 ${s.updated} 张`);
        if (s.skipped) bits.push(`跳过 ${s.skipped} 个`);
        // 写入失败必须说出来：以前这种照片会被当成「没变化」，用户以为都导进来了
        if (s.failed) bits.push(`${s.failed} 张没能入库`);
        if (s.dup_groups) bits.push(`${s.dup_groups} 组重复`);
        if (!bits.length) {
          showToast(s.unchanged ? `没有新照片（${s.unchanged} 张之前就导入过）` : "没有发现可导入的照片");
        } else {
          showToast(`导入完成：${bits.join(" · ")}`);
        }
      }),
      listen("clip://done", async () => {
        await refresh();
        showToast("AI 任务完成");
      }),
      listen<string>("clip://error", async (e) => {
        showToast(`AI 任务失败: ${errText(e.payload)}`);
      }),
    ]);
  } catch {
    // 浏览器预览（无 Tauri 事件总线）时静默降级，不影响页面与演示数据。
  }
  await refresh();
  const s = await api.getScanStatus();
  if (s.running) { scan.value = s; pollScan(); }
});
onUnmounted(() => {
  document.documentElement.classList.remove("is-mobile-platform");
  if (topbarTimer) window.clearTimeout(topbarTimer);
  document.removeEventListener("keydown", onKey);
  unlisteners.forEach((u) => u());
  if (scanTimer) window.clearInterval(scanTimer);
});

const progressPct = computed(() =>
  scan.value.total > 0 ? Math.round((scan.value.done / scan.value.total) * 100) : 0,
);
// 分析以前用固定的 30% 假动画，用户看不出到底跑到哪；后端其实一直在发真实的 done/total
const analyzePct = computed(() =>
  analyze.value.total > 0 ? Math.max(2, Math.round((analyze.value.done / analyze.value.total) * 100)) : 6,
);

// —— 顶栏：默认隐入纸面；顶边悬停 / 网格视图 / 任务进行中时浮出 ——
const topbarHovered = ref(true);
let topbarTimer: number | null = null;
let topbarTouched = false;
const topbarBusy = computed(() => scan.value.running || analyze.value.running || progressPct.value > 0);
const topbarShown = computed(() => isMobile.value || topbarHovered.value || topbarBusy.value || view.value === "grid");
function topbarEnter() {
  topbarTouched = true;
  if (topbarTimer) { window.clearTimeout(topbarTimer); topbarTimer = null; }
  topbarHovered.value = true;
}
function topbarLeave() {
  if (topbarTimer) window.clearTimeout(topbarTimer);
  topbarTimer = window.setTimeout(() => { topbarHovered.value = false; }, 500);
}

</script>

<template>
  <div class="app-shell" :class="{ 'is-mobile': isMobile }" :data-platform="platform">
    <!-- 顶栏：默认隐入纸面；鼠标碰到顶边 / 切网格 / 任务进行时浮出 -->
    <div class="topbar-hot" v-if="hasLibrary || scan.running" @mouseenter="topbarEnter"></div>
    <div
      class="topbar"
      :class="{ 'is-shown': topbarShown }"
      v-if="hasLibrary || scan.running"
      @mouseenter="topbarEnter"
      @mouseleave="topbarLeave"
    >
      <span class="brand">Wan<em>Flow</em></span>
      <span class="chip">{{ stats?.total ?? 0 }} 张 · {{ fmtBytes(stats?.bytes ?? 0) }}</span>

      <div class="seg" role="tablist" aria-label="视图">
        <button :class="{ on: view === 'story' }" @click="setView('story')">故事线</button>
        <button :class="{ on: view === 'grid' }" @click="setView('grid')">网格</button>
      </div>

      <div class="seg filter-seg" v-if="view === 'grid'" role="tablist" aria-label="筛选">
        <button
          v-for="f in FILTERS"
          :key="f.key"
          :class="{ on: filter === f.key }"
          @click="setFilter(f.key)"
        >{{ f.label }}</button>
      </div>

      <span class="spacer"></span>

      <label v-if="view === 'grid' && !isMobile" class="hint grid-opt" style="display: flex; align-items: center; gap: var(--sp-6)">
        <input type="checkbox" v-model="dupOnly" @change="refresh" /> 仅重复组
      </label>
      <label v-if="view === 'grid' && !isMobile" class="hint grid-opt" style="display: flex; align-items: center; gap: var(--sp-6)">
        <input type="checkbox" v-model="favoriteOnly" @change="refresh" /> 仅图库收藏
      </label>

      <select v-if="view === 'grid' && isMobile" class="mobile-filter" :value="filter" aria-label="筛选" @change="setFilter(($event.target as HTMLSelectElement).value as Filter)">
        <option v-for="f in FILTERS" :key="f.key" :value="f.key">{{ f.label }}</option>
      </select>
      <select v-if="view === 'grid' && !isMobile" class="sort-select" v-model="sort" @change="refresh" aria-label="排序">
        <option value="time">拍摄时间</option>
        <option value="added">导入顺序</option>
        <option value="name">文件名</option>
        <option value="size">大小</option>
        <option value="stars">星级</option>
        <option value="quality">质量最差优先</option>
      </select>
      <button
        v-if="view === 'grid'"
        class="icon-btn dir-btn"
        :title="dir === 'asc' ? '正序（点击切倒序）' : '倒序（点击切正序）'"
        @click="dir = dir === 'asc' ? 'desc' : 'asc'; refresh()"
      >
        <Icon :name="dir === 'asc' ? 'arrowUp' : 'arrowDown'" /></button>

      <button
        class="icon-btn sync-btn"
        title="跨设备同步与协作（网盘 / WebDAV / 云服务）"
        aria-label="跨设备同步与协作"
        @click="showSync = true"
      >
        <Icon name="sync" />
      </button>
      <button class="icon-btn help-btn" title="怎么用（?）" aria-label="使用引导" @click="startTour">
        <Icon name="help" />
      </button>
      <button class="ghost icon-only" aria-label="质量分析" @click="runAnalyze" :disabled="analyze.running" :title="analyze.running ? '质量分析进行中…' : '质量分析（逐个分析全库）'">
        <Icon name="flame" />
      </button>
      <button class="ghost icon-only" aria-label="智能精选" @click="showSmart = true" title="智能精选：语义搜索 · 智能挑图">
        <Icon name="sparkle" />
      </button>
      <button class="ghost icon-only" aria-label="家人" @click="showFamily = true" title="家人：面孔聚类与按人筛选">
        <Icon name="users" />
      </button>
      <button class="ghost icon-only" aria-label="项目" @click="showProject = true" title="项目：手工合集与智能筛选">
        <Icon name="project" />
      </button>
      <button class="primary icon-only" aria-label="导入照片或视频" @click="showImport = true" :disabled="scan.running" :title="scan.running ? '导入中…' : '导入照片/视频（⌘I）'">
        <Icon name="folder" />
      </button>
      <button class="icon-btn" title="命令面板 ⌘K" aria-label="打开命令面板" @click="paletteOpen = true">
        <Icon name="command" />
      </button>
    </div>

    <!-- 扫描 / 分析进度：1px 发丝 -->
    <!-- 扫描 / 分析进度：顶部发丝条留给「一眼看见」，右下角卡片给出可读的百分比 -->
    <div class="scanbar" v-if="scan.running || progressPct > 0">
      <div :style="{ width: scan.running ? Math.max(progressPct, 2) + '%' : '100%' }"></div>
    </div>
    <div class="scanbar" v-if="analyze.running">
      <div :style="{ width: analyzePct + '%' }"></div>
    </div>
    <TaskProgress
      v-if="scan.running"
      title="正在导入照片 / 视频"
      :phase="scan.phase"
      :done="scan.done"
      :total="scan.total"
      :current="scan.current"
      cancellable
      :stopping="scanStopping"
      @cancel="stopScan"
    />
    <TaskProgress
      v-else-if="analyze.running"
      title="正在分析画质"
      :phase="analyze.phase"
      :done="analyze.done"
      :total="analyze.total"
      :current="analyze.current"
      cancellable
      :stopping="analyzeStopping"
      @cancel="stopAnalyze"
    />

    <!-- 读库失败：不许装成空库 -->
    <div class="load-error" role="alert" v-if="loadError">
      <Icon name="alert" :size="14" />
      <span>读取照片库失败：{{ loadError }}</span>
      <button class="ghost" @click="refresh()">重试</button>
    </div>

    <!-- 网格视图常驻筛选条（精选集 + 标签） -->
    <div
      class="subbar"
      v-if="hasLibrary && view === 'grid' && (activeProjects.length > 0 || projectFilter || personFilter || sourceFilter || deviceFilter || activeAlbums.length > 0 || albumFilter || activeTags.length > 0 || tagFilter || photosFacets.albums.length > 0 || photosFacets.keywords.length > 0 || photosFacets.persons.length > 0 || photosAlbum || photosKeyword || photosPerson)"
      role="region"
      aria-label="项目、人物、来源、设备、精选集、标签与照片图库筛选"
    >
      <template v-if="activeProjects.length > 0 || projectFilter">
        <span class="subbar-label"><Icon name="project" :size="12" /> 项目</span>
        <button
          type="button"
          class="subchip"
          :class="{ on: !projectFilter }"
          @click="setProjectFilter(null)"
        >全部</button>
        <button
          v-for="p in activeProjects"
          :key="p.id"
          type="button"
          class="subchip"
          :class="{ on: projectFilter?.id === p.id }"
          @click="setProjectFilter(projectFilter?.id === p.id ? null : p)"
        >
          <span>{{ p.name }}</span>
          <em>{{ p.count }}</em>
        </button>
      </template>

      <span
        v-if="(activeProjects.length > 0 || projectFilter) && (personFilter || sourceFilter || deviceFilter || activeAlbums.length > 0 || albumFilter || activeTags.length > 0 || tagFilter)"
        class="subbar-sep"
        aria-hidden="true"
      ></span>

      <template v-if="personFilter">
        <span class="subbar-label"><Icon name="users" :size="12" /> 家人</span>
        <button
          type="button"
          class="subchip on"
          :aria-label="`清除家人筛选${personFilter.name}`"
          @click="setPersonFilter(null)"
        >
          <span>{{ personFilter.name }}</span><em>清除</em>
        </button>
      </template>

      <span
        v-if="personFilter && (sourceFilter || deviceFilter || activeAlbums.length > 0 || albumFilter || activeTags.length > 0 || tagFilter)"
        class="subbar-sep"
        aria-hidden="true"
      ></span>

      <template v-if="sourceFilter">
        <span class="subbar-label"><Icon name="folder" :size="12" /> 来源</span>
        <button
          type="button"
          class="subchip on"
          :aria-label="`清除来源筛选${sourceFilter.label}`"
          @click="setSourceFilter(null)"
        >
          <span>{{ sourceFilter.label }}</span><em>清除</em>
        </button>
      </template>

      <span
        v-if="sourceFilter && (deviceFilter || activeAlbums.length > 0 || albumFilter || activeTags.length > 0 || tagFilter)"
        class="subbar-sep"
        aria-hidden="true"
      ></span>

      <template v-if="deviceFilter">
        <span class="subbar-label"><Icon name="camera" :size="12" /> 设备</span>
        <button
          type="button"
          class="subchip on"
          :aria-label="`清除设备筛选${deviceFilter.name}`"
          @click="setDeviceFilter(null)"
        >
          <span>{{ deviceFilter.name }}</span><em>清除</em>
        </button>
      </template>

      <span
        v-if="deviceFilter && (activeAlbums.length > 0 || albumFilter || activeTags.length > 0 || tagFilter)"
        class="subbar-sep"
        aria-hidden="true"
      ></span>

      <template v-if="activeAlbums.length > 0 || albumFilter">
        <span class="subbar-label"><Icon name="layers" :size="12" /> 精选集</span>
        <button
          type="button"
          class="subchip"
          :class="{ on: !albumFilter }"
          @click="setAlbumFilter(null)"
        >全部</button>
        <button
          v-for="a in activeAlbums"
          :key="a.id"
          type="button"
          class="subchip"
          :class="{ on: albumFilter?.id === a.id }"
          @click="setAlbumFilter(albumFilter?.id === a.id ? null : a)"
        >
          <span>{{ a.name }}</span>
          <em>{{ a.count }}</em>
        </button>
      </template>

      <span
        v-if="(activeAlbums.length > 0 || albumFilter) && (activeTags.length > 0 || tagFilter)"
        class="subbar-sep"
        aria-hidden="true"
      ></span>

      <template v-if="activeTags.length > 0 || tagFilter">
        <span class="subbar-label"><Icon name="tag" :size="12" /> 标签</span>
        <button
          type="button"
          class="subchip"
          :class="{ on: !tagFilter }"
          @click="setTagFilter(null)"
        >全部</button>
        <button
          v-for="t in activeTags"
          :key="t.id"
          type="button"
          class="subchip"
          :class="{ on: tagFilter?.id === t.id }"
          @click="setTagFilter(tagFilter?.id === t.id ? null : t)"
        >
          <span>#{{ t.name }}</span>
          <em>{{ t.count }}</em>
        </button>
      </template>

      <span
        v-if="(activeProjects.length > 0 || projectFilter || personFilter || sourceFilter || deviceFilter || activeAlbums.length > 0 || albumFilter || activeTags.length > 0 || tagFilter) && (photosFacets.albums.length > 0 || photosFacets.keywords.length > 0 || photosFacets.persons.length > 0 || photosAlbum || photosKeyword || photosPerson)"
        class="subbar-sep"
        aria-hidden="true"
      ></span>

      <template
        v-if="photosFacets.albums.length > 0 || photosFacets.keywords.length > 0 || photosFacets.persons.length > 0 || photosAlbum || photosKeyword || photosPerson"
      >
        <span class="subbar-label"><Icon name="image" :size="12" /> 图库</span>
        <select
          v-if="photosFacets.albums.length > 0"
          class="subbar-select"
          :value="photosAlbum ?? ''"
          aria-label="按照片图库相簿筛选"
          title="按照片图库相簿筛选"
          @change="setPhotosAlbum(($event.target as HTMLSelectElement).value)"
        >
          <option value="">全部相簿</option>
          <option v-for="a in photosFacets.albums" :key="a.name" :value="a.name">
            {{ a.name }} · {{ a.count }}
          </option>
        </select>
        <select
          v-if="photosFacets.keywords.length > 0"
          class="subbar-select"
          :value="photosKeyword ?? ''"
          aria-label="按照片图库关键词筛选"
          title="按照片图库关键词筛选"
          @change="setPhotosKeyword(($event.target as HTMLSelectElement).value)"
        >
          <option value="">全部关键词</option>
          <option v-for="k in photosFacets.keywords" :key="k.name" :value="k.name">
            {{ k.name }} · {{ k.count }}
          </option>
        </select>
        <select
          v-if="photosFacets.persons.length > 0"
          class="subbar-select"
          :value="photosPerson ?? ''"
          aria-label="按照片图库人物筛选"
          title="按照片图库人物筛选"
          @change="setPhotosPerson(($event.target as HTMLSelectElement).value)"
        >
          <option value="">全部人物</option>
          <option v-for="p in photosFacets.persons" :key="p.name" :value="p.name">
            {{ p.name }} · {{ p.count }}
          </option>
        </select>
      </template>
    </div>

    <!-- 主区域 -->
    <EmptyState v-if="!hasLibrary && !scan.running" @pick="pickAndScan" @check-update="checkForUpdates" @restore="showWanpack = 'restore'" @sync="showSync = true" />
    <Storyline
      v-else-if="view === 'story'"
      ref="storyRef"
      :revision="revision"
      :unreviewed="stats?.unreviewed ?? 0"
      @changed="onDeveloped"
      @toast="showToast"
      @grid="setView('grid')"
      @import="showImport = true"
      @export="showExport = true"
      @continue="continueReview"
    />
    <PhotoGrid
      v-else
      :items="items"
      :total="total"
      :loading="loading"
      :selection="selection"
      @toggle="toggleId"
      @range="onRange"
      @open="(i: number) => (lightboxIdx = i)"
      @decide="(ids, d) => decideIds(ids, d)"
      @star="star"
      @dup="(g: number) => (dupGroup = g)"
      @arena="(g: number) => (arenaGroup = g)"
      @filter-tag="filterByTagName"
      @reset-filters="resetFilters"
    />

    <!-- 底部 Dock：统计 / 选区动作栏 + 命令入口 -->
    <div class="dock" v-if="hasLibrary && view === 'grid'">
      <template v-if="selection.size > 0">
        <div class="actionbar">
          <span class="count">{{ focusHint }}</span>
          <button class="primary" @click="decide('keep')"><Icon name="check" :size="13" /> 保留</button>
          <button @click="decide('pending')">待定</button>
          <button class="danger" @click="decide('reject')"><Icon name="x" :size="13" /> 淘汰</button>
          <span class="sep"></span>
          <div class="starpick" aria-label="星级">
            <button v-for="s in 5" :key="s" :title="`${s} 星`" @click="decide(null, s)">★</button>
          </div>
          <span class="sep"></span>
          <button @click="showTimeModal = true"><Icon name="time" :size="13" /> 修正时间</button>
          <button @click="showAlbum = true"><Icon name="layers" :size="13" /> 入册</button>
          <button @click="showProject = true"><Icon name="project" :size="13" /> 项目</button>
          <button
            v-if="albumFilter"
            class="negative"
            :title="`从精选集「${albumFilter.name}」移出所选（不删原图）`"
            @click="removeSelectionFromCurrentAlbum"
          >移出本册</button>
          <button @click="showTag = true"><Icon name="tag" :size="13" /> 标签</button>
          <button @click="showExport = true"><Icon name="export" :size="13" /> 导出</button>
          <button class="ghost" @click="clearSelection">取消</button>
        </div>
      </template>
      <template v-else>
        <div class="stats">
          <span class="k">保留 <b>{{ stats?.keeps ?? 0 }}</b></span>
          <span class="p">待定 <b>{{ stats?.pendings ?? 0 }}</b></span>
          <span class="r">淘汰 <b>{{ stats?.rejects ?? 0 }}</b></span>
          <span>未处理 <b>{{ stats?.unreviewed ?? 0 }}</b></span>
          <span v-if="(stats?.dupGroups ?? 0) > 0">重复组 <b>{{ stats?.dupGroups ?? 0 }}</b></span>
          <button
            type="button"
            class="collapse-toggle"
            :class="{ on: collapseDuplicates }"
            :aria-pressed="collapseDuplicates"
            title="折叠同一张照片的多个物理副本（只影响显示，不改动各副本的决策与标签）"
            @click="toggleCollapseDuplicates"
          >
            <Icon name="layers" :size="12" /> {{ collapseDuplicates ? "已折叠副本" : "折叠副本" }}
          </button>
          <button v-if="albumFilter" class="tagchip" :aria-label="`清除精选集筛选${albumFilter.name}`" @click="setAlbumFilter(null)">
            <Icon name="layers" :size="12" /> {{ albumFilter.name }} · {{ albumFilter.count }}
            <Icon name="x" :size="11" />
          </button>
          <button v-if="tagFilter" class="tagchip" :aria-label="`清除标签筛选${tagFilter.name}`" @click="setTagFilter(null)">
            <Icon name="tag" :size="12" /> {{ tagFilter.name }} · {{ tagFilter.count }}
            <Icon name="x" :size="11" />
          </button>
          <button v-if="projectFilter" class="tagchip" :aria-label="`清除项目筛选${projectFilter.name}`" @click="setProjectFilter(null)">
            <Icon name="project" :size="12" /> {{ projectFilter.name }} · {{ projectFilter.count }}
            <Icon name="x" :size="11" />
          </button>
          <button v-if="favoriteOnly" class="tagchip" aria-label="清除图库收藏筛选" @click="favoriteOnly = false; refresh()">
            <Icon name="star" :size="12" /> 图库收藏
            <Icon name="x" :size="11" />
          </button>
        </div>
        <span class="spacer"></span>
        <div class="look">
          <span><kbd>↑↓←→</kbd> 移动</span>
          <span><kbd>空格</kbd> 选</span>
          <span><kbd>↵</kbd> 放大</span>
          <span><kbd>P</kbd>/<kbd>X</kbd> 留/弃</span>
        </div>
      </template>

      <button class="cmdbtn" @click="paletteOpen = true" title="命令面板">
        <Icon name="search" :size="14" />
        <span>命令</span>
        <kbd>⌘K</kbd>
      </button>
    </div>

    <!-- 灯箱 -->
    <Lightbox
      v-if="lightboxIdx !== null"
      :item="items[lightboxIdx]"
      :pos="lightboxIdx + 1"
      :count="items.length"
      @close="lightboxIdx = null"
      @prev="advance(-1)"
      @next="advance(1)"
      @decide="(d) => decide(d)"
      @stars="(s) => decide(null, s)"
      @dup="(g) => (dupGroup = g)"
      @arena="(g) => ((arenaGroup = g), (lightboxIdx = null))"
    />

    <!-- 命令面板 -->
    <CommandPalette :open="paletteOpen" :commands="commands" @close="paletteOpen = false" />

    <!-- 重复组面板 -->
    <DupPanel v-if="dupGroup !== null" :group="dupGroup" @close="dupGroup = null" @decide="(d) => decide(d)" @refresh="refresh" />

    <!-- 批量时间操作台 -->
    <TimeModal
      v-if="showTimeModal"
      :ids="selectedIds"
      @close="showTimeModal = false"
      @applied="async (label) => { showToast(label); await refresh(); }"
    />

    <!-- 打标签 -->
    <TagModal
      v-if="showTag"
      :ids="selectedIds"
      @close="showTag = false"
      @applied="async (label) => { showToast(label); await refresh(); }"
    />

    <!-- 加入精选集 -->
    <AlbumModal
      v-if="showAlbum"
      :ids="selectedIds"
      @close="showAlbum = false"
      @applied="async (label) => { showToast(label); showAlbum = false; await refresh(); }"
    />

    <!-- 项目：新建 / 打开 / 加入 / 智能筛选 -->
    <ProjectModal
      v-if="showProject"
      :ids="selectedIds"
      :current-query="currentProjectQuery"
      :current-filter-label="currentFilterLabel"
      @close="showProject = false"
      @applied="async (label) => { showToast(label); showProject = false; await refresh(); }"
      @browse="browseProject"
    />

    <!-- 跨设备同步与协作 -->
    <SyncModal
      v-if="showSync"
      @close="showSync = false"
      @synced="onSynced"
    />

    <!-- 历史抽屉 -->
    <HistoryDrawer
      v-if="showHistory"
      :entries="history"
      @close="showHistory = false"
      @undo="undo"
      @redo="redo"
      @undo-to="undoTo"
    />

    <!-- 智能精选 -->
    <SmartPanel v-if="showSmart" @close="showSmart = false" @refresh="refresh" @select="onSmartSelect" @browse-album="browseAlbumInGrid" />

    <!-- 家人面板 -->
    <FamilyPanel
      v-if="showFamily"
      @close="showFamily = false"
      @refresh="refresh"
      @browse-person="browsePerson"
    />

    <!-- 导入中心 -->
    <ImportModal
      v-if="showImport"
      :initial-tab="importTab"
      @close="showImport = false"
      @started="() => { showImport = false; pollScan(); }"
      @browse-source="browseSource"
      @browse-device="browseDevice"
      @device-time="(id: number) => (deviceTimeId = id)"
    />

    <!-- 按设备时钟偏移校时 -->
    <DeviceTimeModal
      v-if="deviceTimeId !== null"
      :device-id="deviceTimeId"
      @close="deviceTimeId = null"
      @applied="async (label) => { deviceTimeId = null; showToast(label); await refresh(); }"
      @saved="(label: string) => { deviceTimeId = null; showToast(label); }"
    />

    <!-- 智能初筛 -->
    <SuggestionsPanel
      v-if="showSuggestions"
      :items="suggestions"
      @close="showSuggestions = false"
      @applied="async (label) => { showToast(label); showSuggestions = false; await refresh(); }"
      @refresh="refresh"
    />

    <!-- 导出精选集 -->
    <ExportModal
      v-if="showExport"
      :ids="selectedIds"
      @close="showExport = false"
      @done="(s) => { showToast(`已导出 ${s.copied} 个文件到 ${s.destDir}`); refresh(); }"
    />

    <!-- 整库打包 / 恢复 -->
    <WanpackModal
      v-if="showWanpack"
      :mode="showWanpack"
      @close="showWanpack = null"
      @done="(m: string) => { showWanpack = null; showToast(m); }"
    />

    <!-- 擂台 -->
    <Arena v-if="arenaGroup !== null" :group="arenaGroup" @close="arenaGroup = null" @refresh="refresh" />

    <!-- 撤销 toast -->
    <div class="undo-toast" :class="{ 'toast-top': view === 'story' }" v-if="undoToast">
      <span>{{ undoToast }}</span>
      <button v-if="undoSteps > 0" @click="undo(undoSteps)">撤销</button>
      <button style="color: var(--text-3)" @click="undoToast = null">✕</button>
    </div>

    <!-- 全局二次确认（移除来源 / 删除精选集 / 删除家人…） -->
    <ConfirmDialog />
  </div>
</template>