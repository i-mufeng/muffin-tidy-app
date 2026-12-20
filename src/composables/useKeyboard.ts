import { onMounted, onUnmounted } from "vue";
import { useProjectStore } from "../stores/project";

export function ignoreShortcut(e: KeyboardEvent) {
  if (e.defaultPrevented || e.isComposing || e.altKey) return true;
  if (e.target instanceof HTMLElement && (
    e.target.isContentEditable || e.target.matches("input, textarea, select") ||
    (e.target.matches("video") && e.key !== "Escape") ||
    (e.key === " " && e.target.matches("button, summary"))
  )) return true;
  if (e.repeat && !e.key.startsWith("Arrow")) return true;
  return (e.ctrlKey || e.metaKey) && (e.key.toLowerCase() !== "z" || e.shiftKey);
}

export function useKeyboard(cols: () => number, focusGrid: () => void) {
  const store = useProjectStore();

  function onKey(e: KeyboardEvent) {
    if (store.modalOpen || ignoreShortcut(e)) return;

    if (e.key.startsWith("Arrow")) focusGrid();
    switch (e.key) {
      case "e":
      case "E":
        if (!store.canExport) break;
        e.preventDefault();
        store.openExport();
        break;

      case "Enter":
        if (e.target instanceof HTMLElement && e.target.matches("button, summary")) break;
        e.preventDefault();
        store.openViewer(store.focusedIndex);
        break;
      case "ArrowRight": e.preventDefault(); store.moveFocus(1); break;
      case "ArrowLeft":  e.preventDefault(); store.moveFocus(-1); break;
      case "ArrowDown":  e.preventDefault(); store.moveFocus(cols()); break;
      case "ArrowUp":    e.preventDefault(); store.moveFocus(-cols()); break;

      case " ":
        e.preventDefault();
        if (store.viewFilter === "removed") store.restoreFile(store.focusedIndex);
        else store.toggleMark(store.focusedIndex);
        break;

      case "d":
      case "D":
      case "Delete":
        if (store.viewFilter === "removed") break;
        e.preventDefault();
        store.removeFile(store.focusedIndex);
        break;

      case "z":
      case "Z":
        if (e.ctrlKey || e.metaKey) {
          e.preventDefault();
          store.undoLast();
        }
        break;
    }
  }

  onMounted(() => window.addEventListener("keydown", onKey));
  onUnmounted(() => window.removeEventListener("keydown", onKey));
}
