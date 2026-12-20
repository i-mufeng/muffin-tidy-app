<template>
  <div class="home">
    <div class="card">
      <div class="logo">🧁</div>
      <h1 class="title">Muffin Tidy</h1>
      <p class="subtitle">选择一个目录开始整理媒体文件</p>

      <button class="btn-open" @click="pickDir" :disabled="loading">
        {{ loading ? '扫描中…' : '📁 打开目录' }}
      </button>

      <button class="btn-phone" :disabled="loading" @click="store.openImport()">📱 从手机导入</button>

      <button class="btn-phone library" :disabled="loading" @click="library.enter()">
        <svg width="16" height="16" viewBox="0 0 20 20" fill="none" stroke="currentColor" stroke-width="1.5" aria-hidden="true">
          <rect x="2" y="5" width="15" height="13" rx="2" /><path d="M5 2h11q3 0 3 3v9M3 15l4-4 3 3 3-3 4 4"/><circle cx="12" cy="9" r="1"/>
        </svg>
        本地图库 <small>保存进度与原片</small>
      </button>

      <div v-if="error || store.scanError" class="error" role="alert">{{ error || store.scanError }}</div>

      <div class="hints">
        <div class="hint-row"><kbd>Space</kbd> 标记 / 取消标记</div>
        <div class="hint-row"><kbd>D</kbd> / <kbd>Del</kbd> 从工程移除（不删文件）</div>
        <div class="hint-row"><kbd>↑ ↓ ← →</kbd> 导航</div>
        <div class="hint-row"><kbd>Ctrl Z</kbd> 撤销</div>
      </div>
    </div>
  </div>
</template>

<script setup lang="ts">
import { ref } from "vue";
import { open } from "@tauri-apps/plugin-dialog";
import { useProjectStore } from "../stores/project";
import { useCatalogStore } from "../stores/catalog";

const store = useProjectStore();
const library = useCatalogStore();
const loading = ref(false);
const error = ref<string | null>(null);

async function pickDir() {
  error.value = null;
  if (loading.value) return;
  loading.value = true;
  try {
    const selected = await open({ directory: true, multiple: false });
    if (!selected || typeof selected !== "string") return;
    await store.openDirectory(selected);
  } catch (e) {
    error.value = String(e);
  } finally {
    loading.value = false;
  }
}
</script>

<style scoped>
.home {
  display: flex;
  align-items: safe center;
  justify-content: center;
  height: 100%;
  overflow-y: auto;
  padding: 20px;
  background: var(--bg-base);
}

.card {
  display: flex;
  flex-direction: column;
  align-items: center;
  gap: 12px;
  padding: 48px;
  background: var(--bg-panel);
  border: 1px solid var(--border);
  border-radius: 12px;
  width: 380px;
  max-width: 100%;
  padding: clamp(20px, 5vw, 48px);
}

.logo { font-size: 48px; }

.title {
  margin: 0;
  font-size: 24px;
  font-weight: 700;
  color: var(--text-primary);
}

.subtitle {
  margin: 0;
  font-size: 14px;
  color: var(--text-secondary);
}

.btn-open {
  width: 100%;
  padding: 12px;
  background: var(--accent);
  color: #000;
  border: none;
  border-radius: 6px;
  font-size: 14px;
  font-weight: 600;
  cursor: pointer;
  margin-top: 8px;
}
.btn-open:hover { filter: brightness(1.1); }
.library { display: flex; align-items: center; justify-content: center; gap: 8px; }
.library svg { color: var(--accent); }
.library small { color: var(--text-secondary); }
.library:hover { border-color: var(--accent); }
.btn-open:disabled { opacity: 0.5; cursor: default; }

.error {
  color: #ef4444;
  font-size: 12px;
  text-align: center;
}

.hints {
  width: 100%;
  padding-top: 8px;
  border-top: 1px solid var(--border);
  display: flex;
  flex-direction: column;
  gap: 4px;
}
.hint-row {
  font-size: 12px;
  color: var(--text-secondary);
  display: flex;
  align-items: center;
  gap: 8px;
}
kbd {
  background: var(--bg-card);
  border: 1px solid var(--border);
  border-radius: 3px;
  padding: 1px 6px;
  font-size: 11px;
  font-family: monospace;
  color: var(--text-primary);
}
</style>

<style scoped>
.btn-phone { width: 100%; padding: 12px; border: 1px solid var(--border); border-radius: 6px; background: var(--bg-card); color: var(--text-primary); cursor: pointer; }
button:focus-visible { outline: 2px solid var(--accent); outline-offset: 3px; }
</style>
