<script setup lang="ts">
import { onMounted, onUnmounted, ref } from "vue";
import Icon from "./Icon.vue";
import { api, thumbUrl, type ClusterItem, type FamilyMember } from "../api";
import { askConfirm } from "../confirm";
import { errText } from "../errors";

const emit = defineEmits<{ close: []; refresh: []; browsePerson: [person: { id: number; name: string }] }>();

const ready = ref(false);
const busy = ref(false);
const progressMsg = ref("");
const error = ref("");
const clusters = ref<ClusterItem[]>([]);
const members = ref<FamilyMember[]>([]);
const namingFor = ref<number | null>(null);
const newName = ref("");

async function refresh() {
  clusters.value = await api.familyClusters();
  members.value = await api.familyMembers();
}
onMounted(async () => {
  const s = await api.clipStatus();
  ready.value = s.modelsReady ?? false;
  // 只读一次已有结果，不在这里触发全库扫脸。
  // 以前打开面板就自动跑 familyIndexAll()，用户只是点错「家人」图标，整库 CPU 就被占满，
  // 而且没有取消按钮 —— 扫脸必须由用户明确点「扫描」开始。
  await refresh();
  const has = await hasFaceIndex();
  ready.value = ready.value || has;
});
onUnmounted(() => {
  if (timer) window.clearInterval(timer);
});

// 只读判断：已经有面孔结果就不再提示下载模型；没有也不自动扫。
async function hasFaceIndex(): Promise<boolean> {
  try {
    const cs = await api.familyClusters();
    return Array.isArray(cs) && cs.length > 0;
  } catch {
    return false;
  }
}

let timer: number | undefined;
function poll() {
  if (timer) return;
  timer = window.setInterval(async () => {
    const s = await api.getScanStatus();
    if (!s.running) {
      window.clearInterval(timer);
      timer = undefined;
      busy.value = false;
      progressMsg.value = "";
      if (s.phase && s.phase !== "完成") error.value = s.phase;
      await refresh();
      emit("refresh");
    } else {
      progressMsg.value = `${s.done}/${s.total} · ${s.current}`;
    }
  }, 500);
}

async function indexFaces() {
  error.value = "";
  try {
    busy.value = true;
    await api.familyIndexAll();
    poll();
  } catch (e) {
    fail(errText(e));
  }
}

function fail(e: string) {
  error.value = e;
  busy.value = false;
  progressMsg.value = "";
}

async function register() {
  if (namingFor.value === null || !newName.value.trim()) return;
  try {
    await api.familyRegister(namingFor.value, newName.value.trim());
    namingFor.value = null;
    newName.value = "";
    await refresh();
    emit("refresh");
  } catch (e) {
    fail(errText(e));
  }
}

async function assignTo(cluster: number, personId: number) {
  await api.familyAssignCluster(cluster, personId);
  await refresh();
}

async function removeMember(personId: number) {
  const m = members.value.find((x) => x.id === personId);
  const ok = await askConfirm({
    title: `移除家人「${m?.name ?? ""}」？`,
    body: "只是取消这个人的名字和「按人筛选」能力。",
    reassure: "照片不会被删除，其他人也不会受影响。",
    confirmText: "移除",
    danger: true,
  });
  if (!ok) return;
  try {
    await api.familyRemove(personId);
    await refresh();
    emit("refresh");
  } catch (e) {
    fail(errText(e));
  }
}
</script>

<template>
  <div class="dup-panel" style="width: 440px">
    <header>
      <Icon name="users" :size="13" /> 家人
      <span class="spacer"></span>
      <button @click="$emit('close')">✕</button>
    </header>

    <div style="padding: var(--sp-12) var(--sp-14); border-bottom: 1px solid var(--border-1)">
      <p v-if="error" class="import-error">{{ error }}</p>
      <p v-if="progressMsg" class="ai-progress"><Icon name="time" :size="12" /> {{ progressMsg }}</p>

      <!-- 已注册家人 -->
      <div v-if="members.length > 0" style="margin-bottom: var(--sp-12)">
        <p class="hint" style="margin-bottom: var(--sp-6)">已注册家人（选片时会优先）</p>
        <div v-for="m in members" :key="m.id" class="member-row">
          <b>{{ m.name }}</b>
          <span class="hint">{{ m.photoCount }} 张照片</span>
          <span class="spacer"></span>
          <button style="padding: var(--sp-3) var(--sp-8)" @click="emit('browsePerson', { id: m.id, name: m.name })">看照片</button>
          <button class="danger" style="padding: var(--sp-3) var(--sp-8)" @click="removeMember(m.id)">移除</button>
        </div>
      </div>

      <button v-if="!ready && clusters.length === 0" class="primary" :disabled="busy" @click="indexFaces">
        {{ busy ? "索引中…" : "下载人脸模型并扫描" }}
      </button>
      <button v-else class="primary" :disabled="busy" @click="indexFaces">
        {{ busy ? "扫描中…" : "重新扫描人脸" }}
      </button>
      <p class="hint" style="margin-top: var(--sp-6)">
        检测 + 识别全在本机进行，人脸特征只存本地数据库。
      </p>
    </div>

    <div class="dup-list">
      <p class="hint" style="padding: 0 var(--sp-4) var(--sp-8)">
        下面是照片里出现的人（按出现次数排序）。点「这是家人」给经常出现的面孔起名字。
      </p>
      <div v-for="c in clusters.slice(0, 30)" :key="c.cluster" class="dup-card">
        <img v-if="c.repThumb" :src="thumbUrl({ thumb: c.repThumb } as any)" />
        <div class="info">
          <b v-if="c.personName">{{ c.personName }} <span v-if="c.isFamily" style="color: var(--keep)">· 家人</span></b>
          <b v-else>未命名</b>
          <span>{{ c.photoCount }} 张照片出现 {{ c.faceCount }} 次</span>
        </div>
        <div style="display: flex; flex-direction: column; gap: var(--sp-4)">
          <button v-if="!c.personId" class="primary" style="padding: var(--sp-4) var(--sp-10)" @click="namingFor = c.cluster; newName = ''">
            这是家人
          </button>
          <select
            v-else-if="members.length > 1"
            style="padding: var(--sp-3) var(--sp-6); font-size: 11px"
            @change="assignTo(c.cluster, Number(($event.target as HTMLSelectElement).value))"
          >
            <option value="">归入…</option>
            <option v-for="m in members" :key="m.id" :value="m.id">{{ m.name }}</option>
          </select>
          <button
            v-if="c.personId !== null"
            style="padding: var(--sp-3) var(--sp-8)"
            @click="emit('browsePerson', { id: c.personId, name: c.personName || '这位家人' })"
          >看照片</button>
        </div>
      </div>
      <p v-if="clusters.length === 0" class="hint">还没有人脸数据——先点上面的扫描</p>
    </div>

    <!-- 命名弹层 -->
    <div v-if="namingFor !== null" class="modal-mask" @click.self="namingFor = null" style="z-index: 210">
      <div class="modal" style="width: 320px">
        <header>给这位家人起名字</header>
        <div class="body">
          <input v-model="newName" placeholder="如：糖糖 / 爸爸" style="width: 100%" @keyup.enter="register" />
          <div style="display: flex; gap: var(--sp-8); margin-top: var(--sp-12)">
            <button class="primary" style="flex: 1" @click="register">保存</button>
            <button @click="namingFor = null">取消</button>
          </div>
        </div>
      </div>
    </div>
  </div>
</template>

<style scoped>
.member-row { display: flex; align-items: center; gap: var(--sp-8); padding: var(--sp-6) 0; font-size: 13px; }
</style>
