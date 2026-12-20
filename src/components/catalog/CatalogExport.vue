<template>
  <div class="lib-screen">
    <section class="lib-sheet lib-stack">
      <h1>本地导出</h1>
      <p class="lib-muted">查询范围为「{{ filters[lib.view.filter] }}」，包含所有页面。导出会复制文件，原片中可能保留位置等隐私信息。</p>
      <div v-if="lib.page" class="lib-box lib-stack">
        <div class="lib-row">
          <label>范围
            <select aria-label="导出范围" v-model="scope" :disabled="lib.busy">
              <option value="all">查询中全部未剔除项（{{ all }} 组）</option>
              <option value="selected">查询中仅精选（{{ lib.page.selected }} 组）</option>
              <option value="checked">仅显式勾选（{{ lib.checked.size }} 组）</option>
            </select>
          </label>
          <label>内容
            <select aria-label="导出内容" v-model="representation" :disabled="lib.busy">
              <option value="originals">整组原件</option><option value="primary">仅主文件</option>
            </select>
          </label>
        </div>
        <p v-if="representation === 'primary'" class="lib-warning">仅交付主文件可能丢失实况视频、关联 RAW 和侧车，无法代替备份。</p>
        <p v-if="scope === 'checked'" class="lib-warning">勾选可能来自其他页面或筛选范围。请逐项核对下方预演。</p>
        <FolderField v-model="folder" label="选择导出目录" hint="已有目录，不能与图库或原片目录重叠" />
        <div class="lib-row">
          <button :disabled="lib.busy || !folder || !count" @click="preview">预演导出</button>
          <span v-if="!count" class="lib-muted">此范围暂无可导出项</span>
        </div>
      </div>
      <p v-else class="lib-warning">请先返回浏览页面并刷新图库。</p>
      <div v-if="plan" class="lib-stack lib-box">
        <h2>预演清单 · {{ plan.assets }} 组 · {{ plan.files }} 件 · 已存在 {{ plan.existing }} 件</h2>
        <p class="lib-muted lib-text">计划摘要　{{ plan.digest }}</p>
        <div class="lib-table">
          <table>
            <thead><tr><th>成员</th><th>原始名称</th><th>相对目标</th><th>状态</th></tr></thead>
            <tbody>
              <tr v-for="(entry,i) of plan.entries.slice(offset,offset + limit)" :key="offset + i">
                <td>{{ roleNames[entry.role] || entry.role }}</td>
                <td>{{ entry.name }}</td>
                <td>{{ entry.relative_target }}</td>
                <td>{{ entry.existing ? "已存在" : "新增" }}</td>
              </tr>
            </tbody>
          </table>
        </div>
        <div class="lib-row" v-if="plan.entries.length > limit">
          <button :disabled="!offset" @click="offset -= limit">上一页</button>
          {{ offset / limit + 1 }} / {{ Math.ceil(plan.entries.length / limit) }}
          <button :disabled="offset + limit >= plan.entries.length" @click="offset += limit">下一页</button>
        </div>
        <div class="lib-row">
          <button class="lib-primary" :disabled="lib.busy || !plan.files" @click="commit">确认导出</button>
          <span class="lib-muted">将按此清单核对版本，文件同名时不会覆盖。</span>
        </div>
      </div>
      <div v-if="result" class="lib-box lib-stack" role="status">
        <h2 :class="result.errors.length ? 'lib-warning' : 'lib-good'">
          导出结果 · 新增 {{ result.copied }} 件 · 已存在 {{ result.existing }} 件 · {{ result.errors.length }} 个错误
        </h2>
        <ul class="lib-text" v-if="result.errors.length">
          <li v-for="(message,i) of result.errors" :key="i">{{ message }}</li>
        </ul>
        <p v-if="result.errors.length">请核对文件及筛选决定，修复后重新预演。</p>
      </div>
    </section>
  </div>
</template>

<script setup lang="ts">
import { computed, ref, shallowRef, watch } from "vue";
import { useCatalogStore } from "../../stores/catalog";
import { filters, keyOf, roleNames, type ExportPlan, type ExportResult, type Folder } from "../../lib/catalog";
import FolderField from "./FolderField.vue";
const lib = useCatalogStore();
const folder = ref<Folder | null>(null);
const scope = ref(lib.checked.size ? "checked" : "selected");
const representation = ref("originals");
const all = computed(() => lib.view.filter === "reject" ? 0 : lib.page?.total || 0);
const count = computed(() => scope.value === "checked" ? lib.checked.size
  : scope.value === "selected" ? lib.page?.selected : all.value);
const plan = shallowRef<ExportPlan | null>(null);
const offset = ref(0);
const limit = 100;
const result = shallowRef<ExportResult | null>(null);
function reset() { plan.value = null; result.value = null; offset.value = 0; }
watch([folder, scope, representation], reset);
function preview() {
  if (!folder.value || !count.value) return;
  const target = folder.value.token;
  return lib.run("预演导出", async () => {
    reset();
    plan.value = await lib.call<ExportPlan>("plan_export", {
      operation_id: crypto.randomUUID(), target, query: lib.query(), scope: scope.value,
      checked: scope.value === "checked" ? [...lib.checked.values()].map(keyOf) : [],
      representation: representation.value,
    });
  });
}
function commit() {
  if (!plan.value) return;
  const { plan_id, digest } = plan.value;
  return lib.run("导出文件", async () => {
    plan.value = null;
    result.value = await lib.call<ExportResult>("commit_export", {
      operation_id: crypto.randomUUID(), plan_id, digest,
    });
  });
}
</script>
