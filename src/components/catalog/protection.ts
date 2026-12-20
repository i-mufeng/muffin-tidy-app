export interface Settings { interval_hours: number; upload_kib: number; download_kib: number }
interface Card { snapshot_id: string; index_id: string; digest: string; files: number; generation_id: string }
interface Generation {
  generation_id: string; through_seq: number; phase: string; snapshot_id: string | null;
  detached_at: number | null; verified_at: number | null; checked_at: number | null; elapsed_ms: number | null; card: Card | null;
}
export interface Target {
  target_id: string; repo_id: string; tool_version: string;
  destination: { Disk: string } | { Rest: string };
  state: string; failure: string | null; settings: Settings; last_verified: number | null; last_attempt: number | null;
  independent: boolean; pending_changes: boolean; pending_files: number; pending_decisions: number; attempts: number; next_due: number;
  latest: Card | null; history: Generation[];
}
export interface Gap { file_id: string; sha256: string; bytes: number; asset_ids: string[] }
export function selectDigest(event: FocusEvent) { (event.target as HTMLInputElement).select(); }
export function date(seconds: number | null) { return seconds ? new Date(seconds * 1000).toLocaleString() : "暂无"; }
export const states: Record<string, string> = {
  ready: "等待首次执行", running: "任务进行中", offline: "目标不可用", retry: "需重试",
  planned: "已计划，尚无完整回执", written: "已写入，尚未核对清单", listed: "已收录，尚未核验",
  verified: "已读回核验", review: "待复核，可能共用异常数据", degraded: "核验异常，已停止计入覆盖",
};
export const failures: Record<string, string> = {
  unavailable: "请检查磁盘或网络、仓库身份与凭据", interrupted: "上次任务中断，请重新核对",
  write: "写入未完成，请检查目标空间和权限", listing: "目标清单缺失或不一致",
  readback: "原件回读失败，请检查临时空间和仓库完整性", index: "独立索引未通过核验",
  access: "请核对 Restic 版本或重新绑定系统凭据",
  space: "索引、原片暂存区或备份目标空间不足，请腾出空间再重试",
  seal: "封代失败，请核对原片状态和临时空间",
};
