import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import type { useProjectStore } from "../stores/project";

export type Workset = ReturnType<ReturnType<typeof useProjectStore>["snapshotWorkset"]>;
export interface Folder { token: string; path: string }
export interface Upgrade { token: string; library_id: string; change_seq: number; from_version: number; to_version: number }
export interface Session { session: string; library_id: string; epoch: string; root: string; media: string; change_seq: number }
export interface Stats { exposure_seq: number; charge_seq: number; pending_changes: boolean; files: number; assets: number; change_seq: number; source_errors: number; pending_backup: number; pending_decisions: number; incomplete: number; device_unverified: number; unassembled: number; last_snapshot: Snapshot | null }
export interface Inventory {
  batch_id: string; enumeration_complete: boolean; candidates: number; excluded: number;
  unknown: number; errors: number; upper_bytes: number; largest_bytes: number;
  available_bytes: number; space_ok: boolean;
}
export interface Batch {
  batch_id: string; state: string; copied: number; reused: number; errors: number;
  pending: number; excluded: number; enumeration_complete: boolean;
}
export interface SourceItem {
  item_id: string; source_relpath: string; kind: string; source_verify: string;
  bytes: number; file_id: string | null; outcome: string; error: string | null;
}
export const filters = {
  all: "全部（不含剔除）", pending: "待筛选", select: "精选", keep: "保留", favorite: "收藏",
  review: "待核对", reject: "已剔除",
};
export type Filter = keyof typeof filters;
export type Decision = "pending" | "select" | "keep" | "reject";
export type Sort = "newest" | "oldest";
export type Action = Decision | "toggle_select" | "restore" | "favorite" | "rate";
export interface View { filter: Filter; sort: Sort; offset: number; focus_id: string | null; undo_id?: string | null }
export interface Query extends View { limit: number; seq?: number }
export interface AssetKey { asset_id: string; asset_rev: number; decision_rev: number }
export interface Member { role: string; ordinal: number; file_id: string; name: string; ext: string; owner_ext: string; bytes: number }
export interface Asset extends AssetKey {
  decision: Decision; rating: number; favorite: boolean; state: string;
  capture_time: string; evidence: string; members: Member[];
}
export interface Page { total: number; selected: number; review: number; offset: number; seq: number; focus_id: string | null; items: Asset[] }
export interface Change extends AssetKey { action: Action; rating?: number }
export interface Proposal extends AssetKey { action: string; reason?: string | null; names: string[] }
export interface Receipt {
  operation_id: string;
  results: (AssetKey & { applied: boolean; reason: string | null })[];
}
export interface ExportPlan {
  plan_id: string; digest: string; assets: number; files: number; existing: number;
  entries: { asset_id: string; role: string; name: string; relative_target: string; existing: boolean }[];
}
export interface ExportResult { copied: number; existing: number; errors: string[] }
export interface Snapshot { exposure_seq: number; charge_seq: number; generation_id: string; digest: string; files: number; through_seq: number; path: string }
export interface Progress { session: string; operation_id: string; current: number }

export function catalogCall<T>(action: string, args: Record<string, unknown> = {}, session?: string): Promise<T> {
  return invoke<T>("catalog_call", { request: { ...args, action, session } });
}
export function cancelCatalog(session: string, operationId: string, itemId?: string) {
  return invoke<void>("catalog_cancel", { session, operationId, itemId });
}
export function onProgress(update: (progress: Progress) => void): Promise<UnlistenFn> {
  return listen<Progress>("catalog-progress", event => update(event.payload));
}
export function keyOf({ asset_id, asset_rev, decision_rev }: AssetKey): AssetKey {
  return { asset_id, asset_rev, decision_rev };
}
export function sameVersion(a: AssetKey, b: AssetKey) {
  return a.asset_id === b.asset_id && a.asset_rev === b.asset_rev && a.decision_rev === b.decision_rev;
}
export function sizeText(bytes: number) {
  const units = ["B", "KiB", "MiB", "GiB", "TiB"];
  let size = bytes, step = 0;
  while (size >= 1024 && step < units.length - 1) { size /= 1024; step++; }
  return size.toFixed(step ? 1 : 0) + " " + units[step];
}
export const roleNames: Record<string, string> = {
  photo: "照片", video: "视频", still: "实况照片", motion: "实况视频",
  embedded: "动态照片", raw: "RAW", sidecar: "侧车", other: "其他",
};
export const stateNames: Record<string, string> = {
  complete: "已完整", incomplete: "缺件", needs_review: "待核对", ready: "待接收",
  blocked: "已阻止", running: "接收中", partial: "部分完成", cancelled: "已取消",
  failed: "失败", succeeded: "已完成", restored: "已恢复", candidate: "候选", unknown: "未知",
  excluded: "已排除", error: "异常", copied: "已接收", reused: "已复用", directory: "目录",
};
