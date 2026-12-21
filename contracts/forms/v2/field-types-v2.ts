// Generated from apps/api/src/forms/types via `cargo run -p api --bin export_field_contracts -- --write`.
// Do not edit by hand.

export const FIELD_CONTRACT_VERSION = 2 as const;
export const FIELD_DESCRIPTOR_DIGEST = '3345fef6cde46687a060fd30e60692875100f40346352ecf83ee1d9c04b58ab0' as const;

export const LEGACY_FIELD_TYPE_NAMES = [
  'text',
  'textarea',
  'rich_text',
  'phone',
  'email',
  'address',
  'payment',
  'scan',
  'signature',
  'autonumber',
  'ai_summary',
  'number',
  'integer',
  'amount',
  'rating',
  'progress',
  'date',
  'datetime',
  'single_select',
  'multi_select',
  'boolean',
  'member',
  'location',
  'attachment',
  'image',
  'relation',
  'child_table',
  'formula',
  'lookup',
  'computed',
  'owner',
  'secret',
] as const;

export const V2_EXTENDED_FIELD_TYPE_NAMES = [
  'quantity',
  'date_range',
  'datetime_range',
  'duration',
  'coded_value',
  'numeric_range',
  'percentage',
  'multi_currency',
  'tree_select',
  'resource',
  'geometry',
  'external_reference',
] as const;

export const ALL_FIELD_TYPE_NAMES = [
  'text',
  'textarea',
  'rich_text',
  'phone',
  'email',
  'address',
  'payment',
  'scan',
  'signature',
  'autonumber',
  'ai_summary',
  'number',
  'integer',
  'amount',
  'rating',
  'progress',
  'date',
  'datetime',
  'single_select',
  'multi_select',
  'boolean',
  'member',
  'location',
  'attachment',
  'image',
  'relation',
  'child_table',
  'formula',
  'lookup',
  'computed',
  'owner',
  'secret',
  'quantity',
  'date_range',
  'datetime_range',
  'duration',
  'coded_value',
  'numeric_range',
  'percentage',
  'multi_currency',
  'tree_select',
  'resource',
  'geometry',
  'external_reference',
] as const;

export type LegacyFieldTypeName =
  | 'text'
  | 'textarea'
  | 'rich_text'
  | 'phone'
  | 'email'
  | 'address'
  | 'payment'
  | 'scan'
  | 'signature'
  | 'autonumber'
  | 'ai_summary'
  | 'number'
  | 'integer'
  | 'amount'
  | 'rating'
  | 'progress'
  | 'date'
  | 'datetime'
  | 'single_select'
  | 'multi_select'
  | 'boolean'
  | 'member'
  | 'location'
  | 'attachment'
  | 'image'
  | 'relation'
  | 'child_table'
  | 'formula'
  | 'lookup'
  | 'computed'
  | 'owner'
  | 'secret';

export type V2ExtendedFieldTypeName =
  | 'quantity'
  | 'date_range'
  | 'datetime_range'
  | 'duration'
  | 'coded_value'
  | 'numeric_range'
  | 'percentage'
  | 'multi_currency'
  | 'tree_select'
  | 'resource'
  | 'geometry'
  | 'external_reference';

export type FieldTypeName =
  | 'text'
  | 'textarea'
  | 'rich_text'
  | 'phone'
  | 'email'
  | 'address'
  | 'payment'
  | 'scan'
  | 'signature'
  | 'autonumber'
  | 'ai_summary'
  | 'number'
  | 'integer'
  | 'amount'
  | 'rating'
  | 'progress'
  | 'date'
  | 'datetime'
  | 'single_select'
  | 'multi_select'
  | 'boolean'
  | 'member'
  | 'location'
  | 'attachment'
  | 'image'
  | 'relation'
  | 'child_table'
  | 'formula'
  | 'lookup'
  | 'computed'
  | 'owner'
  | 'secret'
  | 'quantity'
  | 'date_range'
  | 'datetime_range'
  | 'duration'
  | 'coded_value'
  | 'numeric_range'
  | 'percentage'
  | 'multi_currency'
  | 'tree_select'
  | 'resource'
  | 'geometry'
  | 'external_reference';

export type OutletName =
  | 'record_read'
  | 'list'
  | 'filter'
  | 'sort'
  | 'group'
  | 'formula'
  | 'condition_source'
  | 'title_template'
  | 'default_value'
  | 'export'
  | 'import'
  | 'event_payload'
  | 'plugin_input'
  | 'flow_conversion'
  | 'flow_summary'
  | 'site_read'
  | 'site_submit'
  | 'log';

export type OutletRule = 'value' | 'marker' | 'omit' | 'reject';

export interface FieldTypeCapability {
readonly value_version: number;
readonly widget: string;
readonly unique_mode: string;
readonly query_ops: readonly string[];
readonly sort_keys: readonly string[];
readonly group_keys: readonly string[];
readonly aggregate_ops: readonly string[];
readonly requires: readonly string[];
readonly outlets: Readonly<Record<OutletName, OutletRule>>;
}

export const FIELD_TYPE_CAPABILITIES: Readonly<Record<FieldTypeName, FieldTypeCapability>> = {
  'text': { value_version: 1, widget: 'text', unique_mode: 'scalar', query_ops: ["eq","neq","contains","is_empty","not_empty"], sort_keys: ["value"], group_keys: ["value"], aggregate_ops: ["count"], requires: [], outlets: { record_read: "value", list: "value", filter: "value", sort: "value", group: "value", formula: "value", condition_source: "value", title_template: "value", default_value: "value", export: "value", import: "value", event_payload: "value", plugin_input: "value", flow_conversion: "value", flow_summary: "value", site_read: "value", site_submit: "value", log: "value" } },
  'textarea': { value_version: 1, widget: 'textarea', unique_mode: 'scalar', query_ops: ["eq","neq","contains","is_empty","not_empty"], sort_keys: ["value"], group_keys: ["value"], aggregate_ops: ["count"], requires: [], outlets: { record_read: "value", list: "value", filter: "value", sort: "value", group: "value", formula: "value", condition_source: "value", title_template: "value", default_value: "value", export: "value", import: "value", event_payload: "value", plugin_input: "value", flow_conversion: "value", flow_summary: "value", site_read: "value", site_submit: "value", log: "value" } },
  'rich_text': { value_version: 1, widget: 'rich_text', unique_mode: 'scalar', query_ops: ["eq","neq","contains","is_empty","not_empty"], sort_keys: ["value"], group_keys: ["value"], aggregate_ops: ["count"], requires: [], outlets: { record_read: "value", list: "value", filter: "value", sort: "value", group: "value", formula: "value", condition_source: "value", title_template: "value", default_value: "value", export: "value", import: "value", event_payload: "value", plugin_input: "value", flow_conversion: "value", flow_summary: "value", site_read: "value", site_submit: "value", log: "value" } },
  'phone': { value_version: 1, widget: 'phone', unique_mode: 'scalar', query_ops: ["eq","neq","contains","is_empty","not_empty"], sort_keys: ["value"], group_keys: ["value"], aggregate_ops: ["count"], requires: [], outlets: { record_read: "value", list: "value", filter: "value", sort: "value", group: "value", formula: "value", condition_source: "value", title_template: "value", default_value: "value", export: "value", import: "value", event_payload: "value", plugin_input: "value", flow_conversion: "value", flow_summary: "value", site_read: "value", site_submit: "value", log: "value" } },
  'email': { value_version: 1, widget: 'email', unique_mode: 'scalar', query_ops: ["eq","neq","contains","is_empty","not_empty"], sort_keys: ["value"], group_keys: ["value"], aggregate_ops: ["count"], requires: [], outlets: { record_read: "value", list: "value", filter: "value", sort: "value", group: "value", formula: "value", condition_source: "value", title_template: "value", default_value: "value", export: "value", import: "value", event_payload: "value", plugin_input: "value", flow_conversion: "value", flow_summary: "value", site_read: "value", site_submit: "value", log: "value" } },
  'address': { value_version: 1, widget: 'address', unique_mode: 'scalar', query_ops: ["eq","neq","contains","is_empty","not_empty"], sort_keys: ["value"], group_keys: ["value"], aggregate_ops: ["count"], requires: [], outlets: { record_read: "value", list: "value", filter: "value", sort: "value", group: "value", formula: "value", condition_source: "value", title_template: "value", default_value: "value", export: "value", import: "value", event_payload: "value", plugin_input: "value", flow_conversion: "value", flow_summary: "value", site_read: "value", site_submit: "value", log: "value" } },
  'payment': { value_version: 1, widget: 'payment', unique_mode: 'unsupported', query_ops: [], sort_keys: [], group_keys: [], aggregate_ops: [], requires: [], outlets: { record_read: "value", list: "value", filter: "reject", sort: "reject", group: "reject", formula: "value", condition_source: "value", title_template: "value", default_value: "reject", export: "value", import: "reject", event_payload: "value", plugin_input: "value", flow_conversion: "value", flow_summary: "value", site_read: "value", site_submit: "reject", log: "value" } },
  'scan': { value_version: 1, widget: 'scan', unique_mode: 'scalar', query_ops: ["eq","neq","contains","is_empty","not_empty"], sort_keys: ["value"], group_keys: ["value"], aggregate_ops: ["count"], requires: [], outlets: { record_read: "value", list: "value", filter: "value", sort: "value", group: "value", formula: "value", condition_source: "value", title_template: "value", default_value: "value", export: "value", import: "value", event_payload: "value", plugin_input: "value", flow_conversion: "value", flow_summary: "value", site_read: "value", site_submit: "value", log: "value" } },
  'signature': { value_version: 1, widget: 'signature', unique_mode: 'unsupported', query_ops: [], sort_keys: [], group_keys: [], aggregate_ops: [], requires: [], outlets: { record_read: "value", list: "value", filter: "reject", sort: "reject", group: "reject", formula: "value", condition_source: "reject", title_template: "reject", default_value: "value", export: "value", import: "value", event_payload: "value", plugin_input: "value", flow_conversion: "value", flow_summary: "value", site_read: "reject", site_submit: "reject", log: "value" } },
  'autonumber': { value_version: 1, widget: 'autonumber', unique_mode: 'scalar', query_ops: ["eq","neq","contains","is_empty","not_empty"], sort_keys: ["value"], group_keys: ["value"], aggregate_ops: ["count"], requires: [], outlets: { record_read: "value", list: "value", filter: "value", sort: "value", group: "value", formula: "value", condition_source: "value", title_template: "value", default_value: "value", export: "value", import: "value", event_payload: "value", plugin_input: "value", flow_conversion: "value", flow_summary: "value", site_read: "value", site_submit: "value", log: "value" } },
  'ai_summary': { value_version: 1, widget: 'ai_summary', unique_mode: 'scalar', query_ops: ["eq","neq","contains","is_empty","not_empty"], sort_keys: ["value"], group_keys: ["value"], aggregate_ops: ["count"], requires: [], outlets: { record_read: "value", list: "value", filter: "value", sort: "value", group: "value", formula: "value", condition_source: "value", title_template: "value", default_value: "value", export: "value", import: "value", event_payload: "value", plugin_input: "value", flow_conversion: "value", flow_summary: "value", site_read: "value", site_submit: "value", log: "value" } },
  'number': { value_version: 1, widget: 'number', unique_mode: 'scalar', query_ops: ["eq","neq","lt","lte","gt","gte","is_empty","not_empty"], sort_keys: ["value"], group_keys: ["value"], aggregate_ops: ["sum","avg","min","max","count"], requires: [], outlets: { record_read: "value", list: "value", filter: "value", sort: "value", group: "value", formula: "value", condition_source: "value", title_template: "value", default_value: "value", export: "value", import: "value", event_payload: "value", plugin_input: "value", flow_conversion: "value", flow_summary: "value", site_read: "value", site_submit: "value", log: "value" } },
  'integer': { value_version: 1, widget: 'integer', unique_mode: 'scalar', query_ops: ["eq","neq","lt","lte","gt","gte","is_empty","not_empty"], sort_keys: ["value"], group_keys: ["value"], aggregate_ops: ["sum","avg","min","max","count"], requires: [], outlets: { record_read: "value", list: "value", filter: "value", sort: "value", group: "value", formula: "value", condition_source: "value", title_template: "value", default_value: "value", export: "value", import: "value", event_payload: "value", plugin_input: "value", flow_conversion: "value", flow_summary: "value", site_read: "value", site_submit: "value", log: "value" } },
  'amount': { value_version: 1, widget: 'amount', unique_mode: 'scalar', query_ops: ["eq","neq","lt","lte","gt","gte","is_empty","not_empty"], sort_keys: ["value"], group_keys: ["value"], aggregate_ops: ["sum","avg","min","max","count"], requires: [], outlets: { record_read: "value", list: "value", filter: "value", sort: "value", group: "value", formula: "value", condition_source: "value", title_template: "value", default_value: "value", export: "value", import: "value", event_payload: "value", plugin_input: "value", flow_conversion: "value", flow_summary: "value", site_read: "value", site_submit: "value", log: "value" } },
  'rating': { value_version: 1, widget: 'rating', unique_mode: 'scalar', query_ops: ["eq","neq","lt","lte","gt","gte","is_empty","not_empty"], sort_keys: ["value"], group_keys: ["value"], aggregate_ops: ["sum","avg","min","max","count"], requires: [], outlets: { record_read: "value", list: "value", filter: "value", sort: "value", group: "value", formula: "value", condition_source: "value", title_template: "value", default_value: "value", export: "value", import: "value", event_payload: "value", plugin_input: "value", flow_conversion: "value", flow_summary: "value", site_read: "value", site_submit: "value", log: "value" } },
  'progress': { value_version: 1, widget: 'progress', unique_mode: 'scalar', query_ops: ["eq","neq","lt","lte","gt","gte","is_empty","not_empty"], sort_keys: ["value"], group_keys: ["value"], aggregate_ops: ["sum","avg","min","max","count"], requires: [], outlets: { record_read: "value", list: "value", filter: "value", sort: "value", group: "value", formula: "value", condition_source: "value", title_template: "value", default_value: "value", export: "value", import: "value", event_payload: "value", plugin_input: "value", flow_conversion: "value", flow_summary: "value", site_read: "value", site_submit: "value", log: "value" } },
  'date': { value_version: 1, widget: 'date', unique_mode: 'scalar', query_ops: ["eq","neq","lt","lte","gt","gte","is_empty","not_empty"], sort_keys: ["value"], group_keys: ["value"], aggregate_ops: ["min","max","count"], requires: [], outlets: { record_read: "value", list: "value", filter: "value", sort: "value", group: "value", formula: "value", condition_source: "value", title_template: "value", default_value: "value", export: "value", import: "value", event_payload: "value", plugin_input: "value", flow_conversion: "value", flow_summary: "value", site_read: "value", site_submit: "value", log: "value" } },
  'datetime': { value_version: 1, widget: 'datetime', unique_mode: 'scalar', query_ops: ["eq","neq","lt","lte","gt","gte","is_empty","not_empty"], sort_keys: ["value"], group_keys: ["value"], aggregate_ops: ["min","max","count"], requires: [], outlets: { record_read: "value", list: "value", filter: "value", sort: "value", group: "value", formula: "value", condition_source: "value", title_template: "value", default_value: "value", export: "value", import: "value", event_payload: "value", plugin_input: "value", flow_conversion: "value", flow_summary: "value", site_read: "value", site_submit: "value", log: "value" } },
  'single_select': { value_version: 1, widget: 'single_select', unique_mode: 'scalar', query_ops: ["eq","neq","contains","is_empty","not_empty"], sort_keys: ["value"], group_keys: ["value"], aggregate_ops: ["count"], requires: [], outlets: { record_read: "value", list: "value", filter: "value", sort: "value", group: "value", formula: "value", condition_source: "value", title_template: "value", default_value: "value", export: "value", import: "value", event_payload: "value", plugin_input: "value", flow_conversion: "value", flow_summary: "value", site_read: "value", site_submit: "value", log: "value" } },
  'multi_select': { value_version: 1, widget: 'multi_select', unique_mode: 'scalar', query_ops: ["eq","neq","contains","is_empty","not_empty"], sort_keys: ["value"], group_keys: ["value"], aggregate_ops: ["count"], requires: [], outlets: { record_read: "value", list: "value", filter: "value", sort: "value", group: "value", formula: "value", condition_source: "value", title_template: "value", default_value: "value", export: "value", import: "value", event_payload: "value", plugin_input: "value", flow_conversion: "value", flow_summary: "value", site_read: "value", site_submit: "value", log: "value" } },
  'boolean': { value_version: 1, widget: 'boolean', unique_mode: 'unsupported', query_ops: ["eq","is_empty","not_empty"], sort_keys: ["value"], group_keys: ["value"], aggregate_ops: ["count"], requires: [], outlets: { record_read: "value", list: "value", filter: "value", sort: "value", group: "value", formula: "value", condition_source: "value", title_template: "value", default_value: "value", export: "value", import: "value", event_payload: "value", plugin_input: "value", flow_conversion: "value", flow_summary: "value", site_read: "value", site_submit: "value", log: "value" } },
  'member': { value_version: 1, widget: 'member', unique_mode: 'scalar', query_ops: ["eq","neq","contains","is_empty","not_empty"], sort_keys: ["value"], group_keys: ["value"], aggregate_ops: ["count"], requires: [], outlets: { record_read: "value", list: "value", filter: "value", sort: "value", group: "value", formula: "value", condition_source: "value", title_template: "value", default_value: "value", export: "value", import: "value", event_payload: "value", plugin_input: "value", flow_conversion: "value", flow_summary: "value", site_read: "reject", site_submit: "reject", log: "value" } },
  'location': { value_version: 1, widget: 'location', unique_mode: 'unsupported', query_ops: [], sort_keys: [], group_keys: [], aggregate_ops: [], requires: [], outlets: { record_read: "value", list: "value", filter: "reject", sort: "reject", group: "reject", formula: "value", condition_source: "reject", title_template: "reject", default_value: "value", export: "value", import: "value", event_payload: "value", plugin_input: "value", flow_conversion: "value", flow_summary: "value", site_read: "reject", site_submit: "reject", log: "value" } },
  'attachment': { value_version: 1, widget: 'attachment', unique_mode: 'unsupported', query_ops: [], sort_keys: [], group_keys: [], aggregate_ops: [], requires: [], outlets: { record_read: "value", list: "value", filter: "reject", sort: "reject", group: "reject", formula: "value", condition_source: "reject", title_template: "reject", default_value: "value", export: "value", import: "value", event_payload: "value", plugin_input: "value", flow_conversion: "value", flow_summary: "value", site_read: "reject", site_submit: "reject", log: "value" } },
  'image': { value_version: 1, widget: 'image', unique_mode: 'unsupported', query_ops: [], sort_keys: [], group_keys: [], aggregate_ops: [], requires: [], outlets: { record_read: "value", list: "value", filter: "reject", sort: "reject", group: "reject", formula: "value", condition_source: "reject", title_template: "reject", default_value: "value", export: "value", import: "value", event_payload: "value", plugin_input: "value", flow_conversion: "value", flow_summary: "value", site_read: "value", site_submit: "reject", log: "value" } },
  'relation': { value_version: 1, widget: 'relation', unique_mode: 'scalar', query_ops: ["eq","neq","contains","is_empty","not_empty"], sort_keys: ["value"], group_keys: ["value"], aggregate_ops: ["count"], requires: [], outlets: { record_read: "value", list: "value", filter: "value", sort: "reject", group: "reject", formula: "value", condition_source: "reject", title_template: "reject", default_value: "value", export: "value", import: "value", event_payload: "value", plugin_input: "value", flow_conversion: "value", flow_summary: "value", site_read: "value", site_submit: "value", log: "value" } },
  'child_table': { value_version: 1, widget: 'child_table', unique_mode: 'unsupported', query_ops: [], sort_keys: [], group_keys: [], aggregate_ops: [], requires: [], outlets: { record_read: "value", list: "value", filter: "reject", sort: "reject", group: "reject", formula: "value", condition_source: "reject", title_template: "reject", default_value: "value", export: "value", import: "value", event_payload: "value", plugin_input: "value", flow_conversion: "value", flow_summary: "value", site_read: "reject", site_submit: "reject", log: "value" } },
  'formula': { value_version: 1, widget: 'formula', unique_mode: 'scalar', query_ops: ["eq","neq","contains","is_empty","not_empty"], sort_keys: ["value"], group_keys: ["value"], aggregate_ops: ["count"], requires: [], outlets: { record_read: "value", list: "value", filter: "value", sort: "value", group: "value", formula: "value", condition_source: "value", title_template: "value", default_value: "value", export: "value", import: "value", event_payload: "value", plugin_input: "value", flow_conversion: "value", flow_summary: "value", site_read: "value", site_submit: "value", log: "value" } },
  'lookup': { value_version: 1, widget: 'lookup', unique_mode: 'scalar', query_ops: ["eq","neq","contains","is_empty","not_empty"], sort_keys: ["value"], group_keys: ["value"], aggregate_ops: ["count"], requires: [], outlets: { record_read: "value", list: "value", filter: "reject", sort: "reject", group: "reject", formula: "value", condition_source: "value", title_template: "value", default_value: "reject", export: "value", import: "reject", event_payload: "value", plugin_input: "value", flow_conversion: "value", flow_summary: "value", site_read: "value", site_submit: "reject", log: "value" } },
  'computed': { value_version: 1, widget: 'computed', unique_mode: 'scalar', query_ops: ["eq","neq","contains","is_empty","not_empty"], sort_keys: ["value"], group_keys: ["value"], aggregate_ops: ["count"], requires: [], outlets: { record_read: "value", list: "value", filter: "reject", sort: "reject", group: "reject", formula: "value", condition_source: "value", title_template: "value", default_value: "reject", export: "value", import: "reject", event_payload: "value", plugin_input: "value", flow_conversion: "value", flow_summary: "value", site_read: "value", site_submit: "reject", log: "value" } },
  'owner': { value_version: 1, widget: 'owner', unique_mode: 'scalar', query_ops: ["eq","neq","contains","is_empty","not_empty"], sort_keys: ["value"], group_keys: ["value"], aggregate_ops: ["count"], requires: [], outlets: { record_read: "value", list: "value", filter: "reject", sort: "reject", group: "reject", formula: "value", condition_source: "value", title_template: "value", default_value: "reject", export: "value", import: "reject", event_payload: "value", plugin_input: "value", flow_conversion: "value", flow_summary: "value", site_read: "value", site_submit: "reject", log: "value" } },
  'secret': { value_version: 1, widget: 'secret', unique_mode: 'unsupported', query_ops: [], sort_keys: [], group_keys: [], aggregate_ops: [], requires: [], outlets: { record_read: "marker", list: "marker", filter: "reject", sort: "reject", group: "reject", formula: "reject", condition_source: "reject", title_template: "reject", default_value: "reject", export: "omit", import: "reject", event_payload: "marker", plugin_input: "reject", flow_conversion: "reject", flow_summary: "omit", site_read: "reject", site_submit: "reject", log: "omit" } },
  'quantity': { value_version: 1, widget: 'quantity_input', unique_mode: 'unsupported', query_ops: ["eq","lt","lte","gt","gte","between","is_empty","not_empty"], sort_keys: ["base_decimal"], group_keys: ["unit","base_unit"], aggregate_ops: ["sum","avg","min","max","count"], requires: ["unit_set"], outlets: { record_read: "value", list: "value", filter: "value", sort: "value", group: "value", formula: "value", condition_source: "value", title_template: "value", default_value: "value", export: "value", import: "value", event_payload: "omit", plugin_input: "value", flow_conversion: "value", flow_summary: "value", site_read: "reject", site_submit: "reject", log: "omit" } },
  'date_range': { value_version: 1, widget: 'date_range_picker', unique_mode: 'unsupported', query_ops: ["eq","overlaps","contains","within","adjacent","is_empty","not_empty"], sort_keys: ["start","end","days"], group_keys: ["start"], aggregate_ops: ["min_start","max_end","sum_days","count"], requires: [], outlets: { record_read: "value", list: "value", filter: "value", sort: "value", group: "value", formula: "value", condition_source: "value", title_template: "value", default_value: "value", export: "value", import: "value", event_payload: "omit", plugin_input: "value", flow_conversion: "value", flow_summary: "value", site_read: "reject", site_submit: "reject", log: "omit" } },
  'datetime_range': { value_version: 1, widget: 'datetime_range_picker', unique_mode: 'unsupported', query_ops: ["eq","overlaps","contains","within","adjacent","is_empty","not_empty"], sort_keys: ["start_utc","end_utc","elapsed_ms"], group_keys: ["zone"], aggregate_ops: ["min_start_utc","max_end_utc","sum_elapsed_ms","count"], requires: ["tzdb"], outlets: { record_read: "value", list: "value", filter: "value", sort: "value", group: "value", formula: "value", condition_source: "value", title_template: "value", default_value: "value", export: "value", import: "value", event_payload: "omit", plugin_input: "value", flow_conversion: "value", flow_summary: "value", site_read: "reject", site_submit: "reject", log: "omit" } },
  'duration': { value_version: 1, widget: 'duration_input', unique_mode: 'unsupported', query_ops: ["eq","lt","lte","gt","gte","between","is_empty","not_empty"], sort_keys: ["ms"], group_keys: [], aggregate_ops: ["sum","avg","min","max","count"], requires: [], outlets: { record_read: "value", list: "value", filter: "value", sort: "value", group: "value", formula: "value", condition_source: "value", title_template: "value", default_value: "value", export: "value", import: "value", event_payload: "omit", plugin_input: "value", flow_conversion: "value", flow_summary: "value", site_read: "reject", site_submit: "reject", log: "omit" } },
  'coded_value': { value_version: 1, widget: 'coded_select', unique_mode: 'identity_triple', query_ops: ["eq","in","system_is","is_empty","not_empty"], sort_keys: ["identity"], group_keys: ["system","version","code"], aggregate_ops: ["count"], requires: ["dictionary"], outlets: { record_read: "value", list: "value", filter: "value", sort: "value", group: "value", formula: "value", condition_source: "value", title_template: "reject", default_value: "value", export: "value", import: "value", event_payload: "omit", plugin_input: "value", flow_conversion: "value", flow_summary: "value", site_read: "reject", site_submit: "reject", log: "omit" } },
  'numeric_range': { value_version: 1, widget: 'numeric_range_input', unique_mode: 'unsupported', query_ops: ["eq","contains","overlaps","within","is_empty","not_empty"], sort_keys: ["base_lower","base_upper"], group_keys: ["unit"], aggregate_ops: ["min_lower","max_upper","unbounded_count","count"], requires: ["unit_set"], outlets: { record_read: "value", list: "value", filter: "value", sort: "value", group: "value", formula: "value", condition_source: "value", title_template: "value", default_value: "value", export: "value", import: "value", event_payload: "omit", plugin_input: "value", flow_conversion: "value", flow_summary: "value", site_read: "reject", site_submit: "reject", log: "omit" } },
  'percentage': { value_version: 1, widget: 'percentage_input', unique_mode: 'unsupported', query_ops: ["eq","lt","lte","gt","gte","between","is_empty","not_empty"], sort_keys: ["ratio"], group_keys: [], aggregate_ops: ["min","max","avg","weighted_avg","count"], requires: [], outlets: { record_read: "value", list: "value", filter: "value", sort: "value", group: "value", formula: "value", condition_source: "value", title_template: "value", default_value: "value", export: "value", import: "value", event_payload: "omit", plugin_input: "value", flow_conversion: "value", flow_summary: "value", site_read: "reject", site_submit: "reject", log: "omit" } },
  'multi_currency': { value_version: 1, widget: 'multi_currency_input', unique_mode: 'unsupported', query_ops: ["currency_is","eq","lt","lte","gt","gte","is_empty","not_empty"], sort_keys: ["base_decimal","decimal"], group_keys: ["currency","base_currency"], aggregate_ops: ["sum_by_currency","sum_base","min_base","max_base","count"], requires: ["fx_quotes"], outlets: { record_read: "value", list: "value", filter: "value", sort: "value", group: "value", formula: "value", condition_source: "value", title_template: "value", default_value: "value", export: "value", import: "value", event_payload: "omit", plugin_input: "value", flow_conversion: "value", flow_summary: "value", site_read: "reject", site_submit: "reject", log: "omit" } },
  'tree_select': { value_version: 1, widget: 'tree_picker', unique_mode: 'unsupported', query_ops: ["has_any","has_all","descendant_of","is_empty","not_empty"], sort_keys: ["path_single_only"], group_keys: ["node_id"], aggregate_ops: ["distinct_record_count"], requires: ["tree_dataset"], outlets: { record_read: "value", list: "value", filter: "value", sort: "value", group: "value", formula: "value", condition_source: "value", title_template: "value", default_value: "value", export: "value", import: "value", event_payload: "omit", plugin_input: "value", flow_conversion: "value", flow_summary: "value", site_read: "reject", site_submit: "reject", log: "omit" } },
  'resource': { value_version: 1, widget: 'resource_picker', unique_mode: 'pool_resource_id', query_ops: ["eq","in","pool_is","is_empty","not_empty"], sort_keys: ["identity"], group_keys: ["pool","resource_id"], aggregate_ops: ["count"], requires: ["resource_pool"], outlets: { record_read: "value", list: "value", filter: "value", sort: "value", group: "value", formula: "value", condition_source: "value", title_template: "value", default_value: "value", export: "value", import: "value", event_payload: "omit", plugin_input: "value", flow_conversion: "value", flow_summary: "value", site_read: "reject", site_submit: "reject", log: "omit" } },
  'geometry': { value_version: 1, widget: 'geometry_editor', unique_mode: 'unsupported', query_ops: ["intersects","within","covers","bbox_intersects","is_empty","not_empty"], sort_keys: [], group_keys: [], aggregate_ops: ["count"], requires: ["postgis"], outlets: { record_read: "value", list: "value", filter: "value", sort: "reject", group: "reject", formula: "value", condition_source: "value", title_template: "reject", default_value: "value", export: "value", import: "value", event_payload: "omit", plugin_input: "value", flow_conversion: "value", flow_summary: "value", site_read: "reject", site_submit: "reject", log: "omit" } },
  'external_reference': { value_version: 1, widget: 'external_reference_picker', unique_mode: 'connection_kind_external_id', query_ops: ["eq","in","connection_is","is_empty","not_empty"], sort_keys: ["identity"], group_keys: ["connection","kind"], aggregate_ops: ["count"], requires: ["external_connection"], outlets: { record_read: "value", list: "value", filter: "value", sort: "value", group: "value", formula: "value", condition_source: "value", title_template: "reject", default_value: "value", export: "value", import: "value", event_payload: "omit", plugin_input: "value", flow_conversion: "value", flow_summary: "value", site_read: "reject", site_submit: "reject", log: "omit" } },
};
