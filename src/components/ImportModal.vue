<script setup lang="ts">
import { onMounted, ref } from "vue";
import { open } from "@tauri-apps/plugin-dialog";
import { api, fmtTime, type DeviceItem, type FamilyMember, type SourceItem } from "../api";
import { errText } from "../errors";
import { askConfirm } from "../confirm";
import Icon from "./Icon.vue";

const props = withDefaults(defineProps<{ initialTab?: "folder" | "photos" | "webdav" | "qq" | "manage" }>(), {
  initialTab: "folder",
});
const emit = defineEmits<{
  close: [];
  started: [];
  browseSource: [source: { id: number; label: string }];
  browseDevice: [device: { id: number; name: string }];
  deviceTime: [deviceId: number];
}>();

const tab = ref(props.initialTab);
const isMac = ref(
  typeof navigator !== "undefined" ? /Mac/i.test(navigator.userAgent) : true,
);
const isMobile = ref(false);
const sources = ref<SourceItem[]>([]);
const devices = ref<DeviceItem[]>([]);
const members = ref<FamilyMember[]>([]);
const newDeviceName = ref("");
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
  mobile: "手机相册",
};

function fmtOffset(sec: number): string {
  const sign = sec >= 0 ? "+" : "-";
  const abs = Math.abs(sec);
  const h = Math.floor(abs / 3600);
  const m = Math.floor((abs % 3600) / 60);
  if (h && m) return `${sign}${h}时${m}分`;
  if (h) return `${sign}${h}时`;
  return `${sign}${m}分`;
}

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
async function refreshDevices() {
  devices.value = await api.listDevices();
}
onMounted(() => {
  api
    .appPlatform()
    .then((p) => {
      isMac.value = p === "macos";
      isMobile.value = p === "ios" || p === "android";
      if (isMobile.value && tab.value === "folder") tab.value = "photos";
    })
    .catch(() => {});
  void refreshSources();
  void refreshDevices();
  api.familyMembers().then((v) => (members.value = v)).catch(() => {});
});

function fail(e: unknown) {
  error.value = errText(e);
  busy.value = false;
}

async function pickFolder(kind: "folder" | "qq") {
  if (isMobile.value) {
    tab.value = "photos";
    return;
  }
  error.value = "";
  const dirPath = await open({
    directory: true,
    title: kind === "qq" ? "选择 QQ/微信导出目录" : "选择照片文件夹",
  });
  if (!dirPath) return;
  const name = String(dirPath).split(/[\\/]/).filter(Boolean).pop() ?? String(dirPath);
  try {
    busy.value = true;
    await api.importFolder(String(dirPath), kind, name);
    emit("started");
  } catch (e) {
    fail(e);
  }
}

async function pickMobileMedia() {
  error.value = "";
  try {
    busy.value = true;
    const picked = await open({
      multiple: true,
      title: "选择照片或视频",
      pickerMode: "media",
    });
    if (!picked) {
      busy.value = false;
      return;
    }
    const paths = (Array.isArray(picked) ? picked : [picked]).map(String).filter(Boolean);
    if (paths.length === 0) {
      busy.value = false;
      return;
    }
    await api.importMobileMedia(paths);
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
  photoLibrary.value = String(dirPath).replace(/[\\/]+$/, "");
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

async function addDevice() {
  error.value = "";
  const name = newDeviceName.value.trim();
  if (!name) {
    error.value = "先填设备名";
    return;
  }
  try {
    busy.value = true;
    await api.createDevice(name, null);
    newDeviceName.value = "";
    await refreshDevices();
  } catch (e) {
    fail(e);
    return;
  }
  busy.value = false;
}

async function renameDevice(d: DeviceItem, raw: string) {
  const name = raw.trim();
  if (!name || name === d.name) return;
  error.value = "";
  try {
    busy.value = true;
    await api.setDeviceName(d.id, name);
    await Promise.all([refreshDevices(), refreshSources()]);
  } catch (e) {
    fail(e);
    return;
  }
  busy.value = false;
}

async function assignOwner(d: DeviceItem, raw: string) {
  error.value = "";
  try {
    busy.value = true;
    await api.setDeviceOwner(d.id, raw ? Number(raw) : null);
    await refreshDevices();
  } catch (e) {
    fail(e);
    return;
  }
  busy.value = false;
}

async function changeSourceDevice(s: SourceItem, raw: string) {
  if (!raw) return;
  error.value = "";
  try {
    busy.value = true;
    await api.setSourceDevice(s.id, Number(raw));
    await Promise.all([refreshSources(), refreshDevices()]);
  } catch (e) {
    fail(e);
    return;
  }
  busy.value = false;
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
          <button v-if="!isMobile" :class="{ on: tab === 'folder' }" @click="tab = 'folder'"><Icon name="folder" :size="14" /> 本地文件夹</button>
          <button :class="{ on: tab === 'photos' }" @click="tab = 'photos'"><Icon name="image" :size="14" /> {{ isMobile ? "手机相册" : "照片图库" }}{{ isMac || isMobile ? "" : "（仅 macOS）" }}</button>
          <button :class="{ on: tab === 'webdav' }" @click="tab = 'webdav'"><Icon name="cloud" :size="14" /> 网盘 WebDAV</button>
          <button v-if="!isMobile" :class="{ on: tab === 'qq' }" @click="tab = 'qq'"><Icon name="chat" :size="14" /> QQ·微信</button>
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
          <template v-if="isMac">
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
          </template>
          <template v-else-if="isMobile">
            <p class="import-desc">
              从手机系统相册选择照片 / 视频。WanFlow 会把所选项目复制到 App 私有导入区再只读索引；<b>不会修改或删除相册里的原片</b>。<br />
              拍摄时间优先从文件 EXIF 恢复；视频和不带 EXIF 的图片会按文件时间排序。
            </p>
            <button class="primary" :disabled="busy" @click="pickMobileMedia">从相册选择照片 / 视频</button>
            <p class="hint" style="margin-top: var(--sp-10)">
              可多选。iOS 使用系统照片选择器，Android 使用系统文件选择器。导入后可在「来源」里查看和重新扫描。
            </p>
          </template>
          <template v-else>
            <p class="import-desc">
              直接读取系统「照片」图库目前仅支持 macOS。<br />
              Windows 上请先用 iCloud 照片客户端把原片同步到本地，再用「本地文件夹」选择该目录；WanFlow 只读索引，不移动、不修改原图。
            </p>
            <button class="primary" disabled>照片图库仅 macOS 可用</button>
          </template>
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
          <p v-if="isMobile" class="hint">移动端暂不能把 WebDAV 密码持久保存到系统钥匙串；重启后重新扫描该来源可能需要重新导入。</p>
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
          <div class="manage-block">
            <div class="manage-head">
              <b>设备</b>
              <span class="hint">给设备起名、归属家人；切换来源设备会同步更新已有照片</span>
            </div>
            <div v-for="d in devices" :key="d.id" class="device-row">
              <input
                class="device-name"
                :value="d.name"
                aria-label="设备名"
                @change="renameDevice(d, ($event.target as HTMLInputElement).value)"
              />
              <select
                :value="d.ownerPersonId ?? ''"
                :aria-label="`设备 ${d.name} 的所属家人`"
                @change="assignOwner(d, ($event.target as HTMLSelectElement).value)"
              >
                <option value="">未指定家人</option>
                <option v-for="m in members" :key="m.id" :value="m.id">{{ m.name }}</option>
              </select>
              <span class="hint" v-if="d.platform">{{ d.platform }}</span>
              <span v-if="d.clockOffsetSec" class="hint" :title="`已保存时钟偏差：${d.clockOffsetSec} 秒`">偏差 {{ fmtOffset(d.clockOffsetSec) }}</span>
              <button
                style="padding: var(--sp-4) var(--sp-10)"
                title="按这台设备的时钟偏差批量校时（先预览，可撤销）"
                @click="emit('deviceTime', d.id)"
              >校时</button>
              <button
                style="padding: var(--sp-4) var(--sp-10)"
                title="在网格里只看这台设备的照片"
                @click="emit('browseDevice', { id: d.id, name: d.name })"
              >看照片</button>
            </div>
            <div class="device-add">
              <input
                v-model="newDeviceName"
                placeholder="添加设备：爸爸的 iPhone / 家里的 NAS"
                @keyup.enter="addDevice"
              />
              <button :disabled="busy || !newDeviceName.trim()" @click="addDevice">添加设备</button>
            </div>
          </div>

          <div class="manage-head">
            <b>来源</b>
            <span class="hint">导入过的文件夹 / 图库 / 网盘</span>
          </div>
          <p v-if="sources.length === 0" class="hint">还没有导入过任何来源</p>
          <div v-for="s in sources" :key="s.id" class="source-row">
            <span>{{ KIND_LABEL[s.kind] ?? s.kind }}</span>
            <b :title="s.rootPath ?? s.url ?? ''">{{ s.label }}</b>
            <span class="hint">{{ s.mediaCount }} 张</span>
            <select
              class="source-device"
              :value="s.deviceId ?? ''"
              :aria-label="`来源 ${s.label} 的设备归属`"
              title="更改来源归属设备（会同步更新该来源下已有照片的设备标记）"
              @change="changeSourceDevice(s, ($event.target as HTMLSelectElement).value)"
            >
              <option v-if="s.deviceId === null" value="">未指定设备</option>
              <option v-for="d in devices" :key="d.id" :value="d.id">{{ d.name }}</option>
            </select>
            <span v-for="cap in capLabels(s.capabilities)" :key="cap" class="cap-chip">{{ cap }}</span>
            <span v-if="s.duplicateOf !== null" class="dup-warning" :title="`与来源 #${s.duplicateOf} 路径相同，可解除其中一个`">旧重复来源</span>
            <span class="hint">{{ s.lastScanned ? "上次同步 " + fmtTime(s.lastScanned) : "未同步" }}</span>
            <span class="spacer"></span>
            <button style="padding: var(--sp-4) var(--sp-10)" title="在网格里只看这个来源的照片" @click="emit('browseSource', { id: s.id, label: s.label })">看照片</button>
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
.manage-block { margin-bottom: var(--sp-12); }
.manage-head {
  display: flex;
  align-items: baseline;
  gap: var(--sp-8);
  margin: var(--sp-6) 0 var(--sp-8);
  font-size: var(--fs-2);
  color: var(--text-2);
  flex-wrap: wrap;
}
.device-row {
  display: flex;
  align-items: center;
  gap: var(--sp-8);
  padding: var(--sp-6) 0;
  border-bottom: 0.5px solid var(--border-1);
  font-size: 13px;
  flex-wrap: wrap;
}
.device-name { flex: 0 1 180px; min-width: 120px; }
.device-add { display: flex; gap: var(--sp-8); margin: var(--sp-10) 0 var(--sp-16); }
.device-add input { flex: 1; min-width: 0; }
.source-device { max-width: 160px; font-size: var(--fs-2); }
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