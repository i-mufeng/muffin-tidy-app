import { keyOf, type Asset, type AssetKey, type Query } from "./catalog";
import type { CandidateGroup } from "./vision";

// Native input is the only source of credentials. Image URLs are revocable,
// per-session handles and must never be persisted or used as upload sources.
export type ReviewMode = "send" | "local_only" | "cache_only";
export type ReviewPilot = "pair" | "four" | "reverse";
export type ConfigAction = "connect" | "limits" | "enable" | "disable" | "disconnect" | "cleanup" | "clear";
export interface ReviewGroup {
  snapshot_id?: string; selected: AssetKey[]; mode: ReviewMode; refresh: boolean;
}
export interface PreviewInput {
  seq: number; query: Query; profile: "cpu" | "gpu"; groups: ReviewGroup[]; pilot?: ReviewPilot;
}
export interface ReviewPicture {
  label: string; name: string; url: string; width: number; height: number; bytes: number; local_rank?: number;
}
export interface PreviewGroup {
  request_id: string; mode: ReviewMode; pictures: ReviewPicture[]; reserve_micro: number;
  note?: string; cached_at?: number | null; refresh: boolean;
}
export interface ReviewPlan {
  plan_id: string; digest: string; expires_at: number; model: string; groups: PreviewGroup[];
  reserve_micro: number; calls: number;
}
export interface ReviewResult {
  order?: string[]; evidence?: { id: string; tags: string[] }[]; reason?: string;
}
export interface ReviewJob {
  plan_id: string; request_id: string; version: number; state: string; number: number;
  amount_micro: number; note?: string; result?: ReviewResult | null;
  charge_state?: string | null; budget_day?: string | null;
  expires_at?: number; labels?: { label: string; name: string; local_rank?: number }[]; input_tokens?: number; output_tokens?: number;
}
export interface ReviewCharge {
  plan_id?: string; number?: number; budget_day?: string;
  attempt_id: string; version: number; amount_micro: number;
}
export interface ReviewStatus {
  seq: number; can_send?: boolean; price_rev?: string;
  pilot?: { verified?: boolean; compared?: boolean; billed_micro?: number; pair: boolean; four: boolean; reverse: boolean; valid: number; flips: number; requests: number;
    images: number; input_tokens: number; output_tokens: number; estimated_micro: number; unknown: number };
  configured: boolean; enabled: boolean; cleanup_pending: boolean; model: string;
  revision: string; batch_micro: number; day_micro: number; day_calls: number;
  used_micro: number; reserved_micro: number; unknown_micro: number; remaining_micro: number;
  used_calls: number; reserved_calls: number; remaining_calls: number;
  jobs: ReviewJob[]; unknown: ReviewCharge[]; note?: string;
}
// review_end { plan_id } revokes without waiting on the WebView. review_reset {} on entry.
// review_status {} returns ReviewStatus, as do the mutations below.
// review_verify_pilot { amount_micro }
// review_configure { update: ConfigAction, batch_micro?, day_micro?, day_calls? }
// review_exclude { selected: AssetKey[], exclude: boolean }
// review_confirm { plan_id, digest }
// review_advance { plan_id, request_id, version }
// review_cancel { plan_id, request_id? }
// review_reconcile { attempt_id, version, amount_micro, reason: "billed" | "not_billed" }
// review_preview takes PreviewInput and returns ReviewPlan. All times are Unix seconds.
// Each write and preview receives a new operation_id; no shared id across actions.

export interface ReviewSource {
  seq: number; query: Query; profile: "cpu" | "gpu"; groups: CandidateGroup[];
  selected: Asset[]; semantic: boolean;
}

export interface ReviewRow {
  group: ReviewGroup; names: string[]; number: number; included: boolean;
}
function row(assets: Asset[], number: number, snapshot_id?: string): ReviewRow {
  return {
    included: true, group: { mode: "send", refresh: false, selected: assets.map(keyOf), snapshot_id },
    names: assets.map(a => a.members.find(m => ["photo", "still", "embedded"].includes(m.role))?.name
      || a.members[0]?.name || "未命名"), number,
  };
}

export function candidateRows(groups: CandidateGroup[]): ReviewRow[] {
  return groups.flatMap((g, i) => {
    const members = g.candidates.map(id => g.members.find(m => m.asset.asset_id === id)?.asset);
    if (members.length < 2 || members.length > 4 || members.includes(undefined)) return [];
    return [row(members as Asset[], i + 1, g.snapshot_id)];
  });
}

// Use insertion order and split five remaining items into a trio + pair.
export function manualRows(assets: Asset[]): ReviewRow[] {
  const rows: ReviewRow[] = [];
  if (assets.length < 2) return rows;
  for (let i = 0; i < assets.length;) {
    const size = assets.length - i === 5 ? 3 : 4;
    rows.push(row(assets.slice(i, i + size), rows.length + 1));
    i += size;
  }
  return rows;
}

export function money(value: number) {
  return Number.isSafeInteger(value) && value >= 0
    ? "¥" + (value / 1_000_000).toFixed(6).replace(/(\.\d{2,}?)0+$/, "$1") : "待核对";
}

export function micros(value: string) {
  if (!/^\d{1,8}(?:\.\d{1,6})?$/.test(value)) return -1;
  const [whole, part = ""] = value.split(".");
  return Number(whole) * 1_000_000 + Number(part.padEnd(6, "0"));
}

export const modes = { send: "允许请求", local_only: "留在本机", cache_only: "仅用缓存" };
export const pilots = { pair: "两张合成图", four: "四张合成图", reverse: "交换四张顺序" };
export const policyLink = "https://cdn.deepseek.com/policies/zh-CN/deepseek-privacy-policy.html";

export function previewUrl(url: string) {
  return /^http:\/\/mtidy-review\.localhost\/[a-f\d]{8}-(?:[a-f\d]{4}-){3}[a-f\d]{12}$/i.test(url)
    ? url : undefined;
}

export function reviewTime(seconds: number) {
  return new Date(seconds * 1000).toLocaleString("zh-CN", { hour12: false });
}
