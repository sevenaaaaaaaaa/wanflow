<script setup lang="ts">
import { computed, onMounted, reactive, ref } from "vue";
import { open } from "@tauri-apps/plugin-dialog";
import { api, type SyncConfigInput, type SyncReport, type SyncStatus, type SyncTransport } from "../api";
import { errText } from "../errors";
import { askConfirm } from "../confirm";
import Icon from "./Icon.vue";

const emit = defineEmits<{ close: []; synced: [report: SyncReport] }>();

const status = ref<SyncStatus | null>(null);
const loading = ref(true);
const busy = ref(false);
const syncing = ref(false);
const editing = ref(false);
const error = ref("");
const notice = ref("");

const form = reactive({
  transport: "folder" as SyncTransport,
  actor: "",
  deviceName: "",
  folderPath: "",
  url: "",
  username: "",
  password: "",
  remotePath: "WanFlow",
  cloudUrl: "",
  token: "",
  workspaceId: "",
  workspaceName: "",
});

const transports: { key: SyncTransport; label: string; icon: string; desc: string }[] = [
  {
    key: "folder",
    label: "网盘 / NAS 目录",
    icon: "folder",
    desc: "适合 iCloud Drive、OneDrive、Dropbox、坚果云同步盘，或已经挂载到本机的 NAS 共享文件夹。所有设备选同一个目录即可，不需要服务器。",
  },
  {
    key: "webdav",
    label: "WebDAV",
    icon: "layers",
    desc: "适合群晖、威联通、Nextcloud、Alist 等已有 WebDAV 服务。WanFlow 会在远端目录下写 wanflow-sync.json 和设备日志，不会上传原图。",
  },
  {
    key: "cloud",
    label: "云服务",
    icon: "cloud",
    desc: "使用自托管的 WanFlow 同步中转（仓库里的 sync-server，可 Docker 部署到 VPS / 家庭服务器）。需要服务地址和访问令牌。",
  },
];

const activeTransport = computed(
  () => transports.find((t) => t.key === form.transport) ?? transports[0],
);

function transportLabel(t: string | null | undefined): string {
  return transports.find((x) => x.key === t)?.label ?? t ?? "—";
}

function platformLabel(p: string): string {
  const map: Record<string, string> = {
    macos: "Mac",
    windows: "Windows",
    android: "Android",
    ios: "iOS",
    linux: "Linux",
  };
  return map[p] ?? p ?? "未知";
}

function fmtTime(ts: number): string {
  return new Date(ts * 1000).toLocaleString("zh-CN", {
    month: "2-digit",
    day: "2-digit",
    hour: "2-digit",
    minute: "2-digit",
  });
}

function appliedText(r: SyncReport): string {
  const a = r.applied;
  const parts: string[] = [];
  if (a.decisions) parts.push(`取舍 ${a.decisions}`);
  if (a.stars) parts.push(`星级 ${a.stars}`);
  if (a.times) parts.push(`时间 ${a.times}`);
  if (a.tags) parts.push(`标签 ${a.tags}`);
  if (a.albums) parts.push(`精选集 ${a.albums}`);
  if (a.projects) parts.push(`项目 ${a.projects}`);
  return parts.join(" · ");
}

function fillForm(s: SyncStatus) {
  const mobilePlatform = s.platform === "ios" || s.platform === "android";
  form.transport = s.transport ?? (mobilePlatform ? "cloud" : "folder");
  form.actor = s.configured ? s.actor : "";
  form.deviceName = s.configured ? s.deviceName : "";
  form.folderPath = s.folderPath ?? "";
  form.url = s.url ?? "";
  form.username = s.username ?? "";
  form.password = "";
  form.remotePath = s.remotePath || "WanFlow";
  form.cloudUrl = s.cloudUrl ?? "";
  form.token = "";
  form.workspaceId = s.configured ? s.workspaceId ?? "" : "";
  form.workspaceName = "";
}

async function load() {
  loading.value = true;
  error.value = "";
  try {
    const s = await api.syncStatus();
    status.value = s;
    fillForm(s);
    editing.value = !s.configured;
  } catch (e) {
    error.value = errText(e);
    editing.value = true;
  } finally {
    loading.value = false;
  }
}

async function pickFolder() {
  try {
    const picked = await open({
      directory: true,
      title: "选择同步文件夹（每台设备选同一个目录）",
    });
    if (typeof picked === "string" && picked) form.folderPath = picked;
  } catch {
    error.value = "当前平台没有目录选择器，请直接填写文件夹路径";
  }
}

async function submit() {
  if (busy.value || syncing.value) return;
  error.value = "";
  notice.value = "";
  const input: SyncConfigInput = {
    transport: form.transport,
    actor: form.actor.trim() || undefined,
    deviceName: form.deviceName.trim() || undefined,
  };
  if (form.transport === "folder") {
    if (!form.folderPath.trim()) {
      error.value = "请选择或填写同步文件夹";
      return;
    }
    input.folderPath = form.folderPath.trim();
    input.workspaceName = form.workspaceName.trim() || undefined;
  } else if (form.transport === "webdav") {
    if (!form.url.trim()) {
      error.value = "请填写 WebDAV 地址";
      return;
    }
    input.url = form.url.trim();
    input.username = form.username.trim();
    input.password = form.password || undefined;
    input.remotePath = form.remotePath.trim() || undefined;
    input.workspaceName = form.workspaceName.trim() || undefined;
  } else {
    if (!form.cloudUrl.trim()) {
      error.value = "请填写云服务地址";
      return;
    }
    input.cloudUrl = form.cloudUrl.trim();
    input.token = form.token || undefined;
    input.workspaceId = form.workspaceId.trim() || undefined;
    input.workspaceName = form.workspaceName.trim() || undefined;
  }
  busy.value = true;
  try {
    const s = await api.syncConfigure(input);
    status.value = s;
    fillForm(s);
    editing.value = false;
    notice.value = `已连接同步空间「${s.workspaceName ?? "同步空间"}」。点「立即同步」开始合并修改。`;
  } catch (e) {
    error.value = errText(e);
  } finally {
    busy.value = false;
  }
}

async function runSync() {
  if (syncing.value || busy.value) return;
  syncing.value = true;
  error.value = "";
  notice.value = "";
  try {
    const r = await api.syncNow();
    status.value = await api.syncStatus();
    emit("synced", r);
  } catch (e) {
    error.value = errText(e);
  } finally {
    syncing.value = false;
  }
}

async function disconnect() {
  if (busy.value || syncing.value) return;
  const ok = await askConfirm({
    title: "断开这个同步空间？",
    body: "本机已有的照片、取舍、标签、精选集和项目都会保留，只是不再和这台设备同步。",
    reassure: "共享空间里的其他设备日志不会被删除，之后可以重新连接同一个空间继续同步。",
    confirmText: "断开同步",
    danger: true,
  });
  if (!ok) return;
  busy.value = true;
  error.value = "";
  notice.value = "";
  try {
    const s = await api.syncDisconnect();
    status.value = s;
    fillForm(s);
    editing.value = true;
    notice.value = "已断开同步（本地整理结果不受影响）";
  } catch (e) {
    error.value = errText(e);
  } finally {
    busy.value = false;
  }
}

async function copyId() {
  const id = status.value?.workspaceId;
  if (!id) return;
  try {
    await navigator.clipboard.writeText(id);
    notice.value = "空间 ID 已复制到剪贴板";
  } catch {
    notice.value = `空间 ID：${id}`;
  }
}

onMounted(load);
</script>

<template>
  <div class="modal-mask" @mousedown.self="emit('close')">
    <div class="modal sync-modal" role="dialog" aria-modal="true" aria-labelledby="sync-title">
      <header>
        <Icon name="sync" :size="16" />
        <h2 id="sync-title">跨设备同步与协作</h2>
        <span class="spacer"></span>
        <button class="icon-btn close" aria-label="关闭" @click="emit('close')">
          <Icon name="x" :size="14" />
        </button>
      </header>

      <div class="body">
        <p v-if="loading" class="hint">正在读取同步配置…</p>

        <template v-else-if="status?.configured && !editing">
          <section class="card">
            <div class="card-head">
              <Icon name="sync" :size="14" />
              <strong>{{ status.workspaceName || "同步空间" }}</strong>
              <span class="badge">已连接</span>
            </div>
            <div class="kv">
              <span>承载方式</span>
              <span>{{ transportLabel(status.transport) }}</span>
            </div>
            <div class="kv">
              <span>空间 ID</span>
              <span class="mono">
                {{ status.workspaceId || "—" }}
                <button v-if="status.workspaceId" class="link" @click="copyId">复制</button>
              </span>
            </div>
            <div class="kv"><span>我的称呼</span><span>{{ status.actor }}</span></div>
            <div class="kv">
              <span>本机</span>
              <span>{{ status.deviceName }} · {{ platformLabel(status.platform) }}</span>
            </div>
            <div class="kv">
              <span>上次同步</span>
              <span>{{ status.lastSyncAt ? fmtTime(status.lastSyncAt) : "还没同步过" }}</span>
            </div>
            <div class="kv"><span>本机操作日志</span><span>{{ status.opCount }} 条</span></div>
          </section>

          <div class="actions-row">
            <button class="primary" :disabled="syncing || busy" @click="runSync">
              {{ syncing ? "同步中…" : "立即同步" }}
            </button>
            <button class="ghost" :disabled="syncing || busy" @click="editing = true">修改设置</button>
            <button class="ghost danger" :disabled="syncing || busy" @click="disconnect">断开同步</button>
          </div>

          <p v-if="status.lastReport" class="report">
            <span class="report-head">上次结果</span>
            <span>{{ status.lastReport.message }}</span>
            <span v-if="appliedText(status.lastReport)" class="report-detail">
              {{ appliedText(status.lastReport) }}
            </span>
          </p>

          <section v-if="status.peers.length" class="card">
            <div class="card-head">
              <Icon name="users" :size="14" />
              <strong>已连接的设备</strong>
              <span class="peer-count">{{ status.peers.length }} 台</span>
            </div>
            <div v-for="p in status.peers" :key="p.deviceUid" class="peer">
              <div class="peer-main">
                <span class="peer-actor">{{ p.actor }}</span>
                <span v-if="p.isSelf" class="badge">本机</span>
                <span class="peer-dev">{{ p.deviceName }} · {{ platformLabel(p.platform) }}</span>
              </div>
              <div class="peer-meta">
                {{ p.opCount }} 条操作 · {{ p.updatedAt ? fmtTime(p.updatedAt) : "—" }}
              </div>
            </div>
          </section>

          <p class="hint">
            同步范围：取舍、星级、拍摄时间修正、标签、精选集、手工项目与可移植的智能项目。原图不会上传；
            AI 评分、面孔聚类、本机设备时钟偏移只在各自设备保存。
          </p>
        </template>

        <template v-else>
          <p class="hint">
            三选一承载工程文件：共享同步目录（网盘 / 挂载 NAS）、WebDAV（NAS / Alist / Nextcloud），或自托管云服务。
            只有元数据日志会同步，照片原文件一个字节都不会动。
          </p>

          <div class="seg transport-seg" role="tablist" aria-label="同步方式">
            <button
              v-for="t in transports"
              :key="t.key"
              type="button"
              :class="{ on: form.transport === t.key }"
              @click="form.transport = t.key"
            >
              <Icon :name="t.icon" :size="14" />
              {{ t.label }}
            </button>
          </div>
          <p class="transport-desc">{{ activeTransport.desc }}</p>

          <div class="form-grid">
            <label class="field">
              <span>我的称呼</span>
              <input v-model="form.actor" type="text" maxlength="40" placeholder="比如：爸爸、妈妈" />
            </label>
            <label class="field">
              <span>设备名称</span>
              <input
                v-model="form.deviceName"
                type="text"
                maxlength="60"
                :placeholder="status?.deviceName || '本机'"
              />
            </label>

            <template v-if="form.transport === 'folder'">
              <label class="field wide">
                <span>同步文件夹</span>
                <div class="path-row">
                  <input
                    v-model="form.folderPath"
                    type="text"
                    placeholder="例如 iCloud Drive/WanFlow 或 NAS 挂载路径"
                  />
                  <button type="button" class="ghost" :disabled="busy" @click="pickFolder">
                    选择目录…
                  </button>
                </div>
              </label>
              <label class="field wide">
                <span>空间名称（首次创建时生效）</span>
                <input v-model="form.workspaceName" type="text" maxlength="60" placeholder="家庭照片协作空间" />
              </label>
            </template>

            <template v-else-if="form.transport === 'webdav'">
              <label class="field wide">
                <span>WebDAV 地址</span>
                <input v-model="form.url" type="url" placeholder="https://nas.example.com:5006" />
              </label>
              <label class="field">
                <span>用户名</span>
                <input v-model="form.username" type="text" autocomplete="username" />
              </label>
              <label class="field">
                <span>密码</span>
                <input
                  v-model="form.password"
                  type="password"
                  autocomplete="current-password"
                  :placeholder="status?.hasSecret && status.transport === 'webdav' ? '已保存，留空沿用' : ''"
                />
              </label>
              <label class="field wide">
                <span>远端目录</span>
                <input v-model="form.remotePath" type="text" placeholder="WanFlow" />
              </label>
              <label class="field wide">
                <span>空间名称（首次创建时生效）</span>
                <input v-model="form.workspaceName" type="text" maxlength="60" placeholder="家庭照片协作空间" />
              </label>
            </template>

            <template v-else>
              <label class="field wide">
                <span>云服务地址</span>
                <input v-model="form.cloudUrl" type="url" placeholder="https://sync.example.com" />
              </label>
              <label class="field wide">
                <span>访问令牌</span>
                <input
                  v-model="form.token"
                  type="password"
                  autocomplete="off"
                  :placeholder="
                    status?.hasSecret && status.transport === 'cloud'
                      ? '已保存，留空沿用'
                      : '服务端设置的 WANFLOW_SYNC_TOKEN'
                  "
                />
              </label>
              <label class="field">
                <span>空间 ID（加入已有空间时填）</span>
                <input v-model="form.workspaceId" type="text" placeholder="留空 = 新建空间" />
              </label>
              <label class="field">
                <span>空间名称（新建时用）</span>
                <input v-model="form.workspaceName" type="text" maxlength="60" placeholder="家庭照片协作空间" />
              </label>
            </template>
          </div>

          <p class="hint">
            连接只验证读写并创建 / 读取同步清单；保存后还需要点一次「立即同步」。密码和令牌只保存在本机旁车数据库，
            不会写进共享空间，也不会在其他设备的界面里显示。
          </p>
          <p v-if="status?.configured && status.workspaceId" class="hint">
            当前空间 ID：<span class="mono">{{ status.workspaceId }}</span>。网盘 / WebDAV 的其他设备选择同一目录或地址即可；
            云服务的其他设备需要填这个空间 ID。
          </p>

          <div class="actions-row">
            <button class="primary" :disabled="busy || syncing" @click="submit">
              {{ busy ? "连接中…" : status?.configured ? "保存设置" : "连接同步空间" }}
            </button>
            <button v-if="status?.configured" class="ghost" :disabled="busy" @click="editing = false">
              取消
            </button>
          </div>
        </template>

        <p v-if="error" class="err" role="alert">{{ error }}</p>
        <p v-if="notice" class="notice" role="status">{{ notice }}</p>
      </div>
    </div>
  </div>
</template>

<style scoped>
.sync-modal {
  width: min(680px, 92vw);
}
.sync-modal .body {
  display: flex;
  flex-direction: column;
  gap: var(--sp-12);
}
.card {
  display: flex;
  flex-direction: column;
  gap: var(--sp-6);
  padding: var(--sp-12);
  border: 0.5px solid var(--border-1);
  border-radius: var(--r-md);
  background: var(--surface-2);
}
.card-head {
  display: flex;
  align-items: center;
  gap: var(--sp-8);
  color: var(--text-1);
  font-size: var(--fs-3);
}
.card-head strong {
  font-weight: 500;
}
.badge {
  padding: 0 var(--sp-8);
  border-radius: var(--r-pill);
  background: var(--accent-soft);
  color: var(--accent-ink);
  font-size: var(--fs-1);
  line-height: 1.8;
}
.peer-count {
  margin-left: auto;
  color: var(--text-3);
  font-size: var(--fs-2);
}
.kv {
  display: flex;
  align-items: baseline;
  justify-content: space-between;
  gap: var(--sp-12);
  font-size: var(--fs-2);
  color: var(--text-2);
}
.kv > span:first-child {
  flex: none;
  color: var(--text-3);
}
.kv > span:last-child {
  min-width: 0;
  text-align: right;
  overflow-wrap: anywhere;
}
.mono {
  font-family: var(--font-mono);
  font-size: var(--fs-1);
  color: var(--text-2);
}
.link {
  margin-left: var(--sp-6);
  padding: 0 var(--sp-6);
  height: 20px;
  border: 0;
  border-radius: var(--r-xs);
  background: transparent;
  color: var(--accent-ink);
  font-size: var(--fs-1);
  cursor: pointer;
}
.link:hover {
  background: var(--accent-soft);
}
.actions-row {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: var(--sp-8);
}
.actions-row button {
  height: 30px;
  padding: 0 var(--sp-12);
  font-size: var(--fs-2);
}
.danger {
  color: var(--danger-ink);
}
.danger:hover {
  background: var(--danger-soft);
  color: var(--danger-ink);
}
.report {
  display: flex;
  flex-direction: column;
  gap: var(--sp-4);
  margin: 0;
  padding: var(--sp-10) var(--sp-12);
  border-left: 2px solid var(--accent);
  border-radius: var(--r-xs);
  background: var(--accent-soft);
  color: var(--text-1);
  font-size: var(--fs-2);
  line-height: var(--lh-2);
}
.report-head {
  color: var(--accent-ink);
  font-size: var(--fs-1);
  letter-spacing: .04em;
}
.report-detail {
  color: var(--text-2);
  font-size: var(--fs-1);
}
.peer {
  padding: var(--sp-6) 0;
  border-top: 0.5px solid var(--border-1);
}
.peer:first-of-type {
  border-top: 0;
}
.peer-main {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: var(--sp-6);
  font-size: var(--fs-2);
  color: var(--text-1);
}
.peer-actor {
  font-weight: 500;
}
.peer-dev {
  color: var(--text-3);
}
.peer-meta {
  margin-top: var(--sp-2);
  color: var(--text-4);
  font-size: var(--fs-1);
  font-family: var(--font-mono);
}
.transport-seg {
  display: flex;
  flex-wrap: wrap;
  gap: var(--sp-4);
  padding: var(--sp-4);
  border: 0.5px solid var(--border-1);
  border-radius: var(--r-sm);
  background: var(--surface-2);
  width: fit-content;
  max-width: 100%;
}
.transport-seg button {
  display: inline-flex;
  align-items: center;
  gap: var(--sp-6);
  height: 28px;
  padding: 0 var(--sp-10);
  border: 0.5px solid transparent;
  border-radius: var(--r-xs);
  background: transparent;
  color: var(--text-3);
  font-size: var(--fs-2);
  cursor: pointer;
}
.transport-seg button:hover {
  color: var(--text-1);
  background: var(--hover);
}
.transport-seg button.on {
  background: var(--surface-1);
  border-color: var(--border-2);
  color: var(--text-1);
}
.transport-desc {
  margin: 0;
  color: var(--text-3);
  font-size: var(--fs-2);
  line-height: var(--lh-2);
}
.form-grid {
  display: grid;
  grid-template-columns: minmax(0, 1fr) minmax(0, 1fr);
  gap: var(--sp-10);
}
.field {
  display: flex;
  flex-direction: column;
  gap: var(--sp-4);
  min-width: 0;
  color: var(--text-3);
  font-size: var(--fs-2);
}
.field.wide {
  grid-column: 1 / -1;
}
.field input {
  width: 100%;
  box-sizing: border-box;
  height: 32px;
  padding: 0 var(--sp-10);
  border: 0.5px solid var(--border-1);
  border-radius: var(--r-sm);
  background: var(--bg-0);
  color: var(--text-1);
  font-size: var(--fs-2);
}
.field input:hover {
  border-color: var(--border-2);
}
.field input:focus {
  outline: none;
  border-color: var(--accent);
}
.path-row {
  display: flex;
  align-items: center;
  gap: var(--sp-8);
}
.path-row input {
  flex: 1;
  min-width: 0;
}
.path-row button {
  flex: none;
  height: 32px;
  padding: 0 var(--sp-10);
  font-size: var(--fs-2);
}
.err {
  margin: 0;
  color: var(--danger-ink);
  font-size: var(--fs-2);
  line-height: var(--lh-2);
}
.notice {
  margin: 0;
  padding: var(--sp-8) var(--sp-10);
  border-radius: var(--r-sm);
  background: var(--ok-soft);
  color: var(--ok-ink);
  font-size: var(--fs-2);
  line-height: var(--lh-2);
}
.hint {
  margin: 0;
  line-height: var(--lh-2);
}

@media (max-width: 860px) {
  .form-grid {
    grid-template-columns: minmax(0, 1fr);
  }
}
@media (max-width: 640px) {
  .sync-modal .body {
    gap: var(--sp-10);
  }
  .transport-seg {
    width: 100%;
    box-sizing: border-box;
  }
  .transport-seg button {
    flex: 1 1 auto;
    justify-content: center;
  }
  .path-row {
    flex-wrap: wrap;
  }
  .path-row button {
    width: 100%;
  }
  .kv {
    flex-direction: column;
    gap: var(--sp-2);
  }
  .kv > span:last-child {
    text-align: left;
  }
}
</style>
