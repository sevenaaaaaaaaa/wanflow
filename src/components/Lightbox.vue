<script setup lang="ts">
import { computed, ref, watch } from "vue";
import { api, assetUrl, fmtBytes, fmtTime, previewUrl, type CarrierItem, type MediaItem } from "../api";
import { errText } from "../errors";
import Icon from "./Icon.vue";

const props = defineProps<{ item: MediaItem; pos: number; count: number }>();
defineEmits<{
  close: [];
  prev: [];
  next: [];
  decide: [d: "keep" | "reject" | "pending"];
  stars: [s: number];
  dup: [g: number];
  arena: [g: number];
}>();

const src = computed(() => (props.item.kind === "video" ? assetUrl(props.item.path) : previewUrl(props.item)));

const copiesOpen = ref(false);
const carriers = ref<CarrierItem[]>([]);
const carriersLoading = ref(false);
const carriersError = ref("");

const KIND_LABEL: Record<string, string> = {
  folder: "本地文件夹",
  qq: "QQ·微信",
  photos: "照片图库",
  webdav: "网盘",
};
const AVAIL_LABEL: Record<string, string> = {
  local: "本地可用",
  missing: "文件缺失",
  unavailable: "暂不可用",
  remote: "远端",
  staging: "远端暂存",
};

function sourceKindLabel(kind: string | null): string {
  return kind ? (KIND_LABEL[kind] ?? kind) : "未关联来源";
}
function availLabel(a: string): string {
  return AVAIL_LABEL[a] ?? a;
}

watch(
  () => props.item.id,
  () => {
    copiesOpen.value = false;
    carriers.value = [];
    carriersError.value = "";
    carriersLoading.value = false;
  },
);

async function toggleCopies() {
  if (copiesOpen.value) {
    copiesOpen.value = false;
    return;
  }
  copiesOpen.value = true;
  if (props.item.assetId === null) {
    carriers.value = [];
    return;
  }
  carriersLoading.value = true;
  carriersError.value = "";
  try {
    carriers.value = await api.assetCarriers(props.item.assetId);
  } catch (e) {
    carriersError.value = errText(e);
  } finally {
    carriersLoading.value = false;
  }
}
</script>

<template>
  <div class="lightbox" @mousedown.self="$emit('close')">
    <div class="lb-main">
      <button class="lb-nav prev" @click="$emit('prev')" :disabled="pos <= 1" title="上一张 ←">‹</button>
      <video v-if="item.kind === 'video'" :src="src" controls autoplay />
      <img v-else :src="src" @click="$emit('next')" title="点击下一张" draggable="false" />
      <button class="lb-nav next" @click="$emit('next')" :disabled="pos >= count" title="下一张 →">›</button>
    </div>

    <aside v-if="copiesOpen" class="lb-copies" aria-label="同一素材的副本">
      <header>
        <b>同一张有 {{ item.carrierCount }} 个副本</b>
        <span class="spacer"></span>
        <button class="ghost icon-only" title="关闭副本列表" aria-label="关闭副本列表" @click="copiesOpen = false">
          <Icon name="x" :size="13" />
        </button>
      </header>
      <p class="hint lb-copies-tip">各副本来自不同设备或来源；决策、标签与精选集仍按单条记录保存。</p>
      <p v-if="carriersError" class="lb-copies-err">{{ carriersError }}</p>
      <p v-else-if="carriersLoading" class="hint">读取副本来源…</p>
      <p v-else-if="carriers.length === 0" class="hint">还没有物理副本记录</p>
      <ul v-else class="lb-copy-list">
        <li v-for="c in carriers" :key="c.id" class="lb-copy" :class="{ primary: c.isPrimary }">
          <div class="lb-copy-top">
            <span v-if="c.isPrimary" class="chip accent">主副本</span>
            <span class="lb-copy-src">{{ c.sourceLabel || sourceKindLabel(c.sourceKind) }}</span>
            <span class="spacer"></span>
            <span class="hint">{{ availLabel(c.availability) }}</span>
          </div>
          <div class="lb-copy-meta">
            {{ sourceKindLabel(c.sourceKind) }}<template v-if="c.deviceName"> · {{ c.deviceName }}</template>
            · {{ fmtBytes(c.sizeBytes) }}
          </div>
          <div class="lb-copy-loc" :title="c.locator">{{ c.locator }}</div>
        </li>
      </ul>
    </aside>

    <div class="lb-bar">
      <span class="lb-meta">
        <b>{{ pos }}/{{ count }}</b> · {{ item.filename }} · {{ fmtTime(item.effTime) }}（{{ item.timeSource }}）
        · {{ fmtBytes(item.sizeBytes) }}
        <template v-if="item.width"> · {{ item.width }}×{{ item.height }}</template>
        <template v-if="item.quality !== null"> · 质量 {{ Math.round(item.quality) }}</template>
        <span v-if="item.dupGroup !== null" class="chip accent" style="cursor: pointer; margin-left: var(--sp-8)" @click="$emit('dup', item.dupGroup!)">重复组</span>
        <span v-if="item.burstGroup !== null" class="chip" style="cursor: pointer; margin-left: var(--sp-6)" @click="$emit('arena', item.burstGroup!)">连拍擂台</span>
        <button
          v-if="item.carrierCount > 1"
          type="button"
          class="chip accent lb-copies-btn"
          :aria-expanded="copiesOpen"
          title="查看同一张照片的副本与来源"
          @click="toggleCopies"
        >同一张有 {{ item.carrierCount }} 个副本</button>
      </span>

      <span class="starpick" aria-label="星级">
        <button
          v-for="s in 5"
          :key="s"
          class="starbtn"
          :class="{ on: (item.stars ?? 0) >= s }"
          :title="`${s} 星（${s}）`"
          @click="$emit('stars', (item.stars === s ? 0 : s))"
        >★</button>
      </span>
      <span style="width: 1px; height: 18px; background: var(--border-2)"></span>
      <button class="primary" @click="$emit('decide', 'keep')"><Icon name="check" :size="13" /> 保留</button>
      <button @click="$emit('decide', 'pending')">待定</button>
      <button class="negative" @click="$emit('decide', 'reject')"><Icon name="x" :size="13" /> 淘汰</button>
      <button class="ghost" @click="$emit('close')"><kbd>esc</kbd></button>
    </div>
  </div>
</template>