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
  embedded_motion_sha1?: string; embedded_motion_sha256?: string;
  publication_cid?: string; published_sha256?: string; original_sha1?: string;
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
  remote_id: string | null; motion_id?: string | null; checked_at: number | null; next_run: number;
}
export interface Report { plan: Preview; confirmed: boolean; items: Status[] }

export const kinds: Record<string, string> = {
  photo: "照片", video: "视频", live: "实况照片", huawei: "华为动态", embedded: "内嵌动态", raw: "RAW",
};
export const dynamicFormats = [
  { kind: "live", label: "实况照片（静图 + MOV）" },
  { kind: "huawei", label: "华为动态（静图 + MP4）" },
  { kind: "embedded", label: "内嵌动态（JPEG）" },
];
export const isDynamic = (kind?: string | null) => dynamicFormats.some(f => f.kind === kind);

// Only display a publishable representation when the native plan actually
// lists the required members and the chosen binding has verified its kind.
export function blockedReason(c: Candidate, target?: Binding) {
  if (c.blocked) return c.blocked;
  if (!c.kind || !target?.probe.compatibility.supported.includes(c.kind)) return "当前目标未验证此类型";
  const [main, motion] = c.parts;
  const paired = c.kind === "live" || c.kind === "huawei";
  const complete = paired
    ? c.parts.length === 2 && main.role === "still" && motion.role === "motion" &&
      ["jpg", "jpeg", "heic", "heif"].includes(main.ext) &&
      main.file_id !== motion.file_id && motion.ext === (c.kind === "live" ? "mov" : "mp4")
    : c.parts.length === 1 && main.role === c.kind;
  if (!complete) return "预演成员与类型不符，请重新预演";
  if (c.parts.some(f => f.publication_cid && (!f.published_sha256 || !f.original_sha1))) {
    return "发布副本缺少校验摘要，请重新预演";
  }
  if (c.kind === "embedded" && (!["jpg", "jpeg"].includes(main.ext) ||
    !main.embedded_motion_sha1 || !main.embedded_motion_sha256)) return "未核实内嵌视频，请重新预演";
  return null;
}

export function historyRows(report: Report) {
  const candidates = new Map(report.plan.items.map(c => [c.item_id, c]));
  return report.items.map(i => {
    const candidate = candidates.get(i.item_id);
    const kind = candidate?.kind;
    const dynamic = isDynamic(kind);
    const identified = !!kind && Object.prototype.hasOwnProperty.call(kinds, kind) &&
      candidate?.asset_id === i.asset_id && !candidate.blocked;
    const paired = !!i.motion_id && i.remote_id !== i.motion_id;
    const verified = i.state === "verified" && identified && !i.revoked && !!i.checked_at &&
      !!i.remote_id && (dynamic ? paired : !i.motion_id);
    let label = labels[i.state] || i.state;
    if (i.state === "verified") {
      if (verified) label = dynamic ? "配对与入册已核验" : "入册已核验";
      else label = dynamic && !paired ? "缺少配对回执，请核对" : "发布回执不完整，请核对";
    } else if (dynamic && i.state === "upload" && kind !== "embedded") label = "待发静图并关联视频";
    else if (dynamic && i.state === "verify") label = "核验动态配对";
    const remapped = candidate?.parts.some(f => !!f.publication_cid);
    return { ...i, kind, dynamic, remapped, verified, label };
  });
}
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
