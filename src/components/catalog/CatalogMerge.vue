<template>
  <div class="lib-screen">
    <section class="lib-sheet narrow lib-stack">
      <h1>{{ merging ? "合并为同一组" : "确认当前成员" }}</h1>
      <p v-if="merging">第一组为主体，其他组的成员将并入。请核对以下全部成员是否属于同一次拍摄。</p>
      <div class="lib-box lib-stack" v-for="(item,i) in candidates" :key="item.asset_id">
        <div class="lib-row">
          <strong>{{ i === 0 ? "主体" : "并入" }} · 第 {{ item.asset_rev }} 版</strong>
          <span :class="{ 'lib-warning': item.state !== 'complete' }">{{ stateNames[item.state] }}</span>
        </div>
        <p v-for="m of item.members" class="lib-text" :key="m.role + ':' + m.ordinal">
          {{ roleNames[m.role] || m.role }} · {{ m.name }} · {{ sizeText(m.bytes) }}
        </p>
      </div>
      <p class="lib-warning">这会生成新版本，需重新筛选。原件不会删除，普通撤销无法撤销此次确认。</p>
      <label><input type="checkbox" v-model="accepted" :disabled="lib.busy">我已逐项核对成员和分组</label>
      <div class="lib-row">
        <button :disabled="lib.busy" @click="lib.panel = 'browse'">返回</button>
        <button :disabled="lib.busy || !accepted || !candidates.length" class="lib-primary" @click="confirm">
          {{ merging ? "确认合并" : "确认分组" }}
        </button>
      </div>
    </section>
  </div>
</template>

<script setup lang="ts">
import { computed, ref } from "vue";
import { useCatalogStore } from "../../stores/catalog";
import { keyOf, roleNames, sizeText, stateNames, type Asset } from "../../lib/catalog";
const lib = useCatalogStore();
const accepted = ref(false);
const candidates = computed(() => lib.checked.size ? [...lib.checked.values()] : lib.focused ? [lib.focused] : []);
const merging = computed(() => candidates.value.length > 1);
function confirm() {
  if (!accepted.value) return;
  return lib.run("确认成员", async () => {
    const result = await lib.call<Asset>("merge", {
      operation_id: crypto.randomUUID(), revisions: candidates.value.map(keyOf),
    });
    lib.checked.clear();
    lib.panel = "browse";
    await lib.load({ filter: "all", sort: lib.view.sort, focus_id: result.asset_id, offset: 0 });
    lib.notice = "已创建新版本，请重新核对筛选决定。";
    await lib.refreshStats();
  });
}
</script>
