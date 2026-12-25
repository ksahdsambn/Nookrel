/**
 * Shared strict TypeScript types for Structured Data Tables T068–T074.
 * Matches Rust DTOs in `table_views`.
 */

import type { MessageParams } from "../i18n/index";

export type Translator = (id: string, params?: MessageParams) => string;

export interface FieldDef {
  field_uid: string;
  name: string;
  field_type: string;
  description: string;
  position: number;
  is_primary: boolean;
  is_required: boolean;
  is_unique: boolean;
  is_indexed: boolean;
  is_readonly?: boolean;
  default_value?: unknown;
  config?: Record<string, unknown>;
}

export interface ComputedCellMeta {
  status: "fresh" | "stale" | "error" | "redacted";
  recalc_seq: number;
  error_code?: string;
  error_message?: string;
  last_valid_value?: unknown;
  last_valid_at_ms?: number | null;
}

export interface RecordItem {
  record_uid: string;
  table_uid: string;
  version: number;
  position: number;
  values: Record<string, unknown>;
  computed_meta?: Record<string, ComputedCellMeta>;
  created_by_uid?: string;
  updated_by_uid?: string;
  created_at_ms?: number;
  updated_at_ms?: number;
}

export interface LeaseSnapshot {
  resource_key: string;
  holder_uid: string;
  holder_kind: string;
  expires_at_ms: number;
}

export interface TableLeasesView {
  table_uid: string;
  schema_version: number;
  schema_lease: LeaseSnapshot | null;
  record_leases: LeaseSnapshot[];
}

export type GridFieldDef = FieldDef;
export type GridRecordItem = RecordItem;
export type GridLeaseSnapshot = LeaseSnapshot;

// --- T068 Record Detail & Task Linkage ---

export interface RecordAttachmentItem {
  attachment_uid: string;
  file_uid: string;
  field_uid?: string | null;
  name: string;
  detected_mime: string;
  size_bytes: number;
  current_version?: number;
  created_by_uid: string;
  created_at_ms: number;
}

export interface RecordCommentItem {
  comment_uid: string;
  record_uid: string;
  parent_comment_uid?: string | null;
  body: string;
  author_uid: string;
  author_kind?: string;
  edited_at_ms?: number | null;
  created_at_ms: number;
  updated_at_ms?: number;
}

export interface RecordHistoryEntry {
  history_uid: string;
  record_uid: string;
  version: number;
  action: string;
  changed_fields: string[];
  before_values?: Record<string, unknown>;
  after_values?: Record<string, unknown>;
  batch_job_uid?: string | null;
  actor_uid: string;
  actor_kind?: string;
  created_at_ms: number;
}

export interface LinkedTaskSummary {
  link_uid: string;
  task_uid: string;
  title: string;
  status: string;
  priority?: string;
  assignee_uid?: string | null;
  due_date?: string | null;
  is_cancelled?: boolean;
  linked_by_uid?: string;
  linked_at_ms?: number;
}

export interface TaskLinkedRecordDto {
  link_uid: string;
  table_uid: string;
  table_name: string;
  record_uid: string;
  primary_value?: string;
  record_title?: string;
  deep_link?: string;
  linked_by_uid?: string;
  linked_at_ms?: number;
}

export type LinkedRecordSummary = TaskLinkedRecordDto;

export interface RecordDetailPayload {
  project_uid?: string;
  table_uid?: string;
  table_name?: string;
  schema_version?: number;
  deep_link: string;
  record: RecordItem;
  visible_fields: FieldDef[];
  hidden_sensitive_count?: number;
  attachments: RecordAttachmentItem[];
  comments: RecordCommentItem[];
  history: RecordHistoryEntry[];
  linked_tasks: LinkedTaskSummary[];
}

// --- T069 Filter, Sort, Nested Group ---

export type FilterLogic = "and" | "or";

export type RelativeDatePreset =
  | "today"
  | "yesterday"
  | "tomorrow"
  | "past_7_days"
  | "next_7_days"
  | "past_30_days"
  | "next_30_days"
  | "this_week"
  | "this_month";

export type FilterOperator =
  | "eq"
  | "neq"
  | "contains"
  | "not_contains"
  | "in"
  | "not_in"
  | "is_empty"
  | "is_not_empty"
  | "gt"
  | "gte"
  | "lt"
  | "lte"
  | "relative_date"
  | "is_current_user"
  | "is_not_current_user";

export interface FilterCondition {
  field_uid: string;
  operator: FilterOperator;
  value?: unknown;
  values: unknown[];
  relative_date?: RelativeDatePreset | null;
}

export type FilterNode =
  | ({ kind: "condition" } & FilterCondition)
  | ({ kind: "group" } & FilterGroup);

export interface FilterGroup {
  logic: FilterLogic;
  nodes: FilterNode[];
}

export interface SortSpec {
  field_uid: string;
  direction: "asc" | "desc";
  nulls_last: boolean;
}

export interface GroupLevelSpec {
  field_uid: string;
  direction: "asc" | "desc";
}

export interface FieldAggregateSummary {
  field_uid: string;
  non_empty_count: number;
  sum: number | null;
  avg: number | null;
  min: number | null;
  max: number | null;
  currency_sums?: Record<string, number>;
}

export interface RecordGroupBucket {
  field_uid: string;
  group_key: string;
  group_value: unknown;
  count: number;
  aggregates: FieldAggregateSummary[];
  record_uids: string[];
  subgroups: RecordGroupBucket[];
}

export interface RecordQueryResult {
  table_uid: string;
  view_uid?: string | null;
  schema_version: number;
  total_matched: number;
  offset: number;
  limit: number;
  next_cursor: string | null;
  has_more: boolean;
  records: RecordItem[];
  groups: RecordGroupBucket[];
  totals: FieldAggregateSummary[];
}

// --- T070 Frozen Batch Update ---

export interface BatchFieldDiff {
  field_uid: string;
  before: unknown;
  after: unknown;
}

export interface BatchJobItemSummary {
  item_index: number;
  record_uid: string;
  expected_version: number;
  status: "pending" | "succeeded" | "failed" | "skipped";
  diffs: BatchFieldDiff[];
  error_code: string | null;
  error_message: string | null;
  retry_count: number;
  applied_version: number | null;
}

export interface BatchJobDetail {
  job_uid: string;
  table_uid: string;
  schema_version: number;
  scope: "current_page" | "selected" | "all_filtered";
  status: "previewed" | "committed" | "partial_failed" | "failed" | "expired";
  total_count: number;
  succeeded_count: number;
  failed_count: number;
  patch_values?: Record<string, unknown>;
  updates?: Record<string, unknown>;
  created_by_uid: string;
  created_at_ms: number;
  committed_at_ms: number | null;
  expires_at_ms: number;
  items: BatchJobItemSummary[];
}

export type BatchJobPayload = BatchJobDetail;

// --- T071–T074 Views ---

export type TableViewType = "grid" | "kanban" | "calendar" | "gallery" | "form";
export type TableViewScope = "shared" | "personal";

export interface ViewConfig {
  filter?: FilterGroup | null;
  sorts: SortSpec[];
  groups: GroupLevelSpec[];
  hidden_field_uids?: string[];
  field_order?: string[];
  field_widths?: Record<string, number>;
  frozen_columns?: number;
  row_height?: string | null;
  wrap_text?: boolean;
  kanban?: {
    group_by_field_uid: string;
    summary_field_uids: string[];
    hide_empty_columns: boolean;
  } | null;
  calendar?: {
    start_field_uid: string;
    end_field_uid?: string | null;
    title_field_uid?: string | null;
    default_mode: "month" | "week";
  } | null;
  gallery?: {
    cover_field_uid?: string | null;
    title_field_uid?: string | null;
    summary_field_uids: string[];
    cover_fit: "cover" | "contain";
  } | null;
  form?: {
    title?: string | null;
    description?: string | null;
    fields: Array<{
      field_uid: string;
      visible: boolean;
      required_override?: boolean | null;
      help_text?: string | null;
      default_override?: unknown;
    }>;
    submit_receipt_message?: string | null;
  } | null;
}

export interface TableViewItem {
  view_uid: string;
  table_uid: string;
  name: string;
  view_type: TableViewType;
  scope: TableViewScope;
  owner_uid: string;
  config: ViewConfig;
  position: number;
  is_default: boolean;
  is_favorite: boolean;
  allow_editor_update: boolean;
  can_edit: boolean;
  created_by_uid: string;
  updated_by_uid: string;
  created_at_ms: number;
  updated_at_ms: number;
}

export type TableViewSummary = TableViewItem;

export interface KanbanCard {
  record_uid: string;
  version: number;
  position: number;
  title: string;
  column_key: string;
  values: Record<string, unknown>;
}

export interface KanbanColumn {
  key: string;
  label: string;
  color: string | null;
  count: number;
  cards: KanbanCard[];
}

export interface KanbanBoardPayload {
  table_uid: string;
  view_uid: string | null;
  schema_version: number;
  group_by_field_uid: string;
  can_drag: boolean;
  columns: KanbanColumn[];
}

export interface CalendarEventItem {
  record_uid: string;
  version: number;
  title: string;
  start_date: string;
  end_date: string;
  is_range: boolean;
  values: Record<string, unknown>;
}

export interface CalendarUnscheduledItem {
  record_uid: string;
  version: number;
  title: string;
  values: Record<string, unknown>;
}

export interface CalendarViewPayload {
  table_uid: string;
  view_uid: string | null;
  schema_version: number;
  start_field_uid: string;
  end_field_uid: string | null;
  mode: "month" | "week";
  range_start: string;
  range_end: string;
  can_reschedule: boolean;
  events: CalendarEventItem[];
  unscheduled_records: CalendarUnscheduledItem[];
}

export interface GalleryCard {
  record_uid: string;
  version: number;
  title: string;
  cover_file_uid: string | null;
  cover_url: string | null;
  cover_name: string | null;
  summary: Array<[string, unknown]>;
  values: Record<string, unknown>;
}

export interface GalleryViewPayload {
  table_uid: string;
  view_uid: string | null;
  schema_version: number;
  cover_field_uid: string | null;
  title_field_uid: string;
  summary_field_uids: string[];
  total_matched: number;
  has_more: boolean;
  next_cursor: string | null;
  cards: GalleryCard[];
}

export interface FormFieldDescriptor {
  field_uid: string;
  name: string;
  field_type: string;
  description?: string;
  help_text?: string | null;
  is_required: boolean;
  default_value?: unknown;
  config?: Record<string, unknown>;
}

export interface FormViewSchemaPayload {
  table_uid: string;
  view_uid: string;
  view_name?: string;
  title: string;
  description?: string | null;
  submit_receipt_message?: string | null;
  schema_version?: number;
  can_submit: boolean;
  fields: FormFieldDescriptor[];
}

export interface FormSubmissionReceipt {
  submission_uid: string;
  receipt_code: string;
  table_uid: string;
  view_uid: string;
  record_uid: string;
  deep_link: string;
  deduplicated: boolean;
  submitted_by_uid: string;
  created_at_ms: number;
}

// --- T075 Cross-Table Relations ---

export type RelationCardinality =
  | "one_to_one"
  | "one_to_many"
  | "many_to_one"
  | "many_to_many";

export interface RelationDefDto {
  relation_field_uid?: string;
  source_table_uid?: string;
  target_table_uid: string;
  cardinality: RelationCardinality;
  is_bidirectional: boolean;
  reverse_field_uid?: string | null;
  inverse_field_uid?: string | null;
}

export interface CreateRelationResponse {
  relation: RelationDefDto;
  source_field_uid: string;
  reverse_field_uid: string | null;
}

export interface RelationLinkItemDto {
  target_record_uid: string;
  target_table_uid: string;
  display_label: string | null;
  stale: boolean;
  position: number;
}

// --- T076 Lookup & Rollup Derived Fields ---

export type DerivedFieldKind = "lookup" | "rollup";

export type RollupOp = "count" | "count_unique" | "sum" | "avg" | "min" | "max";

export interface LookupFieldConfig {
  relation_field_uid: string;
  target_field_uid: string;
}

export interface RollupFieldConfig {
  relation_field_uid: string;
  target_field_uid: string;
  op: RollupOp;
}

export interface DerivedErrorValue {
  __error: true;
  code: string;
  message?: string;
}

// --- T077 Formula Engine & Editor ---

export interface FormulaFunctionDoc {
  name: string;
  category: string;
  signature: string;
  min_args: number;
  max_args: number | null;
  summary_zh: string;
  summary_en: string;
  example: string;
}

export interface FormulaDependency {
  field_uid: string;
  table_uid?: string;
  field_name?: string;
}

export interface FormulaErrorInfo {
  code: string;
  line: number;
  col: number;
  message_zh: string;
  message_en: string;
}

export interface FormulaValidationResponse {
  valid: boolean;
  canonical_expression?: string;
  display_expression?: string;
  inferred_type?: string;
  dependencies?: FormulaDependency[];
  error?: FormulaErrorInfo | null;
  cycle_path?: string[] | null;
  cycle_path_display?: string | null;
  preview?: unknown;
}

export interface FormulaDefinition {
  field_uid: string;
  canonical_expression: string;
  display_expression: string;
  return_type?: string;
  dependencies?: FormulaDependency[];
  updated_at_ms?: number;
}
