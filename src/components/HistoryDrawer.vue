<script setup lang="ts">
import type { HistoryEntry } from "../api";

// 这里不给「撤销一步」加 disabled：列表是有上限的一页，
// 页内全被撤销了不代表库里没有更早的动作，禁用会比不响应更容易骗人。
defineProps<{ entries: HistoryEntry[] }>();
const emit = defineEmits<{ close: []; undo: []; redo: []; undoTo: [id: number] }>();

function fmt(ts: number): string {
  return new Date(ts * 1000).toLocaleTimeString("zh-CN", { hour: "2-digit", minute: "2-digit", second: "2-digit", timeZone: "UTC" });
}
</script>

<template>
  <div class="modal-mask" @mousedown.self="emit('close')">
    <div class="modal" style="width: min(620px, 92vw)">
      <header>
        操作历史
        <span class="spacer"></span>
        <button @click="emit('undo')">撤销一步</button>
        <button @click="emit('redo')">重做一步</button>
        <button @click="emit('close')">✕</button>
      </header>
      <div class="body">
        <p class="hint" style="margin-bottom: var(--sp-8)">
          每条都能单独回退（点右边的按钮 = 撤销到那一步之前）。导入、打包、导出不在撤销范围；照片原文件永远不动。
        </p>
        <p v-if="entries.length === 0" class="hint">还没有操作记录</p>
        <div v-for="e in entries" :key="e.id" class="history-item" :class="{ undone: e.undone }">
          <span aria-hidden="true">{{ e.undone ? "○" : "●" }}</span>
          <span class="label">{{ e.label }}</span>
          <span class="t">{{ fmt(e.createdAt) }}</span>
          <button
            class="ghost"
            style="padding: var(--sp-2) var(--sp-8); font-size: var(--fs-1)"
            :title="e.undone ? '重做到这一步' : '撤销到这一步之前'"
            @click="emit('undoTo', e.id)"
          >
            {{ e.undone ? "重做到此" : "撤到此处" }}
          </button>
        </div>
      </div>
    </div>
  </div>
</template>
