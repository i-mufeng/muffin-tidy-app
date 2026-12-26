import { keyOf, type Asset, type AssetKey, type Member, type Query } from "./catalog";
import type { CandidateGroup } from "./vision";

// Native input is the only source of credentials. Image URLs are revocable,
// per-session handles and must never be persisted or used as upload sources.
export type ReviewMode = "send" | "local_only" | "cache_only";
export type ReviewScope = "cover_only" | "with_frames";
export type FrameSlot = 1 | 2;
export interface FrameChoice { asset_id: string; slot: FrameSlot }
export interface FrameTime { slot: FrameSlot; pts_100ns: number }
export type ReviewPilot = "pair" | "four" | "reverse";
export type ConfigAction = "connect" | "limits" | "enable" | "disable" | "disconnect" | "cleanup" | "clear";
export interface ReviewGroup {
  snapshot_id?: string; selected: AssetKey[]; mode: ReviewMode; refresh: boolean; frames: FrameChoice[];
}
export interface PreviewInput {
  seq: number; query: Query; profile: "cpu" | "gpu"; groups: ReviewGroup[]; pilot?: ReviewPilot;
}
export interface ReviewJpeg {
  url: string; width: number; height: number; bytes: number;
}
export interface ReviewPicture extends ReviewJpeg {
  asset_id?: string; label: string; name: string; selection_no?: number; local_rank?: number;
  frames: (FrameTime & ReviewJpeg)[];
}
export interface PreviewGroup {
  request_id: string; mode: ReviewMode; pictures: ReviewPicture[]; reserve_micro: number;
  scope: ReviewScope; frame_micro: number;
  note?: string; cached_at?: number | null; refresh: boolean;
}
export interface ReviewPlan {
  plan_id: string; digest: string; expires_at: number; model: string; groups: PreviewGroup[];
  reserve_micro: number; calls: number;
}
export interface ReviewResult {
  order?: string[]; evidence?: { id: string; view: "cover" | "f1" | "f2"; tags: string[] }[]; reason?: string;
}
export interface Fusion {
  local: string | null; cloud: string | null; fused: string | null; disagreement: boolean;
  reason: string; order: string[]; scores: number[];
}
export interface ReviewJob {
  plan_id: string; request_id: string; version: number; state: string; number: number;
  amount_micro: number; note?: string; result?: ReviewResult | null; fusion?: Fusion | null;
  charge_state?: string | null; budget_day?: string | null;
  scope?: ReviewScope; expires_at?: number; input_tokens?: number; output_tokens?: number;
  labels?: { label: string; name: string; selection_no?: number; local_rank?: number; frames?: FrameTime[] }[];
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
// review_preview takes PreviewInput and returns ReviewPlan. Deadlines are Unix
// seconds. Frame PTS are relative 100 ns ticks on the video's timeline.
// Each write and preview receives a new operation_id; no shared id across actions.

export interface ReviewSource {
  seq: number; query: Query; profile: "cpu" | "gpu"; groups: CandidateGroup[];
  selected: Asset[]; semantic: boolean;
}

export interface ReviewRow {
  group: ReviewGroup; names: string[]; number: number; included: boolean;
  motion: { asset_id: string; name: string; index: number }[];
}
function ext(member: Member) {
  return (member.ext || member.name.split(".").pop() || "").toLowerCase();
}
// This is a UI hint only. The host revalidates roles, verified sources,
// container structure, orientation and codec support before any preview.
function motionName(asset: Asset) {
  if (asset.state !== "complete" || asset.decision === "reject") return;
  const images = asset.members.filter(m => ["photo", "still", "embedded"].includes(m.role));
  const clips = asset.members.filter(m => m.role === "motion");
  if (images.length !== 1) return;
  const image = images[0];
  const jpeg = ["jpg", "jpeg"].includes(ext(image));
  if (jpeg && image.role === "embedded" && !clips.length) return image.name;
  if (image.role !== "still" || clips.length !== 1) return;
  const clip = clips[0];
  if ((jpeg && ["mov", "mp4"].includes(ext(clip))) || (ext(image) === "heic" && ext(clip) === "mov"))
    return image.name + " + " + clip.name;
}
export function reviewablePhoto(asset: Asset) {
  return asset.state === "complete" && asset.decision !== "reject" &&
    (!!motionName(asset) || asset.members.some(m => m.role === "photo" && ["jpg", "jpeg", "png"].includes(ext(m))));
}
function row(assets: Asset[], number: number, snapshot_id?: string): ReviewRow {
  return {
    included: true, group: { mode: "send", refresh: false, selected: assets.map(keyOf), snapshot_id, frames: [] },
    motion: assets.flatMap((a, index) => {
      const name = motionName(a);
      return name ? [{ asset_id: a.asset_id, name, index }] : [];
    }),
    names: assets.map(a => a.members.find(m => ["photo", "still", "embedded"].includes(m.role))?.name
      || a.members[0]?.name || "未命名"), number,
  };
}

export function frameTime(frame: FrameTime) {
  return (frame.pts_100ns / 10_000_000).toFixed(3) + " 秒";
}

// Native labels are independently shuffled on every uncached preview.
// Check identities and slots, never the display order or the file name.
export function previewMatches(input: PreviewInput, plan: ReviewPlan) {
  if (!plan.plan_id || !plan.digest || !Number.isSafeInteger(plan.expires_at) ||
      !plan.groups.length || plan.groups.length > 8 || plan.groups.length !== (input.pilot ? 1 : input.groups.length) ||
      new Set(plan.groups.map(g => g.request_id)).size !== plan.groups.length ||
      plan.calls !== plan.groups.filter(g => g.mode === "send").length ||
      !Number.isSafeInteger(plan.reserve_micro) ||
      plan.reserve_micro !== plan.groups.reduce((sum, g) => sum + g.reserve_micro, 0)) return false;
  return plan.groups.every((g, index) => {
    const requested = input.groups[index];
    const count = requested?.selected.length ?? (input.pilot === "pair" ? 2 : 4);
    const frames = requested?.frames ?? [];
    if (!g.request_id || count < 2 || count > 4 || count !== g.pictures.length ||
        !Number.isSafeInteger(g.reserve_micro) || (g.mode === "send" ? g.reserve_micro <= 0 : g.reserve_micro !== 0) ||
        !Object.prototype.hasOwnProperty.call(modes, g.mode) || (requested && (g.refresh !== requested.refresh ||
          (g.mode === "send" && requested.mode !== "send") ||
          (requested.mode === "local_only" && g.mode !== "local_only"))) ||
        g.scope !== (frames.length ? "with_frames" : "cover_only") ||
        !Number.isSafeInteger(g.frame_micro) || g.frame_micro < 0 || g.frame_micro > g.reserve_micro ||
        (g.mode === "send" && frames.length > 0) !== (g.frame_micro > 0)) return false;
    const remaining = new Set(requested?.selected.map(a => a.asset_id));
    return g.pictures.every((pic, i) => {
      if (pic.label !== "ABCD"[i] || !Array.isArray(pic.frames)) return false;
      if (input.pilot) return !pic.frames.length && !pic.asset_id;
      if (!pic.asset_id || !remaining.delete(pic.asset_id) ||
          !pic.selection_no || !Number.isSafeInteger(pic.selection_no) ||
          requested.selected[pic.selection_no - 1]?.asset_id !== pic.asset_id) return false;
      const slots = frames.filter(f => f.asset_id === pic.asset_id).map(f => f.slot).sort();
      return pic.frames.length === slots.length && slots.length <= 2 && pic.frames.every((f, j) =>
        f.slot === slots[j] && Number.isSafeInteger(f.pts_100ns) && f.pts_100ns >= 0 && f.pts_100ns <= 100_000_000 &&
        (j === 0 || f.pts_100ns > pic.frames[j-1].pts_100ns));
    });
  });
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
