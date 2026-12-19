<script setup lang="ts">
import { errText } from "../errors";
import { askConfirm } from "../confirm";
import { computed, onBeforeUnmount, onMounted, ref } from "vue";
import { listen } from "@tauri-apps/api/event";
import { open, save } from "@tauri-apps/plugin-dialog";
import {
  api,
  fmtBytes,
  fmtTime,
  type WanpackManifest,
  type WanpackPlan,
  type WanpackRemap,
  type WanpackRestoreOutcome,
  type WanpackStats,
} from "../api";

const props = defineProps<{ mode: "pack" | "restore" }>();
const emit = defineEmits<{ close: []; done: [msg: string] }>();

const busy = ref(false);
const error = ref("");
const isMobile = ref(false);
// 打包/恢复现在跑在后台线程，界面靠事件报「现在做到哪一步」
const stage = ref("");
let unlistenStage: (() => void) | null = null;
onMounted(() => {
  api
    .appPlatform()
    .then((p) => (isMobile.value = p === "ios" || p === "android"))
    .catch(() => {});
  listen<string>("wanpack://progress", (e) => (stage.value = e.payload))
    .then((u) => (unlistenStage = u))
    .catch(() => {});
});
onBeforeUnmount(() => {
  unlistenStage?.();
});

// 打包
const dest = ref("");
const withMedia = ref(false);
const plan = ref<WanpackPlan | null>(null);
const packed = ref<{ dest: string; bytes: number; sha: string; mediaPacked: number; mediaSkipped: number } | null>(null);

// 恢复
const packPath = ref("");
const manifest = ref<WanpackManifest | null>(null);
const destDb = ref("");
const mediaDest = ref("");
const mapped = ref<Record<number, string>>({});
const restorePreview = ref<WanpackRestoreOutcome | null>(null);
const restored = ref<WanpackRestoreOutcome | null>(null);
// 直接替换当前库：先写 pending，重启后由启动钩子交换
const replaceLive = ref(false);
const staged = ref<WanpackRestoreOutcome | null>(null);

const title = computed(() => (props.mode === "pack" ? "打包整库" : "从整库包恢复"));

const remapList = computed<WanpackRemap[]>(() =>
  Object.entries(mapped.value)
    .filter(([, to]) => !!to)
    .map(([id, to]) => {
      const src = manifest.value?.sources.find((s) => String(s.id) === id);
      return { from: src?.root ?? "", to } as WanpackRemap;
    })
    .filter((r) => !!r.from),
);

function stamp(): string {
  const d = new Date();
  const p = (n: number) => String(n).padStart(2, "0");
  return String(d.getFullYear()) + p(d.getMonth() + 1) + p(d.getDate());
}

function statsLine(s: WanpackStats): string {
  return s.media + " 张照片 · " + s.actions + " 条动作 · " + s.tags + " 个标签 · " + s.albums + " 本精选集";
}

async function pickDest() {
  error.value = "";
  if (isMobile.value) {
    error.value = "整库包需要选择本机文件位置，目前仅桌面端可用。";
    return;
  }
  const picked = await save({
    title: "整库包保存到哪",
    defaultPath: "wanflow-" + stamp() + ".wanpack",
    filters: [{ name: "WanFlow 整库包", extensions: ["wanpack"] }],
  });
  if (!picked) return;
  dest.value = String(picked);
  plan.value = null;
  packed.value = null;
}

async function preview() {
  if (!dest.value) return;
  busy.value = true;
  error.value = "";
  try {
    plan.value = await api.wanpackPlan(dest.value, withMedia.value);
  } catch (e) {
    error.value = errText(e);
  } finally {
    busy.value = false;
  }
}

async function runPack() {
  if (!plan.value || plan.value.blocked.length > 0) return;
  busy.value = true;
  error.value = "";
  stage.value = "准备中";
  try {
    const out = await api.wanpackPack(dest.value, false, false, withMedia.value);
    packed.value = {
      dest: out.dest,
      bytes: out.packBytes,
      sha: out.sha256,
      mediaPacked: out.mediaPacked,
      mediaSkipped: out.mediaSkipped,
    };
    emit("done", "整库包已生成：" + out.dest);
  } catch (e) {
    error.value = errText(e);
  } finally {
    busy.value = false;
    stage.value = "";
  }
}

async function pickPack() {
  error.value = "";
  if (isMobile.value) {
    error.value = "整库包需要选择本机文件，目前仅桌面端可用。";
    return;
  }
  const picked = await open({
    title: "选择 .wanpack 整库包",
    filters: [{ name: "WanFlow 整库包", extensions: ["wanpack"] }],
    multiple: false,
    directory: false,
  });
  if (!picked) return;
  packPath.value = String(picked);
  manifest.value = null;
  restorePreview.value = null;
  restored.value = null;
  staged.value = null;
  mediaDest.value = "";
  mapped.value = {};
  destDb.value = packPath.value.replace(/\.wanpack$/i, "") + "-restored.db";
  busy.value = true;
  try {
    manifest.value = await api.wanpackInspect(packPath.value);
  } catch (e) {
    error.value = errText(e);
  } finally {
    busy.value = false;
  }
}

async function pickMediaDest() {
  if (isMobile.value) {
    error.value = "解包原片需要选择文件夹，目前仅桌面端可用。";
    return;
  }
  const picked = await open({ directory: true, title: "把包里的原片解包到哪个文件夹" });
  if (!picked) return;
  mediaDest.value = String(picked);
  restorePreview.value = null;
}

async function previewRestore() {
  if (!manifest.value) return;
  if (!replaceLive.value && !destDb.value) return;
  busy.value = true;
  error.value = "";
  stage.value = "正在预览恢复方案";
  try {
    const mDir = manifest.value.includesMedia && mediaDest.value ? mediaDest.value : undefined;
    restorePreview.value = replaceLive.value
      ? await api.wanpackRestoreLive(packPath.value, remapList.value, true, mDir)
      : await api.wanpackRestore(packPath.value, destDb.value, remapList.value, true, false, mDir);
  } catch (e) {
    error.value = errText(e);
  } finally {
    busy.value = false;
    stage.value = "";
  }
}

async function pickDestDb() {
  if (isMobile.value) {
    error.value = "恢复库文件需要选择保存位置，目前仅桌面端可用。";
    return;
  }
  const picked = await save({
    title: "恢复出的库存到哪（当前库不会动）",
    defaultPath: destDb.value || "wanflow-restored.db",
    filters: [{ name: "SQLite 库", extensions: ["db"] }],
  });
  if (!picked) return;
  destDb.value = String(picked);
}

async function pickRoot(id: number) {
  if (isMobile.value) {
    error.value = "映射照片目录需要选择文件夹，目前仅桌面端可用。";
    return;
  }
  const picked = await open({ directory: true, title: "这些照片现在放在哪" });
  if (!picked) return;
  mapped.value = { ...mapped.value, [id]: String(picked) };
}

async function runRestore() {
  if (!manifest.value) return;
  if (!replaceLive.value && !destDb.value) return;
  busy.value = true;
  error.value = "";
  try {
    const mDir = manifest.value.includesMedia && mediaDest.value ? mediaDest.value : undefined;
    if (replaceLive.value) {
      // 换库是不可撤销动作（虽然会留备份）：必须明确确认，勾选框不算确认。
      const ok = await askConfirm({
        title: "用这个整库包替换当前库？",
        body: "当前库会先备份成 wanflow.db.bak-<时间>，然后换成包里的库。",
        reassure: "原始照片不会被删除；备份文件会留在数据目录里，必要时可以换回来。",
        confirmText: "准备替换",
        danger: true,
      });
      if (!ok) return;
      staged.value = await api.wanpackRestoreLive(packPath.value, remapList.value, false, mDir);
    } else {
      restored.value = await api.wanpackRestore(packPath.value, destDb.value, remapList.value, false, false, mDir);
      emit("done", "整库已恢复：" + restored.value.dest);
    }
  } catch (e) {
    error.value = errText(e);
  } finally {
    busy.value = false;
  }
}

async function restartNow() {
  busy.value = true;
  try {
    await api.restartApp();
  } catch (e) {
    error.value = errText(e);
    busy.value = false;
  }
}
</script>

<template>
  <div class="modal-mask" @mousedown.self="!busy && $emit('close')">
    <div class="modal wp-modal">
      <header>
        {{ title }}
        <span class="spacer"></span>
        <button :disabled="busy" @click="$emit('close')">✕</button>
      </header>
      <div class="body">
        <p v-if="isMobile" class="wp-note">
          整库包需要读写本机文件位置，目前仅桌面端可用；手机端可以正常导入相册并完成挑选。
        </p>
        <template v-if="mode === 'pack'">
          <p class="wp-note">
            把整个库打成一个 .wanpack 文件：标签、精选集、时间修正、撤销历史都在里面。
            默认不搬照片，换台机器后用「从整库包恢复」接着整理。
          </p>
          <div class="form-row">
            <label>保存到</label>
            <button @click="pickDest">选择位置…</button>
            <span class="wp-path">{{ dest || "还没选" }}</span>
          </div>
          <div class="form-row">
            <label>内容</label>
            <label class="wp-check">
              <input type="checkbox" v-model="withMedia" @change="plan = null" />
              同时打入原片文件（流式打包，原片只读不动）
            </label>
          </div>
          <div class="form-row">
            <button :disabled="!dest || busy" @click="preview">先看打包方案</button>
            <button class="primary" :disabled="!plan || plan.blocked.length > 0 || busy" @click="runPack">
              {{ busy ? (stage || "打包中…") : "开始打包" }}
            </button>
            <span v-if="plan" class="hint">
              {{ statsLine(plan.stats) }} · 库文件 {{ fmtBytes(plan.dbBytes) }}
              <template v-if="plan.withMedia">
                · 含原片 {{ plan.mediaCount }} 张（{{ fmtBytes(plan.mediaBytes) }}）<template v-if="plan.missingMedia > 0"> · 缺失 {{ plan.missingMedia }} 张将跳过</template>
              </template>
            </span>
          </div>
          <div v-for="(b, i) in plan ? plan.blocked : []" :key="i" class="wp-warn">{{ b }}</div>
          <div v-if="packed" class="wp-ok">
            <b>已生成</b> {{ packed.dest }} · {{ fmtBytes(packed.bytes) }} · sha256 {{ packed.sha.slice(0, 12) }}…
            <template v-if="packed.mediaPacked > 0"> · 已带原片 {{ packed.mediaPacked }} 张</template>
            <template v-if="packed.mediaSkipped > 0">（跳过离线 {{ packed.mediaSkipped }} 张）</template>
          </div>
        </template>

        <template v-else>
          <p class="wp-note">
            选一个 .wanpack，恢复成新的库文件。默认只产出副本、不动当前库；
            勾选「直接替换当前库」则写入待替换文件，下次启动时接管，旧库自动备份。
          </p>
          <div class="form-row">
            <label>整库包</label>
            <button @click="pickPack">选择…</button>
            <span class="wp-path">{{ packPath || "还没选" }}</span>
          </div>
          <div v-if="manifest" class="wp-facts">
            <div><b>来自</b> WanFlow v{{ manifest.appVersion }} · 打包于 {{ fmtTime(manifest.createdAt) }}</div>
            <div>
              <b>内容</b> {{ statsLine(manifest.stats) }} · 库文件 {{ fmtBytes(manifest.files[0] ? manifest.files[0].bytes : 0) }}
              <template v-if="manifest.includesMedia"> · 含原片 {{ manifest.mediaEntries?.length ?? 0 }} 张（{{ fmtBytes(manifest.mediaBytes ?? 0) }}）</template>
            </div>
          </div>
          <div v-if="manifest && manifest.includesMedia" class="form-row">
            <label>解包原片</label>
            <button :disabled="busy" @click="pickMediaDest">{{ mediaDest ? "改文件夹…" : "选择文件夹…" }}</button>
            <span class="wp-path">{{ mediaDest || "不选则只恢复库，不解包原片" }}</span>
          </div>
          <div class="form-row">
            <label>方式</label>
            <label class="wp-check">
              <input type="checkbox" v-model="replaceLive" @change="restorePreview = null" />
              直接替换当前库（重启后生效）
            </label>
          </div>
          <div v-if="replaceLive" class="wp-facts">
            <div>旧库先备份成 wanflow.db.bak-&lt;时间&gt;，新库在下次启动时接管；准备好后需要重启应用。</div>
          </div>
          <div v-else class="form-row">
            <label>恢复到</label>
            <button :disabled="!manifest" @click="pickDestDb">选择位置…</button>
            <span class="wp-path">{{ destDb || "还没选" }}</span>
          </div>

          <div v-if="manifest && manifest.sources.length" class="wp-sources">
            <div class="wp-sub">照片目录映射：不选的保留原路径，恢复后这些照片会显示为找不到</div>
            <div v-for="s in manifest.sources" :key="s.id" class="wp-src">
              <span class="wp-src-label">{{ s.label }}</span>
              <span class="wp-src-path">{{ s.root || "（网盘来源）" }}</span>
              <button v-if="s.root" @click="pickRoot(s.id)">{{ mapped[s.id] ? "改…" : "选择文件夹…" }}</button>
              <span v-if="mapped[s.id]" class="wp-src-to">→ {{ mapped[s.id] }}</span>
              <span v-else-if="s.root" class="hint">保持原路径</span>
            </div>
          </div>

          <div class="form-row">
            <button :disabled="!manifest || (!replaceLive && !destDb) || busy" @click="previewRestore">
              先看恢复方案
            </button>
            <button class="primary" :disabled="!manifest || (!replaceLive && !destDb) || busy" @click="runRestore">
              {{ busy ? (stage || "恢复中…") : replaceLive ? "准备好替换" : "开始恢复" }}
            </button>
            <span v-if="manifest && !replaceLive" class="hint">恢复完当前库仍然不变</span>
          </div>
          <div v-if="restorePreview" class="wp-facts">
            <div>
              <b>预览（未写入）</b>
              将重写 {{ restorePreview.mediaRewritten }} 张路径 · 未映射 {{ restorePreview.mediaUnmapped }} 张
              <template v-if="restorePreview.mediaExtracted > 0">
                · 将解包原片 {{ restorePreview.mediaExtracted }} 张（{{ fmtBytes(restorePreview.mediaExtractBytes) }}）
              </template>
            </div>
          </div>
          <div v-if="staged" class="wp-ok">
            <b>已准备好</b> 重启后由新库接管 · 重写 {{ staged.mediaRewritten }} 张路径 · 未映射 {{ staged.mediaUnmapped }} 张
            <template v-if="staged.mediaExtracted > 0"> · 已解包原片 {{ staged.mediaExtracted }} 张</template>
            <button class="wp-restart" :disabled="busy" @click="restartNow">立即重启</button>
          </div>
          <div v-if="restored" class="wp-ok">
            <b>已恢复</b> {{ restored.dest }} · 重写 {{ restored.mediaRewritten }} 张路径 · 未映射 {{ restored.mediaUnmapped }} 张
            <template v-if="restored.mediaExtracted > 0"> · 已解包原片 {{ restored.mediaExtracted }} 张</template>
          </div>
        </template>

        <p v-if="error" class="wp-err">{{ error }}</p>
      </div>
    </div>
  </div>
</template>

<style scoped>
/* 内容比导出面板短，收窄到 640，避免右侧大片留白 */
.wp-modal {
  width: min(640px, 92vw);
  max-height: 80vh;
}
.wp-note {
  margin-bottom: var(--sp-16);
  max-width: 640px;
  color: var(--text-3);
  font-size: var(--fs-2);
  line-height: 1.7;
}
.wp-path {
  max-width: 420px;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  color: var(--text-3);
  font-family: var(--font-mono);
  font-size: var(--fs-1);
}
.wp-facts {
  display: grid;
  gap: var(--sp-1);
  margin-bottom: var(--sp-12);
  padding: var(--sp-12);
  border: 0.5px solid var(--border-1);
  border-radius: var(--r-md);
  background: var(--hover);
  color: var(--text-2);
  font-size: var(--fs-2);
}
.wp-facts b {
  margin-right: var(--sp-2);
  color: var(--text-4);
  font-weight: 500;
}
.wp-sources {
  margin-bottom: var(--sp-16);
}
.wp-sub {
  margin-bottom: var(--sp-2);
  color: var(--text-4);
  font-size: var(--fs-1);
}
.wp-src {
  display: flex;
  align-items: center;
  gap: var(--sp-2);
  padding: var(--sp-2) 0;
  border-bottom: 0.5px solid var(--border-1);
  font-size: var(--fs-2);
}
.wp-src-label {
  min-width: 96px;
  color: var(--text-2);
}
.wp-src-path {
  flex: 1;
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  color: var(--text-4);
  font-family: var(--font-mono);
  font-size: var(--fs-1);
}
.wp-src-to {
  max-width: 260px;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  color: var(--accent-ink);
  font-size: var(--fs-1);
}
.wp-warn {
  margin-bottom: var(--sp-2);
  color: var(--warn-ink);
  font-size: var(--fs-2);
}
.wp-err {
  margin-top: var(--sp-8);
  color: var(--danger-ink);
  font-size: var(--fs-2);
}
.wp-ok {
  margin-top: var(--sp-8);
  color: var(--ok-ink);
  font-size: var(--fs-2);
}
.wp-ok b {
  font-weight: 500;
}
.wp-check {
  display: inline-flex;
  align-items: center;
  gap: var(--sp-2);
  min-width: auto;
}
.wp-restart {
  margin-left: var(--sp-3);
}

</style>
