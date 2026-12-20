<template>
  <div class="lib-box lib-stack">
    <h2>迁入决定 · {{ rows.length }} 条</h2>
    <p v-if="!rows.length" class="lib-muted">本批暂无可迁入的临时决定。</p>
    <template v-else>
      <p>只会写入逐项勾选的决定。成员缺失、版本变化、临时决定不一致或已有决定冲突的项目需在图库里重新检查。</p>
      <div class="lib-table">
        <table>
          <thead><tr><th>应用</th><th>来源成员</th><th>建议</th><th>冲突</th></tr></thead>
          <tbody>
            <tr v-for="(row,i) of rows.slice(offset,offset + limit)" :key="offset + i">
              <td><input :aria-label="'迁入 ' + row.names.join(' ')" type="checkbox" :value="offset+i" v-model="approved"
                :disabled="lib.busy || !eligible(row)"></td>
              <td>{{ row.names.join("、") }}</td>
              <td>{{ labels[row.action] || "不转换" }}</td>
              <td class="lib-warning">{{ row.reason }}</td>
            </tr>
          </tbody>
        </table>
      </div>
      <div v-if="rows.length > limit" class="lib-row">
        <button :disabled="!offset" @click="offset -= limit">上一页</button>
        第 {{ offset / limit + 1 }} 页
        <button :disabled="offset + limit >= rows.length" @click="offset += limit">下一页</button>
      </div>
      <div><button class="lib-primary" :disabled="lib.busy || !approved.length" @click="apply">
        确认迁入 {{ approved.length }} 条决定
      </button></div>
    </template>
  </div>
</template>

<script setup lang="ts">
import { ref } from "vue";
import { useCatalogStore } from "../../stores/catalog";
import type { Proposal, Receipt } from "../../lib/catalog";
const props = defineProps<{ rows: Proposal[]; batchId: string }>();
const emit = defineEmits<{ applied: [] }>();
const lib = useCatalogStore();
const approved = ref<number[]>([]);
const labels: Record<string, string> = { select: "精选", reject: "剔除" };
const eligible = (row: Proposal) => !row.reason && (row.action === "select" || row.action === "reject");
const offset = ref(0);
const limit = 50;
function apply() {
  const rows = approved.value.map(index => props.rows[index]).filter(eligible);
  if (!rows.length) return;
  return lib.run("迁入决定", async () => {
    const result = await lib.call<Receipt>("migration", {
      batch_id: props.batchId, approved: rows, operation_id: crypto.randomUUID(),
    });
    lib.reconcile(result);
    emit("applied");
    await lib.load();
    await lib.saveView();
    await lib.refreshStats();
  });
}
</script>
