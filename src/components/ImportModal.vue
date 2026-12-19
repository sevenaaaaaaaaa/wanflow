<script setup lang="ts">
import { onMounted, ref } from "vue";
import { open } from "@tauri-apps/plugin-dialog";
import { api, fmtTime, type SourceItem } from "../api";
import { errText } from "../errors";
import { askConfirm } from "../confirm";
import Icon from "./Icon.vue";

const props = withDefaults(defineProps<{ initialTab?: "folder" | "photos" | "webdav" | "qq" | "manage" }>(), {
  initialTab: "folder",
});
const emit = defineEmits<{ close: []; started: [] }>();

const tab = ref(props.initialTab);
const sources = ref<SourceItem[]>([]);
const error = ref("");
const busy = ref(false);

// WebDAV 表单
const davUrl = ref("");
const davUser = ref("");
const davPass = ref("");
const davPath = ref("");
const photoLibrary = ref("");

const KIND_LABEL: Record<string, string> = {
  folder: "本地文件夹",
  photos: "照片图库",
  webdav: "网盘",
  qq: "QQ·微信",
};

const CAP_LABEL: Record<string, string> = {
  reference: "本地引用",
  remote: "远端暂存",
  incremental: "增量同步",
  metadata: "含元数据",
};

function capLabels(caps: string[]): string[] {
  return caps.filter((c) => c in CAP_LABEL).map((c) => CAP_LABEL[c]);
}

async function refreshSources() {
  sources.value = await api.listSources();
}
onMounted(refreshSources);

function fail(e: unknown) {
  error.value = errText(e);
  busy.value = false;
}

async function pickFolder(kind: "folder" | "qq") {
  error.value = "";
  const dirPath = await open({
    directory: true,
    title: kind === "qq" ? "选择 QQ/微信导出目录" : "选择照片文件夹",
  });
  if (!dirPath) return;
  const name = String(dirPath).split("/").filter(Boolean).pop() ?? String(dirPath);
  try {
    busy.value = true;
    await api.importFolder(String(dirPath), kind, name);
    emit("started");
  } catch (e) {
    fail(e);
  }
}

async function importPhotos() {
  error.value = "";
  try {
    busy.value = true;
    await api.importPhotosLibrary(photoLibrary.value || undefined);
    emit("started");
  } catch (e) {
    fail(e);
  }
}

async function pickPhotosLibrary() {
  error.value = "";
  const dirPath = await open({
    directory: true,
    title: "选择照片图库（.photoslibrary）",
  });
  if (!dirPath) return;
  photoLibrary.value = String(dirPath).replace(/\/+$/, "");
}

async function importDav() {
  error.value = "";
  if (!davUrl.value || !davUser.value) {
    error.value = "请填写地址和用户名";
    return;
  }
  try {
    busy.value = true;
    await api.importWebdav({
      url: davUrl.value,
      username: davUser.value,
      password: davPass.value,
      remotePath: davPath.value,
    });
    emit("started");
  } catch (e) {
    fail(e);
  }
}

async function rescan(id: number) {
  error.value = "";
  try {
    busy.value = true;
    await api.rescanSource(id);
    emit("started");
  } catch (e) {
    fail(e);
  }
}

async function unlink(id: number) {
  const src = sources.value.find((x) => x.id === id);
  const ok = await askConfirm({
    title: `解除来源「${src?.label ?? ""}」？`,
    body: "只是把这个文件夹从 WanFlow 里移除，不再扫描它。",
    reassure: "原始照片一个字节都不会被删除或移动；已做的挑选记录也保留。",
    confirmText: "解除",
    danger: true,
  });
  if (!ok) return;
  try {
    await api.unlinkSource(id);
    await refreshSources();
  } catch (e) {
    fail(errText(e));
  }
}

defineExpose({ refreshSources, fail });
</script>

<template>
  <div class="modal-mask" @mousedown.self="$emit('close')">
    <div class="modal">
      <header>
        导入照片 / 视频
        <span class="spacer"></span>
        <button @click="$emit('close')">✕</button>
      </header>
      <div class="body">
        <div class="import-tabs">
          <button :class="{ on: tab === 'folder' }" @click="tab = 'folder'"><Icon name="folder" :size="14" /> 本地文件夹</button>
          <button :class="{ on: tab === 'photos' }" @click="tab = 'photos'"><Icon name="image" :size="14" /> 照片图库</button>
          <button :class="{ on: tab === 'webdav' }" @click="tab = 'webdav'"><Icon name="cloud" :size="14" /> 网盘 WebDAV</button>
          <button :class="{ on: tab === 'qq' }" @click="tab = 'qq'"><Icon name="chat" :size="14" /> QQ·微信</button>
          <button :class="{ on: tab === 'manage' }" @click="tab = 'manage'"><Icon name="layers" :size="14" /> 来源 ({{ sources.length }})</button>
        </div>

        <p v-if="error" class="import-error">{{ error }}</p>

        <div v-if="tab === 'folder'" class="import-pane">
          <p class="import-desc">
            选择电脑上的任意文件夹，WanFlow 会建立索引而<b>不移动、不修改</b>任何原文件。<br />
            自动去重、从文件名和 EXIF 恢复拍摄时间。
          </p>
          <button class="primary" :disabled="busy" @click="pickFolder('folder')">选择文件夹并导入</button>
        </div>

        <div v-else-if="tab === 'photos'" class="import-pane">
          <p class="import-desc">
            直接读取 macOS 照片图库中的<b>原片</b>（引用式，不复制不修改）。<br />
            iCloud 未下载到本地的照片会自动跳过，之后可重新导入。
          </p>
          <div class="form-row">
            <label>图库</label>
            <input v-model="photoLibrary" placeholder="默认：~/Pictures/Photos Library.photoslibrary" style="flex: 1" />
            <button :disabled="busy" @click="pickPhotosLibrary">选择图库…</button>
            <button v-if="photoLibrary" :disabled="busy" @click="photoLibrary = ''">用默认</button>
          </div>
          <button class="primary" :disabled="busy" @click="importPhotos">导入照片图库</button>
          <p class="hint" style="margin-top: var(--sp-10)">
            安装过 osxphotos 则能保留原始文件名；未安装也能导入（用 EXIF 时间，无需任何依赖）。
          </p>
        </div>

        <div v-else-if="tab === 'webdav'" class="import-pane">
          <p class="import-desc">
            支持 Alist / 群晖 / 坚果云等任何 WebDAV 服务。<br />
            用 <a href="https://alistgo.com" target="_blank">Alist</a> 可把百度网盘、阿里云盘、夸克一键变成 WebDAV。
          </p>
          <div class="form-row"><label>地址</label><input v-model="davUrl" placeholder="https://dav.example.com/dav/" style="flex: 1" /></div>
          <div class="form-row"><label>用户名</label><input v-model="davUser" style="flex: 1" /></div>
          <div class="form-row"><label>密码</label><input v-model="davPass" type="password" placeholder="应用密码/授权码" style="flex: 1" /></div>
          <div class="form-row"><label>远程目录</label><input v-model="davPath" placeholder="留空 = 根目录，如 photos/2023/" style="flex: 1" /></div>
          <p class="hint">密码只存进系统钥匙串，WanFlow 不上传、不落盘。导入的文件复制到本地暂存区并保留原始拍摄时间。</p>
          <button class="primary" :disabled="busy" style="margin-top: var(--sp-8)" @click="importDav">连接并导入</button>
        </div>

        <div v-else-if="tab === 'qq'" class="import-pane">
          <p class="import-desc">
            导入用 <b>企鹅相册（QzonePhoto）</b>、QQ 空间导出助手等工具下载到本地的 QQ 空间照片。<br />
            这些照片普遍丢失了 EXIF，WanFlow 会从文件名时间戳自动恢复拍摄时间。
          </p>
          <button class="primary" :disabled="busy" @click="pickFolder('qq')">选择导出目录并导入</button>
        </div>

        <div v-else class="import-pane">
          <p v-if="sources.length === 0" class="hint">还没有导入过任何来源</p>
          <div v-for="s in sources" :key="s.id" class="source-row">
            <span>{{ KIND_LABEL[s.kind] ?? s.kind }}</span>
            <b :title="s.rootPath ?? s.url ?? ''">{{ s.label }}</b>
            <span class="hint">{{ s.mediaCount }} 张</span>
            <span class="hint" v-if="s.deviceName">{{ s.deviceName }}</span>
            <span v-for="cap in capLabels(s.capabilities)" :key="cap" class="cap-chip">{{ cap }}</span>
            <span v-if="s.duplicateOf !== null" class="dup-warning" :title="`与来源 #${s.duplicateOf} 路径相同，可解除其中一个`">旧重复来源</span>
            <span class="hint">{{ s.lastScanned ? "上次同步 " + fmtTime(s.lastScanned) : "未同步" }}</span>
            <span class="spacer"></span>
            <button style="padding: var(--sp-4) var(--sp-10)" :disabled="busy" @click="rescan(s.id)">重新同步</button>
            <button class="danger" style="padding: var(--sp-4) var(--sp-10)" title="文件与决策保留，仅解除关联" @click="unlink(s.id)">解除</button>
          </div>
        </div>
      </div>
    </div>
  </div>
</template>

<style scoped>
.import-tabs { display: flex; gap: var(--sp-6); flex-wrap: wrap; margin-bottom: var(--sp-14); }
.import-tabs button { border-radius: 8px; display: inline-flex; align-items: center; gap: var(--sp-6); }
.import-tabs button.on { background: var(--accent); border-color: var(--accent); color: var(--on-accent); }
.import-desc { color: var(--text-3); line-height: 1.8; margin-bottom: var(--sp-14); font-size: 13px; }
.import-error { color: var(--danger-ink); margin-bottom: var(--sp-12); }
.source-row {
  display: flex;
  align-items: center;
  gap: var(--sp-10);
  padding: var(--sp-9) var(--sp-6);
  border-bottom: 0.5px solid var(--border-1);
  font-size: 13px;
  flex-wrap: wrap;
}
.cap-chip {
  padding: var(--sp-2) var(--sp-7);
  border: 0.5px solid var(--border-1);
  border-radius: 999px;
  color: var(--text-3);
  font-size: 11px;
  white-space: nowrap;
}
.dup-warning { color: var(--danger-ink); font-size: 12px; white-space: nowrap; }
</style>