import type { Metrics } from "./vision";

export type Branch = "technical" | "semantic";
export type Source = Branch | "fixed" | "s03" | "other_s03";
export interface TrainingStats {
  events: number;
  pairs: number;
  missing_pairs: number;
  need_events: number;
  need_pairs: number;
}
export interface Interval {
  events: number;
  gain: number | null;
  lower: number | null;
  upper: number | null;
}
export interface PersonalReport {
  fixed: Metrics;
  current: Metrics;
  personal: Metrics;
  paired: Interval;
  vs_fixed: Interval;
  vs_technical?:Interval|null;
  coverage: Interval;
  coverage_vs_fixed: Interval;
  missing_groups: number;
  missing_events: number;
  missing_compressed_groups: number;
  missing_compressed_events: number;
  eligible: boolean;
  reasons: string[];
}
export interface PersonalRun {
  current: boolean;
  model_key: string;
  report_digest: string;
  branch: Branch;
  baseline: string;
  stats: TrainingStats;
  lambda: number;
  dev_error: number;
  dev_missing: number;
  dev: PersonalReport;
  test: PersonalReport | null;
  eligible: boolean;
  update_available: boolean;
  reason: string | null;
}
export interface PersonalStatus {
  seq: number;
  paused: boolean;
  source: Source;
  training: TrainingStats;
  dev_groups: number;
  test_groups: number;
  test_events: number;
  compressed_groups: number;
  compressed_events: number;
  active: PersonalRun | null;
  candidate: PersonalRun | null;
}
export const sources: Record<Source, string> = {
  fixed: "固定规则", other_s03: "旧版非 CPU 排序", s03: "旧版偏好", technical: "技术修正", semantic: "技术与语义",
};

export function percent(value: number | null) {
  return value == null ? "—" : (value * 100).toFixed(1) + "%";
}

export function gap(events: number, groups: number, unit = "组") {
  return (events > 0 || groups > 0)
    ? "还差 " + [events > 0 ? events + " 个独立事件" : "", groups > 0 ? groups + " " + unit : ""]
      .filter(Boolean).join("、")
    : "数量已满足";
}
