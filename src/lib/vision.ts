import type { Asset, AssetKey } from "./catalog";

export interface CandidateGroup {
  group_id: string; representative: string; manual: boolean; pinned_id: string | null;
  snapshot_id: string; candidates: string[]; unscored: number; review_hint: boolean;
  members: {
    asset: Asset; score: number | null; reason: string; cached: boolean;
    technical_score: number | null; selection: string | null; excluded: string | null; duplicate_of: string | null;
  }[];
}
export type Split = "train" | "dev" | "test";
export interface TrialGroup {
  group_id: string; event_id: string; members: AssetKey[]; blocked: boolean;
  status: "done" | "pending" | "choose" | "none" | "skip";
}
export interface Trial {
  motion?: boolean;
  trial_id: string; split: Split; seq: number; groups: TrialGroup[];
  state: "open" | "sealed" | "withdrawn" | "invalid" | "consumed";
}
export interface Rate { hits: number; total: number; event_count: number; event_mean: number | null }
export interface Metrics {
  details: { reference: number; algorithm: number | null; size: number; overlap: number; algorithm_size: number;
    split: boolean; merged: boolean; hit: boolean | null; required_missed: number;
    none_shortlisted?: boolean; all_required_missed?: boolean }[];
  groups: number; events: number; skipped: number; no_qualified: number; unavailable: number;
  split: number; merged: number; missing: number; missing_members: number; unscored: number;
  required: number; required_missed: number; all_required_missed: number; over_limit: number;
  unavoidable_required_misses: number; false_pushes: number;
  hit_at_four: Rate; compressed_hit_at_four: Rate; conditional_top1: Rate;
  end_to_end_top1: Rate; acceptable_top1: Rate; required_miss_rate: Rate; false_push_rate: Rate;
  fallbacks: number; unavailable_rate: Rate; fallback_rate: Rate;
}

export type LocalConfig = { installed: false } | {
  installed: true; revision: string; cuda: boolean; cuda_available: boolean; package: string; model: string; ort: string;
};
export interface LocalResult {
  seq: number; hits: number; computed: number; retries: number; infer_us: number;
  groups: { group: CandidateGroup; backend: "rules" | "cpu" | "cuda"; note: string }[];
}
export interface Comparison {
  protocol: string; current_active: boolean; semantic_groups: number; fallback_groups: number;
  baseline: Metrics; current: Metrics; quality_pool: Metrics; explore_last: Metrics;
}
