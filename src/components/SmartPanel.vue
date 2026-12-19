<script setup lang="ts">
import { onBeforeUnmount, onMounted, ref } from "vue";
import { open } from "@tauri-apps/plugin-dialog";
import Icon from "./Icon.vue";
import {
  api,
  fmtBytes,
  fmtTime,
  thumbUrl,
  type AlbumItem,
  type AiStatus,
  type QualityModelStatus,
  type ScoredMedia,
} from "../api";
import { errText } from "../errors";
import { askConfirm } from "../confirm";

const emit = defineEmits<{
  close: [];
  refresh: [];
  select: [ids: number[]];
  browseAlbum: [album: AlbumItem];
}>();

// 面板里的结果以前只能看（点开一张大图就没了）。
// 现在整批送进主网格的选区，接着就能用底部动作栏批量标记 / 打标签 / 导出。
function toSelection(items: { id: number }[]) {
  if (items.length === 0) return;
  emit("select", items.map((i) => i.id));
}

const status = ref<AiStatus | null>(null);
const qModel = ref<QualityModelStatus | null>(null);
const isMobile = ref(false);
onMounted(() => {
  api
    .appPlatform()
    .then((p) => (isMobile.value = p === "ios" || p === "android"))
    .catch(() => {});
});
const qBusy = ref(false);
const busy = ref(false);
const progressMsg = ref("");
// 搜索结果以前只能看缩略图，点不开也认不出是哪张
const preview = ref<ScoredMedia | null>(null);
let unclip: Array<() => void> = [];
onMounted(async () => {
  try {
    const { listen } = await import("@tauri-apps/api/event");
    unclip = await Promise.all([
      listen<{ done: number; total: number; current: string; phase: string }>("clip://progress", (e) => {
        const p = e.payload;
        progressMsg.value = p.total > 0 ? `${p.phase} · ${p.done}/${p.total}` : p.current || p.phase;
      }),
      listen("clip://done", () => onClipDone()),
      listen<string>("clip://error", (e) => onClipError(e.payload)),
      listen<string>("quality://progress", (e) => {
        progressMsg.value = e.payload;
      }),
    ]);
  } catch {
    // 浏览器预览无事件总线，静默降级
  }
});
function onEsc(e: KeyboardEvent) {
  if (preview.value && e.key === "Escape") {
    e.stopPropagation();
    preview.value = null;
  }
}
window.addEventListener("keydown", onEsc, true);
onBeforeUnmount(() => {
  unclip.forEach((u) => u());
  window.removeEventListener("keydown", onEsc, true);
});
const error = ref("");

const tab = ref<"search" | "select" | "albums" | "agent">("search");

// 搜索
const searchQuery = ref("");
const searchResults = ref<ScoredMedia[]>([]);
const searchDone = ref(false);

// 智能精选
const selectPrompt = ref("");
const selectPool = ref<"all" | "keep">("all");
const selectResults = ref<ScoredMedia[]>([]);
const selectParsed = ref("");
const selectAlbumName = ref("");
const albumSaved = ref(false);

// 对话选片
const agentPrompt = ref("");
const agentResult = ref<{ items: ScoredMedia[]; reason: string; model: string } | null>(null);
const agentBusy = ref(false);

// 精选集
const albums = ref<AlbumItem[]>([]);
const openAlbum = ref<{ album: AlbumItem; name: string; items: ScoredMedia[] } | null>(null);

async function refreshStatus() {
  status.value = await api.clipStatus();
  try {
    qModel.value = await api.qualityModelStatus();
  } catch {
    qModel.value = null;
  }
  if (tab.value === "albums") await refreshAlbums();
}
onMounted(refreshStatus);

async function downloadQualityModel() {
  qBusy.value = true;
  error.value = "";
  progressMsg.value = "准备下载美学质量模型…";
  try {
    qModel.value = await api.qualityModelDownload();
    progressMsg.value = "本地 ONNX 美学模型已就绪，点顶栏「质量分析」即可融合重评";
  } catch (e) {
    error.value = errText(e);
    progressMsg.value = "";
  } finally {
    qBusy.value = false;
  }
}

async function importQualityModel() {
  if (isMobile.value) {
    error.value = "导入本地 ONNX 模型需要读取本机文件路径，目前仅桌面端可用；可直接下载官方模型。";
    return;
  }
  try {
    const picked = await open({
      title: "选择本地 ONNX 质量模型（NIMA / MUSIQ 等）",
      filters: [{ name: "ONNX 模型", extensions: ["onnx"] }],
      multiple: false,
      directory: false,
    });
    if (!picked) return;
    qBusy.value = true;
    error.value = "";
    progressMsg.value = "正在校验并导入本地 ONNX 质量模型…";
    try {
      qModel.value = await api.qualityModelImport(String(picked));
      progressMsg.value = "本地 ONNX 质量模型已导入，点顶栏「质量分析」即可融合重评";
    } catch (e) {
      error.value = errText(e);
      progressMsg.value = "";
    } finally {
      qBusy.value = false;
    }
  } catch (e) {
    error.value = errText(e);
  }
}

async function refreshAlbums() {
  albums.value = await api.listAlbums();
}

async function downloadModels() {
  busy.value = true;
  error.value = "";
  progressMsg.value = "准备下载…";
  try {
    startClipWatch("模型下载完成");
    await api.clipDownload();
  } catch (e) {
    fail(errText(e));
  }
}

async function buildIndex() {
  busy.value = true;
  error.value = "";
  try {
    startClipWatch("语义索引完成");
    await api.embedAll();
  } catch (e) {
    fail(errText(e));
  }
}

// 只认语义索引自己的事件。
// 以前这里读的是「全局扫描状态」——用户同时导入照片时，面板会显示导入进度，
// 甚至在导入结束时把自己的轮询提前判成「完成」。
let pendingDoneMsg = "";
function startClipWatch(doneMsg: string) {
  pendingDoneMsg = doneMsg;
}
async function onClipDone() {
  busy.value = false;
  progressMsg.value = pendingDoneMsg;
  await refreshStatus();
  window.setTimeout(() => (progressMsg.value = ""), 4000);
}
function onClipError(msg: string) {
  fail(errText(msg));
}

function fail(e: string) {
  error.value = e;
  busy.value = false;
  progressMsg.value = "";
}

async function doSearch() {
  error.value = "";
  searchDone.value = false;
  try {
    searchResults.value = await api.semanticSearch(searchQuery.value, 60);
    searchDone.value = true;
  } catch (e) {
    error.value = errText(e);
  }
}

async function doSelect() {
  error.value = "";
  selectResults.value = [];
  albumSaved.value = false;
  try {
    const r = await api.smartSelect(selectPrompt.value, selectPool.value);
    selectResults.value = r.items;
    selectParsed.value = `理解：挑 ${r.parsedCount} 张「${r.parsedText}」`;
    selectAlbumName.value = selectPrompt.value.slice(0, 20);
  } catch (e) {
    error.value = errText(e);
  }
}

async function saveAlbum() {
  if (selectResults.value.length === 0) return;
  try {
    await api.createAlbum(
      selectAlbumName.value || "未命名精选集",
      selectResults.value.map(i => i.id),
      selectResults.value.map(i => i.score)
    );
    albumSaved.value = true;
    await refreshAlbums();
    emit("refresh");
  } catch (e) {
    error.value = errText(e);
  }
}

async function doAgent() {
  error.value = "";
  agentBusy.value = true;
  agentResult.value = null;
  try {
    const r = await api.agentSelect(agentPrompt.value);
    agentResult.value = { items: r.items, reason: r.reason, model: r.model };
  } catch (e) {
    error.value = errText(e);
  } finally {
    agentBusy.value = false;
  }
}

async function openAlbumDetail(a: AlbumItem) {
  const items = await api.albumMedia(a.id);
  openAlbum.value = { album: a, name: a.name, items };
}

async function removeAlbum(id: number) {
  const a = albums.value.find((x) => x.id === id);
  const ok = await askConfirm({
    title: `删除精选集「${a?.name ?? ""}」？`,
    body: `会解散这个精选集（里面 ${a?.count ?? 0} 张照片的收录关系）。`,
    reassure: "照片本身不会被删除，挑选结果也还在，可以重新组一个精选集。",
    confirmText: "删除精选集",
    danger: true,
  });
  if (!ok) return;
  try {
    await api.deleteAlbum(id);
    await refreshAlbums();
  } catch (e) {
    fail(errText(e));
  }
}
</script>

<template>
  <div class="modal-mask" @mousedown.self="$emit('close')">
    <div class="modal" style="width: min(920px, 94vw)">
      <header>
        <Icon name="sparkle" :size="13" /> 智能精选
        <span class="chip">{{ status?.embCount ?? 0 }}/{{ status?.imageCount ?? 0 }} 已索引</span>
        <span class="chip" :title="qModel?.modelPath || qModel?.modelName">
          画质：{{ qModel?.ready ? "本地 ONNX" : "纯 CV" }}
        </span>
        <span class="chip" :title="status?.ollamaModels.join('、')">
          Ollama {{ status?.ollamaReady ? "已检测到" : "未安装（可选）" }}
        </span>
        <span class="spacer"></span>
        <button @click="$emit('close')">✕</button>
      </header>
      <div class="body">
        <!-- 模型状态条 -->
        <div class="ai-ready" v-if="!status?.modelsReady || status.embCount < status.imageCount">
          <p v-if="!status?.modelsReady">
            首次使用需要下载 CLIP 模型（约 600 MB，仅一次，之后全本地推理）。
          </p>
          <p v-else-if="status.embCount < status.imageCount">
            有 {{ status.imageCount - status.embCount }} 张照片还没建立语义索引。
          </p>
          <button v-if="!status?.modelsReady" class="primary" :disabled="busy" @click="downloadModels">
            下载模型
          </button>
          <button v-else class="primary" :disabled="busy" @click="buildIndex">
            建立语义索引
          </button>
        </div>
        <!-- 本地 ONNX 画质模型状态 -->
        <div class="ai-ready" v-if="qModel">
          <p v-if="!qModel.ready">
            画质评分当前为纯 CV；可选接入轻量本地 ONNX 美学模型（约 13 MB，全离线融合评分）。
          </p>
          <p v-else>
            本地 ONNX 画质模型已就绪（{{ qModel.modelName }} · {{ fmtBytes(qModel.fileBytes) }}），点「质量分析」自动融合重评。
          </p>
          <button v-if="!qModel.ready" :disabled="qBusy || busy" @click="downloadQualityModel">
            {{ qBusy ? "下载中…" : "下载美学模型" }}
          </button>
          <button :disabled="qBusy || busy" @click="importQualityModel">
            {{ qModel.ready ? "更换 .onnx…" : "导入本地 .onnx…" }}
          </button>
        </div>
        <p v-if="progressMsg" class="ai-progress"><Icon name="time" :size="12" /> {{ progressMsg }}</p>
        <p v-if="error" class="import-error">{{ error }}</p>

        <div class="import-tabs" style="margin-top: var(--sp-10)">
          <button :class="{ on: tab === 'search' }" @click="tab = 'search'"><Icon name="search" :size="12" /> 语义搜索</button>
          <button :class="{ on: tab === 'select' }" @click="tab = 'select'"><Icon name="sparkle" :size="12" /> 智能精选</button>
          <button :class="{ on: tab === 'albums' }" @click="tab = 'albums'; refreshAlbums()">
            <Icon name="album" :size="12" /> 精选集 ({{ albums.length }})
          </button>
          <button :class="{ on: tab === 'agent' }" @click="tab = 'agent'"><Icon name="chat" :size="12" /> 对话选片</button>
        </div>

        <!-- 语义搜索 -->
        <div v-if="tab === 'search'">
          <div class="form-row" style="margin-top: var(--sp-12)">
            <input
              v-model="searchQuery"
              placeholder="用一句话搜照片，比如：宝宝在水里笑 / 全家福 / 户外草地"
              style="flex: 1"
              @keyup.enter="doSearch"
            />
            <button class="primary" :disabled="busy" @click="doSearch">搜索</button>
          </div>
          <p v-if="searchDone && searchResults.length === 0" class="hint">没找到相关的照片</p>
          <div class="result-grid">
            <button
              v-for="m in searchResults"
              :key="m.id"
              class="result-card"
              :title="`${m.filename} · 相似度 ${(m.score * 100).toFixed(0)}%`"
              :aria-label="`查看 ${m.filename}，相似度 ${(m.score * 100).toFixed(0)}%`"
              @click="preview = m"
            >
              <img v-if="m.thumb" :src="thumbUrl({ thumb: m.thumb } as any)" loading="lazy" />
              <span class="result-score">{{ (m.score * 100).toFixed(0) }}</span>
            </button>
          </div>
          <div v-if="searchResults.length > 0" class="form-row" style="margin-top: var(--sp-12)">
            <button class="primary" @click="toSelection(searchResults)">
              <Icon name="check" :size="12" /> 加入选区（{{ searchResults.length }} 张）
            </button>
            <span class="hint">加进主界面的选区，接着用底部动作栏批量处理</span>
          </div>
        </div>

        <!-- 智能精选 -->
        <div v-else-if="tab === 'select'">
          <div class="form-row" style="margin-top: var(--sp-12)">
            <input
              v-model="selectPrompt"
              placeholder="例：挑 12 张宝宝笑得开心的照片"
              style="flex: 1"
              @keyup.enter="doSelect"
            />
            <select v-model="selectPool">
              <option value="all">从全部照片</option>
              <option value="keep">只从已保留</option>
            </select>
            <button class="primary" :disabled="busy || !selectPrompt" @click="doSelect">生成精选</button>
          </div>
          <p v-if="selectParsed" class="hint" style="margin: var(--sp-4) 0 var(--sp-8)">{{ selectParsed }} · 按语义相关度 + 画面质量排序</p>
          <div class="result-grid">
            <button
              v-for="(m, i) in selectResults"
              :key="m.id"
              class="result-card"
              :title="m.filename"
              :aria-label="`第 ${i + 1} 张：${m.filename}`"
              @click="preview = m"
            >
              <img v-if="m.thumb" :src="thumbUrl({ thumb: m.thumb } as any)" loading="lazy" />
              <span class="rank">{{ i + 1 }}</span>
              <span class="result-score">{{ (m.score * 100).toFixed(0) }}</span>
            </button>
          </div>
          <div v-if="selectResults.length > 0" class="form-row" style="margin-top: var(--sp-14)">
            <input v-model="selectAlbumName" placeholder="精选集名字" style="flex: 1" />
            <button class="primary" @click="saveAlbum">
              <Icon v-if="albumSaved" name="check" :size="12" /> {{ albumSaved ? "已保存" : "存为精选集" }}
            </button>
            <button @click="toSelection(selectResults)">
              加入选区（{{ selectResults.length }} 张）
            </button>
          </div>
        </div>

        <!-- 对话选片 -->
        <div v-else-if="tab === 'agent'">
          <div class="form-row" style="margin-top: var(--sp-12)">
            <input
              v-model="agentPrompt"
              placeholder="跟万照聊聊：挑几张娃笑得最开心的，我要做周岁相册"
              style="flex: 1"
              @keyup.enter="doAgent"
            />
            <button class="primary" :disabled="agentBusy || !agentPrompt" @click="doAgent">
              {{ agentBusy ? "思考中…" : "发送" }}
            </button>
          </div>
          <p v-if="agentResult" class="hint" style="margin: var(--sp-6) 0">
            <Icon name="bulb" :size="12" /> {{ agentResult.reason }}（{{ agentResult.model }} 本地推理）
          </p>
          <div class="result-grid">
            <div v-for="(m, i) in agentResult?.items ?? []" :key="m.id" class="result-card">
              <img v-if="m.thumb" :src="thumbUrl({ thumb: m.thumb } as any)" loading="lazy" />
              <span class="rank">{{ i + 1 }}</span>
            </div>
          </div>
          <div v-if="(agentResult?.items.length ?? 0) > 0" class="form-row" style="margin-top: var(--sp-12)">
            <button class="primary" @click="toSelection(agentResult ? agentResult.items : [])">
              <Icon name="check" :size="12" /> 加入选区（{{ agentResult?.items.length ?? 0 }} 张）
            </button>
          </div>
        </div>

        <!-- 精选集列表 -->
        <div v-else>
          <p v-if="albums.length === 0" class="hint" style="margin-top: var(--sp-12)">还没有精选集——用「智能精选」生成一个吧</p>
          <div v-for="a in albums" :key="a.id" class="source-row">
            <b>{{ a.name }}</b>
            <span class="hint">{{ a.count }} 张</span>
            <span class="hint">{{ fmtTime(a.createdAt) }}</span>
            <span class="spacer"></span>
            <button style="padding: var(--sp-4) var(--sp-10)" @click="emit('browseAlbum', a)">网格浏览</button>
            <button style="padding: var(--sp-4) var(--sp-10)" @click="openAlbumDetail(a)">查看</button>
            <button class="danger" style="padding: var(--sp-4) var(--sp-10)" @click="removeAlbum(a.id)">删除精选集</button>
          </div>
        </div>
      </div>

      <!-- 精选集详情 -->
      <div v-if="openAlbum" class="album-detail">
        <header>
          <b>{{ openAlbum.name }}</b> · {{ openAlbum.items.length }} 张
          <span class="spacer"></span>
          <button @click="emit('browseAlbum', openAlbum.album)">在网格中浏览</button>
          <button @click="toSelection(openAlbum.items)">加入选区（{{ openAlbum.items.length }} 张）</button>
          <button @click="openAlbum = null">收起</button>
        </header>
        <div class="result-grid">
          <div v-for="m in openAlbum.items" :key="m.id" class="result-card">
            <img v-if="m.thumb" :src="thumbUrl({ thumb: m.thumb } as any)" loading="lazy" />
            <span class="result-score">{{ (m.score * 100).toFixed(0) }}</span>
          </div>
        </div>
      </div>
    </div>

    <!-- 单张预览：点搜索结果看大图 -->
    <div v-if="preview" class="wp-preview" @click.self="preview = null">
      <div class="wp-preview-card" role="dialog" aria-modal="true" :aria-label="preview.filename">
        <img v-if="preview.preview || preview.thumb" :src="thumbUrl({ preview: preview.preview, thumb: preview.thumb } as any)" />
        <div class="wp-preview-meta">
          <b>{{ preview.filename }}</b>
          <span class="hint">{{ fmtTime(preview.effTime) }}</span>
          <span class="spacer"></span>
          <span class="hint">相似度 {{ (preview.score * 100).toFixed(0) }}%</span>
          <button class="ghost" @click="preview = null">关闭 ⌘.</button>
        </div>
      </div>
    </div>
  </div>
</template>

<style scoped>
.wp-preview {
  position: fixed;
  inset: 0;
  z-index: var(--z-overlay);
  background: var(--glass-strong);
  display: grid;
  place-items: center;
  padding: var(--sp-24);
}
.wp-preview-card {
  max-width: min(880px, 92vw);
  max-height: 86vh;
  background: var(--surface-1);
  border: 0.5px solid var(--border-1);
  border-radius: var(--r-md);
  box-shadow: var(--shadow-2);
  overflow: hidden;
  display: flex;
  flex-direction: column;
}
.wp-preview-card img {
  max-height: 72vh;
  object-fit: contain;
  background: var(--surface-2);
}
.wp-preview-meta {
  display: flex;
  align-items: center;
  gap: var(--sp-10);
  padding: var(--sp-10) var(--sp-14);
  border-top: 0.5px solid var(--border-1);
  font-size: var(--fs-2);
}
.wp-preview-meta .spacer { flex: 1; }
.ai-ready {
  background: var(--accent-soft);
  border: 0.5px solid var(--accent);
  border-radius: var(--r-sm);
  padding: var(--sp-12) var(--sp-16);
  display: flex;
  align-items: center;
  gap: var(--sp-14);
  color: var(--text-3);
  font-size: 13px;
}
.ai-ready p { flex: 1; line-height: 1.6; }
.ai-progress { color: var(--accent-ink); font-size: var(--fs-2); margin-top: var(--sp-8); }
.result-grid {
  display: grid;
  grid-template-columns: repeat(auto-fill, minmax(120px, 1fr));
  gap: var(--sp-10);
  margin-top: var(--sp-12);
  max-height: 42vh;
  overflow-y: auto;
}
.result-card {
  position: relative;
  border-radius: var(--r-sm);
  overflow: hidden;
  background: var(--surface-2);
  aspect-ratio: 1;
}
.result-card img { width: 100%; height: 100%; object-fit: cover; display: block; }
.result-score {
  position: absolute;
  bottom: 5px;
  right: 5px;
  font-size: 11px;
  background: var(--glass-strong);
  color: var(--on-dark);
  padding: var(--sp-1) var(--sp-7);
  border-radius: var(--r-xs);
  font-variant-numeric: tabular-nums;
}
.rank {
  position: absolute;
  top: 5px;
  left: 5px;
  font-size: 12px;
  font-weight: 500;
  background: var(--accent);
  color: var(--on-accent);
  width: 22px;
  height: 22px;
  border-radius: 50%;
  display: grid;
  place-items: center;
}
.album-detail {
  border-top: 0.5px solid var(--border-1);
  padding: var(--sp-12) var(--sp-18) var(--sp-16);
  max-height: 40vh;
  overflow-y: auto;
}
.album-detail header {
  display: flex;
  align-items: center;
  gap: var(--sp-10);
  padding: 0 0 var(--sp-8);
  background: transparent;
  border: none;
}
</style>