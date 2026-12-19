<script setup lang="ts">
import { computed, onMounted, ref } from "vue";
import { api, type ProjectItem, type ProjectQuery } from "../api";
import { errText } from "../errors";
import { askConfirm } from "../confirm";
import Icon from "./Icon.vue";

const props = defineProps<{
  ids: number[];
  currentQuery: ProjectQuery | null;
  currentFilterLabel: string;
}>();
const emit = defineEmits<{
  close: [];
  applied: [label: string];
  browse: [project: ProjectItem];
}>();

const projects = ref<ProjectItem[]>([]);
const picked = ref<number | null>(null);
const draft = ref("");
const smartDraft = ref("");
const busy = ref(false);
const error = ref("");
const renamingId = ref<number | null>(null);
const renameDraft = ref("");

const pickedProject = computed(
  () => projects.value.find((p) => p.id === picked.value) ?? null,
);
const canManagePicked = computed(
  () => pickedProject.value?.kind === "manual" && props.ids.length > 0,
);

async function load() {
  try {
    projects.value = await api.listProjects();
    if (picked.value !== null && !projects.value.some((p) => p.id === picked.value)) {
      picked.value = null;
    }
  } catch (e) {
    error.value = errText(e);
  }
}

async function createManual() {
  const name = draft.value.trim();
  if (!name || busy.value) return;
  busy.value = true;
  error.value = "";
  try {
    const id = await api.createProject(name);
    if (props.ids.length > 0) {
      const n = await api.addToProject(id, props.ids);
      emit("applied", `已新建项目「${name}」，收进 ${n} 张`);
    } else {
      emit("applied", `已新建项目「${name}」`);
    }
    emit("close");
  } catch (e) {
    error.value = errText(e);
    await load();
  } finally {
    busy.value = false;
  }
}

async function createSmart() {
  if (!props.currentQuery || busy.value) return;
  const name = smartDraft.value.trim();
  if (!name) return;
  busy.value = true;
  error.value = "";
  try {
    await api.createProject(name, null, props.currentQuery);
    emit("applied", `已新建智能项目「${name}」`);
    emit("close");
  } catch (e) {
    error.value = errText(e);
  } finally {
    busy.value = false;
  }
}

async function addSelected() {
  const p = pickedProject.value;
  if (!p || busy.value || !props.ids.length) return;
  busy.value = true;
  error.value = "";
  try {
    const n = await api.addToProject(p.id, props.ids);
    const skipped = props.ids.length - n;
    emit(
      "applied",
      skipped > 0
        ? `「${p.name}」新增 ${n} 张，${skipped} 张原本就在里面`
        : `「${p.name}」新增 ${n} 张`,
    );
    emit("close");
  } catch (e) {
    error.value = errText(e);
  } finally {
    busy.value = false;
  }
}

async function removeSelected() {
  const p = pickedProject.value;
  if (!p || busy.value || !props.ids.length) return;
  busy.value = true;
  error.value = "";
  try {
    const n = await api.removeFromProject(p.id, props.ids);
    emit(
      "applied",
      n > 0
        ? `已从「${p.name}」移出 ${n} 张（照片本体与挑选结果保留）`
        : `选中的照片不在「${p.name}」里`,
    );
    emit("close");
  } catch (e) {
    error.value = errText(e);
  } finally {
    busy.value = false;
  }
}

async function removePicked() {
  const p = pickedProject.value;
  if (!p || busy.value) return;
  const ok = await askConfirm({
    title: `删除项目「${p.name}」？`,
    body: "只删除项目容器与成员关系，不会删除任何照片本身。",
    reassure: "照片、决策、标签与精选集都不受影响。",
    confirmText: "删除项目",
    danger: true,
  });
  if (!ok) return;
  busy.value = true;
  error.value = "";
  try {
    await api.deleteProject(p.id);
    emit("applied", `已删除项目「${p.name}」（照片本体保留）`);
    emit("close");
  } catch (e) {
    error.value = errText(e);
  } finally {
    busy.value = false;
  }
}

function startRename(p: ProjectItem) {
  renamingId.value = p.id;
  renameDraft.value = p.name;
}

async function commitRename(p: ProjectItem) {
  if (renamingId.value !== p.id || busy.value) return;
  const name = renameDraft.value.trim();
  if (!name) {
    error.value = "给项目起个名字";
    return;
  }
  if (name === p.name) {
    renamingId.value = null;
    return;
  }
  busy.value = true;
  error.value = "";
  try {
    await api.updateProject(p.id, name, p.note);
    renamingId.value = null;
    await load();
  } catch (e) {
    error.value = errText(e);
  } finally {
    busy.value = false;
  }
}

onMounted(load);
</script>

<template>
  <div class="modal-mask" @mousedown.self="emit('close')">
    <div class="modal project-modal" role="dialog" aria-modal="true" aria-labelledby="project-title">
      <header>
        <h2 id="project-title">项目</h2>
        <span v-if="props.ids.length" class="count">{{ props.ids.length }} 张</span>
        <button class="icon-btn close" aria-label="关闭" @click="emit('close')">
          <Icon name="x" :size="14" />
        </button>
      </header>

      <div class="body">
        <p class="hint">
          手工项目把选定照片收在一起；智能项目保存当前筛选条件，照片变化会自动汇总。
        </p>
        <p v-if="!projects.length" class="hint">还没有项目，先新建一个。</p>
        <ul v-else class="project-list">
          <li
            v-for="p in projects"
            :key="p.id"
            class="project-row"
            :class="{ on: picked === p.id }"
          >
            <button
              class="project-main"
              :aria-pressed="picked === p.id"
              @click="picked = p.id"
            >
              <Icon :name="p.kind === 'smart' ? 'sparkle' : 'project'" :size="14" />
              <span class="name">{{ p.name }}</span>
              <span v-if="p.kind === 'smart'" class="badge">智能</span>
              <span class="n">{{ p.count }} 张</span>
            </button>
            <template v-if="renamingId === p.id">
              <input
                v-model="renameDraft"
                class="rename"
                type="text"
                maxlength="80"
                aria-label="项目名称"
                @keyup.enter="commitRename(p)"
                @keyup.esc="renamingId = null"
              />
              <button class="mini" :disabled="busy || !renameDraft.trim()" @click="commitRename(p)">
                存
              </button>
            </template>
            <button
              v-else
              class="icon-btn mini"
              :aria-label="`重命名${p.name}`"
              title="改名"
              @click="startRename(p)"
            >
              <Icon name="edit" :size="13" />
            </button>
          </li>
        </ul>

        <div class="new-row">
          <input
            v-model="draft"
            type="text"
            maxlength="80"
            placeholder="新建项目，比如：周岁相册"
            @keyup.enter="createManual"
          />
          <button :disabled="!draft.trim() || busy" @click="createManual">
            {{ props.ids.length ? `新建并收下 ${props.ids.length} 张` : "新建项目" }}
          </button>
        </div>

        <div v-if="props.currentQuery" class="smart-box">
          <div class="smart-head">
            <Icon name="sparkle" :size="13" />
            <span>把当前筛选存成智能项目</span>
          </div>
          <p class="smart-desc">{{ props.currentFilterLabel }}</p>
          <div class="new-row">
            <input
              v-model="smartDraft"
              type="text"
              maxlength="80"
              placeholder="智能项目名称，比如：糖糖的保留"
              @keyup.enter="createSmart"
            />
            <button :disabled="!smartDraft.trim() || busy" @click="createSmart">
              存为智能项目
            </button>
          </div>
        </div>

        <p v-if="error" class="err">{{ error }}</p>
      </div>

      <footer>
        <button class="ghost" @click="emit('close')">取消</button>
        <button
          v-if="pickedProject"
          class="negative"
          :disabled="busy"
          title="只删项目容器，不删原图"
          @click="removePicked"
        >
          删除项目
        </button>
        <button v-if="canManagePicked" class="negative" :disabled="busy" @click="removeSelected">
          移出所选
        </button>
        <button v-if="canManagePicked" :disabled="busy" @click="addSelected">加入所选</button>
        <button
          class="primary"
          :disabled="!pickedProject || busy"
          @click="pickedProject && emit('browse', pickedProject)"
        >
          打开
        </button>
      </footer>
    </div>
  </div>
</template>

<style scoped>
.project-modal {
  width: min(600px, 94vw);
  max-height: 78vh;
}
header {
  display: flex;
  align-items: baseline;
  gap: var(--sp-2);
  padding: var(--sp-4) var(--sp-5);
  border-bottom: 0.5px solid var(--border-1);
  font-size: var(--fs-4);
  font-weight: 500;
}
header h2 {
  font-size: var(--fs-4);
  font-weight: 500;
  color: var(--text-1);
}
header .count {
  color: var(--text-3);
  font-size: var(--fs-2);
  font-family: var(--font-mono);
}
header .close {
  margin-left: auto;
}
.body {
  padding: var(--sp-4) var(--sp-5);
  overflow-y: auto;
  display: flex;
  flex-direction: column;
  gap: var(--sp-3);
}
.hint {
  color: var(--text-3);
  font-size: var(--fs-2);
  line-height: 1.5;
}
.project-list {
  list-style: none;
  display: flex;
  flex-direction: column;
  gap: var(--sp-1);
  padding: 0;
  margin: 0;
}
.project-row {
  display: flex;
  align-items: center;
  gap: var(--sp-2);
  padding: var(--sp-1) var(--sp-2);
  border: 0.5px solid transparent;
  border-radius: var(--r-sm);
}
.project-row:hover {
  background: var(--hover);
}
.project-row.on {
  background: var(--accent-soft);
  border-color: var(--accent);
}
.project-main {
  flex: 1;
  min-width: 0;
  display: flex;
  align-items: center;
  gap: var(--sp-2);
  padding: var(--sp-1) var(--sp-2);
  border: 0;
  background: transparent;
  color: var(--text-2);
  text-align: left;
}
.project-row.on .project-main {
  color: var(--text-1);
}
.project-main .name {
  flex: 1;
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.badge {
  flex: none;
  padding: 0 var(--sp-2);
  border-radius: var(--r-sm);
  background: var(--accent-soft);
  color: var(--accent-ink);
  font-size: var(--fs-1);
}
.project-main .n {
  flex: none;
  color: var(--text-3);
  font-size: var(--fs-2);
  font-family: var(--font-mono);
}
.mini {
  flex: none;
  padding: var(--sp-1) var(--sp-2);
  font-size: var(--fs-2);
}
.rename {
  flex: 1;
  min-width: 0;
  max-width: 220px;
}
.new-row {
  display: flex;
  gap: var(--sp-2);
  align-items: center;
  padding-top: var(--sp-2);
  border-top: 0.5px solid var(--border-1);
}
.new-row input {
  flex: 1;
  min-width: 0;
}
.smart-box {
  display: flex;
  flex-direction: column;
  gap: var(--sp-2);
  padding: var(--sp-3);
  border: 0.5px solid var(--border-1);
  border-radius: var(--r-sm);
  background: var(--surface-2);
}
.smart-head {
  display: flex;
  align-items: center;
  gap: var(--sp-2);
  color: var(--text-2);
  font-size: var(--fs-2);
}
.smart-desc {
  color: var(--text-3);
  font-size: var(--fs-2);
  line-height: 1.5;
}
.smart-box .new-row {
  padding-top: var(--sp-2);
}
.err {
  color: var(--danger-ink);
  font-size: var(--fs-2);
}
footer {
  display: flex;
  justify-content: flex-end;
  flex-wrap: wrap;
  gap: var(--sp-2);
  padding: var(--sp-3) var(--sp-5);
  border-top: 0.5px solid var(--border-1);
}
</style>
