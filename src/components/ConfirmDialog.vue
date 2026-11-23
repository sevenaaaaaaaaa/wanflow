<script setup lang="ts">
import { onBeforeUnmount, onMounted } from "vue";
import { confirmState, settleConfirm } from "../confirm";

// 全局确认框：只由 askConfirm() 驱动，挂在 App 根部一次。
// Esc = 取消（不执行危险动作），Enter = 确认。

function onKey(e: KeyboardEvent) {
  if (!confirmState.open) return;
  if (e.key === "Escape") {
    e.preventDefault();
    e.stopPropagation();
    settleConfirm(false);
  } else if (e.key === "Enter") {
    e.preventDefault();
    e.stopPropagation();
    settleConfirm(true);
  }
}

onMounted(() => document.addEventListener("keydown", onKey, true));
onBeforeUnmount(() => document.removeEventListener("keydown", onKey, true));
</script>

<template>
  <div v-if="confirmState.open" class="modal-mask" @mousedown.self="settleConfirm(false)">
    <div
      class="modal confirm"
      role="alertdialog"
      aria-modal="true"
      :aria-label="confirmState.opts.title"
    >
      <header>
        {{ confirmState.opts.title }}
      </header>
      <div class="body">
        <p v-if="confirmState.opts.body" class="body-text">{{ confirmState.opts.body }}</p>
        <p v-if="confirmState.opts.reassure" class="reassure">{{ confirmState.opts.reassure }}</p>
      </div>
      <footer>
        <button class="ghost" @click="settleConfirm(false)">
          {{ confirmState.opts.cancelText }}
        </button>
        <button
          :class="confirmState.opts.danger ? 'danger-solid' : 'primary'"
          autofocus
          @click="settleConfirm(true)"
        >
          {{ confirmState.opts.confirmText }}
        </button>
      </footer>
    </div>
  </div>
</template>

<style scoped>
.confirm {
  width: min(440px, 92vw);
}
header {
  font-size: var(--fs-4);
}
.body {
  padding: var(--sp-16) var(--sp-18);
}
.body-text {
  color: var(--text-2);
  font-size: var(--fs-3);
  line-height: 1.6;
}
.reassure {
  margin-top: var(--sp-10);
  padding: var(--sp-8) var(--sp-10);
  border-radius: var(--r-sm);
  background: var(--surface-2);
  color: var(--text-3);
  font-size: var(--fs-2);
  line-height: 1.5;
}
footer {
  display: flex;
  justify-content: flex-end;
  gap: var(--sp-8);
  padding: var(--sp-12) var(--sp-18);
  border-top: 0.5px solid var(--border-1);
}
button.danger-solid {
  background: var(--danger);
  border-color: transparent;
  color: var(--on-accent);
}
button.danger-solid:hover {
  filter: brightness(1.06);
}
</style>
