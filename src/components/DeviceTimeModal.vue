<script setup lang="ts">
import { computed, onMounted, ref, watch } from "vue";
import { api, fmtTime, type DeviceItem, type DeviceTimePreview } from "../api";
import { errText } from "../errors";
import Icon from "./Icon.vue";

const props = defineProps<{ deviceId: number }>();
const emit = defineEmits<{ close: []; applied: [label: string]; saved: [label: string] }>();

const device = ref<DeviceItem | null>(null);
const hours = ref(0);
const minutes = ref(0);
const preview = ref<DeviceTimePreview | null>(null);
const previewOffset = ref<number | null>(null);
const loading = ref(false);
const previewing = ref(false);
const applying = ref(false);
const saving = ref(false);
const error = ref("");

const offsetSec = computed(() => {
  const h = Number.isFinite(hours.value) ? Math.trunc(hours.value) : 0;
  const m = Number.isFinite(minutes.value) ? Math.trunc(minutes.value) : 0;
  return h * 3600 + m * 60;
});
const changedCount = computed(() => preview.value?.changed ?? 0);
const canApply = computed(
  () =>
    !!preview.value &&
    previewOffset.value === offsetSec.value &&
    preview.value.changed > 0 &&
    !applying.value &&
    !busy.value,
);
const busy = computed(() => applying.value || saving.value);

function fmtOffset(sec: number): string {
  const sign = sec >= 0 ? "+" : "-";
  const abs = Math.abs(sec);
  const h = Math.floor(abs / 3600);
  const m = Math.floor((abs % 3600) / 60);
  if (h && m) return `${sign}${h} 小时 ${m} 分`;
  if (h) return `${sign}${h} 小时`;
  return `${sign}${m} 分`;
}

async function load() {
  loading.value = true;
  error.value = "";
  try {
    const all = await api.listDevices();
    const found = all.find((d) => d.id === props.deviceId) ?? null;
    if (!found) {
      error.value = "设备不存在，可能已被移除";
      return;
    }
    device.value = found;
    const totalMin = Math.round(found.clockOffsetSec / 60);
    hours.value = Math.trunc(totalMin / 60);
    minutes.value = totalMin - Math.trunc(totalMin / 60) * 60;
    if (found.clockOffsetSec !== 0) await runPreview();
  } catch (e) {
    error.value = errText(e);
  } finally {
    loading.value = false;
  }
}

async function runPreview() {
  if (!device.value || previewing.value) return;
  previewing.value = true;
  error.value = "";
  try {
    const target = offsetSec.value;
    preview.value = await api.deviceTimePreview(device.value.id, target);
    previewOffset.value = target;
  } catch (e) {
    error.value = errText(e);
    preview.value = null;
    previewOffset.value = null;
  } finally {
    previewing.value = false;
  }
}

async function apply() {
  if (!device.value || !canApply.value) return;
  applying.value = true;
  error.value = "";
  try {
    const label = await api.deviceTimeApply(device.value.id, offsetSec.value);
    emit("applied", label);
    emit("close");
  } catch (e) {
    error.value = errText(e);
  } finally {
    applying.value = false;
  }
}

async function saveOnly() {
  if (!device.value || busy.value) return;
  saving.value = true;
  error.value = "";
  try {
    await api.setDeviceClockOffset(device.value.id, offsetSec.value);
    emit("saved", `已保存「${device.value.name}」的时钟偏差 ${fmtOffset(offsetSec.value)}（未修改照片时间）`);
    emit("close");
  } catch (e) {
    error.value = errText(e);
  } finally {
    saving.value = false;
  }
}

watch([hours, minutes], () => {
  if (previewOffset.value !== null && previewOffset.value !== offsetSec.value) {
    preview.value = null;
    previewOffset.value = null;
  }
});

onMounted(load);
</script>

<template>
  <div class="modal-mask" @mousedown.self="emit('close')">
    <div
      class="modal device-time-modal"
      role="dialog"
      aria-modal="true"
      aria-labelledby="device-time-title"
    >
      <header>
        <span id="device-time-title" class="title">
          按设备校时<span v-if="device" class="device"> · {{ device.name }}</span>
        </span>
        <span class="spacer"></span>
        <button class="icon-btn" aria-label="关闭" @click="emit('close')">
          <Icon name="x" :size="14" />
        </button>
      </header>

      <div class="body">
        <p v-if="loading" class="hint">正在读取设备…</p>
        <template v-else-if="device">
          <p class="intro">
            设备时钟偏差：<b>正数 = 设备时间快了</b>（照片时间会往回调），负数 = 设备时间慢了。
            只写旁车数据库，不改原图；应用后可在操作历史里撤销。
          </p>

          <div class="form-row">
            <label>时钟偏差</label>
            <input
              type="number"
              v-model.number="hours"
              aria-label="偏差小时"
              style="width: 90px"
            />
            小时
            <input
              type="number"
              v-model.number="minutes"
              aria-label="偏差分钟"
              style="width: 90px"
            />
            分钟
            <span class="hint">已保存的偏差：{{ fmtOffset(device.clockOffsetSec) }}</span>
          </div>

          <div class="form-row">
            <button :disabled="previewing || busy" @click="runPreview">
              {{ previewing ? "计算中…" : "先看会改成什么样" }}
            </button>
            <button class="primary" :disabled="!canApply" @click="apply">
              {{ applying ? "应用中…" : `应用：修正 ${changedCount} 张` }}
            </button>
            <button class="ghost" :disabled="busy || previewing" title="只记住偏差，不修改任何照片时间" @click="saveOnly">
              {{ saving ? "保存中…" : "只保存偏差" }}
            </button>
          </div>

          <p v-if="error" class="err">{{ error }}</p>

          <p v-if="preview" class="summary">
            这台设备关联 <b>{{ preview.total }}</b> 张照片：
            <b>{{ preview.changed }}</b> 张会变化<span v-if="preview.skipped">，{{ preview.skipped }} 张已跳过（已有时间修正或超出合理范围）</span>。
          </p>
          <p v-if="preview && preview.total === 0" class="hint">
            这台设备还没有关联照片。可以在导入中心的「来源」里把来源改绑到这台设备。
          </p>

          <table v-if="preview && preview.rows.length" class="diff-table">
            <thead>
              <tr>
                <th>文件</th>
                <th>当前时间</th>
                <th>来源</th>
                <th>新时间</th>
                <th>说明</th>
              </tr>
            </thead>
            <tbody>
              <tr v-for="d in preview.rows" :key="d.id" :class="{ nochange: !d.changed }">
                <td :title="d.filename">{{ d.filename.slice(0, 36) }}</td>
                <td>{{ fmtTime(d.oldTime) }}</td>
                <td class="note">{{ d.oldSource }}</td>
                <td :class="{ new: d.changed }">{{ d.newTime ? fmtTime(d.newTime) : "—" }}</td>
                <td class="note">{{ d.note ?? "" }}</td>
              </tr>
            </tbody>
          </table>
        </template>
        <p v-else-if="error" class="err">{{ error }}</p>
      </div>

      <footer>
        <button class="ghost" @click="emit('close')">关闭</button>
      </footer>
    </div>
  </div>
</template>

<style scoped>
.device-time-modal {
  width: min(780px, 94vw);
  max-height: 84vh;
}
.title {
  font-size: var(--fs-4);
  font-weight: 500;
  color: var(--text-1);
}
.device {
  color: var(--text-2);
  font-weight: 400;
}
.intro {
  color: var(--text-2);
  font-size: var(--fs-2);
  line-height: 1.7;
  margin-bottom: var(--sp-14);
}
.hint {
  color: var(--text-3);
  font-size: var(--fs-2);
}
.summary {
  color: var(--text-2);
  font-size: var(--fs-2);
  line-height: 1.6;
  margin: var(--sp-10) 0;
}
.err {
  color: var(--danger-ink);
  font-size: var(--fs-2);
  margin-bottom: var(--sp-12);
}
footer {
  display: flex;
  justify-content: flex-end;
  gap: var(--sp-2);
  padding: var(--sp-3) var(--sp-5);
  border-top: 0.5px solid var(--border-1);
}
</style>
