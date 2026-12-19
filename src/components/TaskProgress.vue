<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref, watch } from "vue";

// 长任务的可见进度卡（导入 / 分析 / 导出）。
// 之前的实现只有一条 2px 发丝 + 一行 11px 小字，普通用户根本看不出「在跑」「跑到哪」「卡没卡」。
// 这里把它做成右下角常驻卡片：百分比、N/总数、当前文件、已用时间。

const props = withDefaults(
  defineProps<{
    title: string;
    phase?: string;
    done?: number;
    total?: number;
    current?: string;
    /** 总量未知时用不定进度（来回滑动） */
    indeterminate?: boolean;
    /** 是否可停止（扫描 / 分析已支持，导出暂未接） */
    cancellable?: boolean;
    /** 已经点过停止，等块边界生效 */
    stopping?: boolean;
  }>(),
  { phase: "", done: 0, total: 0, current: "", indeterminate: false, cancellable: false, stopping: false },
);

const emit = defineEmits<{ cancel: [] }>();

const pct = computed(() => {
  if (props.indeterminate || !props.total) return null;
  return Math.max(0, Math.min(100, Math.round((props.done / props.total) * 100)));
});

// 已用时间：让用户能判断「还在动」还是「卡死了」
const startedAt = ref(Date.now());
const now = ref(Date.now());
let timer: number | undefined;
onMounted(() => {
  timer = window.setInterval(() => (now.value = Date.now()), 1000);
});
onBeforeUnmount(() => {
  if (timer) window.clearInterval(timer);
});
// 任务换了一批（done 变 0）就重新计时
watch(
  () => props.done,
  (d) => {
    if (d === 0) startedAt.value = Date.now();
  },
);
const elapsed = computed(() => {
  const s = Math.max(0, Math.floor((now.value - startedAt.value) / 1000));
  if (s < 60) return `${s} 秒`;
  const m = Math.floor(s / 60);
  const r = s % 60;
  return `${m} 分${r ? ` ${r} 秒` : ""}`;
});

const currentText = computed(() => {
  const c = (props.current || "").trim();
  if (!c) return "";
  // 只看文件名，别把整条路径糊在卡片上
  const base = c.split(/[\\/]/).pop() || c;
  return base.length > 42 ? base.slice(0, 39) + "…" : base;
});
</script>

<template>
  <aside class="task-card" role="status" aria-live="polite">
    <div class="row">
      <span class="title">{{ title }}</span>
      <span class="pct" v-if="pct !== null">{{ pct }}%</span>
      <span class="pct mono" v-else>进行中</span>
    </div>

    <div class="bar" :class="{ moving: pct === null }">
      <div :style="pct !== null ? { width: Math.max(pct, 2) + '%' } : {}"></div>
    </div>

    <div class="meta">
      <span v-if="total > 0" class="mono">{{ done }} / {{ total }}</span>
      <span v-if="phase" class="phase">{{ phase }}</span>
      <span class="dot">·</span>
      <span class="mono">已用 {{ elapsed }}</span>
    </div>

    <div v-if="currentText" class="file" :title="current">{{ currentText }}</div>
    <div v-else class="file quiet">正在准备…</div>

    <div class="foot" v-if="cancellable">
      <button class="stop" :disabled="stopping" @click="emit('cancel')">
        {{ stopping ? "正在停止…" : "停止" }}
      </button>
      <span class="hint" v-if="stopping">正在收尾，已处理的部分会保留</span>
    </div>
  </aside>
</template>

<style scoped>
.task-card {
  position: fixed;
  right: var(--sp-18);
  bottom: calc(var(--dock-h) + var(--sp-16));
  width: min(320px, calc(100vw - 32px));
  padding: var(--sp-12) var(--sp-14);
  background: var(--surface-1);
  border: 0.5px solid var(--border-1);
  border-radius: var(--r-md);
  box-shadow: var(--shadow-2);
  z-index: var(--z-toast);
  animation: cardIn var(--dur-2) var(--ease-out);
}
@keyframes cardIn {
  from {
    opacity: 0;
    transform: translateY(6px);
  }
}
.row {
  display: flex;
  align-items: baseline;
  gap: var(--sp-8);
}
.title {
  font-size: var(--fs-3);
  color: var(--text-1);
  font-weight: 500;
  flex: 1;
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.pct {
  font-size: var(--fs-3);
  color: var(--accent-ink);
  font-weight: 500;
}
.pct.mono {
  font-size: var(--fs-1);
  font-weight: 400;
  color: var(--text-3);
}
.bar {
  margin-top: var(--sp-8);
  height: 4px;
  border-radius: var(--r-pill);
  background: var(--hover);
  overflow: hidden;
}
.bar > div {
  height: 100%;
  background: var(--accent);
  border-radius: var(--r-pill);
  transition: width var(--dur-3) var(--ease-out);
}
.bar.moving > div {
  width: 34%;
  animation: slide 1.4s var(--ease-out) infinite;
}
@keyframes slide {
  0% {
    transform: translateX(-100%);
  }
  100% {
    transform: translateX(320%);
  }
}
.meta {
  margin-top: var(--sp-8);
  display: flex;
  align-items: center;
  gap: var(--sp-6);
  font-size: var(--fs-1);
  color: var(--text-3);
}
.meta .phase {
  color: var(--text-2);
}
.file {
  margin-top: var(--sp-4);
  font-size: var(--fs-1);
  color: var(--text-4);
  font-family: var(--font-mono);
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}
.file.quiet {
  color: var(--text-4);
  opacity: 0.7;
}
.foot {
  margin-top: var(--sp-10);
  padding-top: var(--sp-8);
  border-top: 0.5px solid var(--border-1);
  display: flex;
  align-items: center;
  gap: var(--sp-8);
}
.foot .stop {
  padding: var(--sp-4) var(--sp-10);
  font-size: var(--fs-1);
  color: var(--text-2);
  border-radius: var(--r-sm);
}
.foot .stop:hover:not(:disabled) {
  background: var(--danger-soft);
  color: var(--danger-ink);
}
.foot .stop:disabled {
  opacity: 0.6;
}
.foot .hint {
  font-size: var(--fs-1);
  color: var(--text-3);
}

@media (max-width: 860px) {
  .task-card {
    right: var(--sp-10);
    bottom: calc(var(--dock-h) + var(--sp-10));
  }
}
</style>
