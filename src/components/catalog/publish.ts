import type { AssetKey } from "../../lib/catalog";

export interface Album { id: string; name: string; owner_id: string; private: boolean }
export interface Binding {
  binding_rev: string;
  endpoint: { destination_id: string; api_base: string };
  probe: {
    instance_id: string; version: string; account_id: string;
    partners_clear: boolean; permissions_ok: boolean; albums: Album[];
    compatibility: { contract: string; isolated: boolean; server_restore_verified: boolean; supported: string[] };
  };
}
interface Part {
  file_id: string; source_identity: string; role: string; ext: string; bytes: number;
  sha256: string; sha1: string; modified_ms: number;
}
interface Candidate extends AssetKey {
  item_id: string; kind: string | null; parts: Part[]; blocked: string | null;
}
export interface Preview {
  plan_id: string; digest: string; binding_rev: string; destination_id: string;
  library_id: string; epoch: string; api_base: string; account_id: string; album: Album;
  expires_at: number; items: Candidate[];
}
export interface Status {
  item_id: string; asset_id: string; state: string; revoked: boolean; reason: string | null;
  remote_id: string | null; checked_at: number | null; next_run: number;
}
export interface Report { plan: Preview; confirmed: boolean; items: Status[] }

export const kinds: Record<string, string> = {
  photo: "照片", video: "视频", live: "实况", huawei: "华为动态", embedded: "内嵌动态", raw: "RAW",
};
const phases: Record<string, string> = {
  queued: "等待查重", motion: "待发动态视频", video_check: "核验动态视频", upload: "等待上传",
  verify: "等待核验", album: "等待入册", postcheck: "核对相册", reconciling: "只读对账中",
};
export const labels: Record<string, string> = {
  ...phases, preview: "未确认", cancelled: "已撤销", blocked: "已阻止",
  inflight: "请求处理中", verified: "已核验", needs_review: "待人工核对",
};

export function writable(b: Binding) {
  const p = b.probe, c = p.compatibility;
  return Boolean(p.instance_id && p.version && p.account_id && p.partners_clear && p.permissions_ok &&
    c.contract && c.supported.length && (c.isolated || c.server_restore_verified));
}
export function eligible(b: Binding, a: Album) {
  return Boolean(a.id && a.private && a.owner_id === b.probe.account_id &&
    b.probe.albums.filter(other => other.id === a.id).length === 1);
}
export function canCancel(i: Status) {
  return !i.revoked && i.state !== "verified" && i.state !== "blocked";
}
export function ready(r: Report, now: number) {
  return r.confirmed && now < r.plan.expires_at &&
    r.items.some(i => !i.revoked && i.next_run <= now && Object.prototype.hasOwnProperty.call(phases, i.state));
}
export function time(seconds: number) {
  return new Date(seconds * 1000).toLocaleString();
}
