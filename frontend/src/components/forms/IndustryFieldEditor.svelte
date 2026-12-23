<script lang="ts">
	import type { FormField } from '#lib/api/forms.js';
	import { isKnownFieldType } from '#lib/forms/types/descriptors.js';

	interface Props {
		field: FormField;
		value: unknown;
		disabled?: boolean;
		onchange: (next: unknown) => void;
	}

	let { field, value, disabled = false, onchange }: Props = $props();

	const obj = $derived(
		value && typeof value === 'object' && !Array.isArray(value)
			? (value as Record<string, unknown>)
			: {}
	);

	function patch(partial: Record<string, unknown>) {
		const merged = { ...obj, ...partial };
		onchange(merged);
	}

	function str(v: unknown): string {
		return v === null || v === undefined ? '' : String(v);
	}

	function parseDurationParts(msRaw: unknown): { h: string; m: string; s: string; ms: string } {
		try {
			const total = BigInt(str(msRaw) || '0');
			const abs = total < 0n ? -total : total;
			return {
				h: String(abs / 3_600_000n),
				m: String((abs % 3_600_000n) / 60_000n),
				s: String((abs % 60_000n) / 1_000n),
				ms: String(abs % 1_000n)
			};
		} catch {
			return { h: '0', m: '0', s: '0', ms: '0' };
		}
	}

	function updateDurationPart(part: 'h' | 'm' | 's' | 'ms', raw: string) {
		const cur = parseDurationParts(obj.ms);
		const next = { ...cur, [part]: raw.replace(/[^\d]/g, '') || '0' };
		const total =
			BigInt(next.h) * 3_600_000n +
			BigInt(next.m) * 60_000n +
			BigInt(next.s) * 1_000n +
			BigInt(next.ms);
		patch({ ms: total.toString() });
	}
</script>

{#if !isKnownFieldType(field.type)}
	<div class="rounded border border-amber-500/40 bg-amber-500/10 px-3 py-2 text-xs">
		<div class="font-medium">Read-only unknown field type ({field.type ?? 'unknown'})</div>
		<pre class="mt-1 overflow-x-auto font-mono text-[11px]">{JSON.stringify(value ?? null)}</pre>
	</div>
{:else if field.type === 'quantity'}
	<div class="flex flex-wrap items-center gap-2">
		<input
			type="text"
			inputmode="decimal"
			class="w-36 rounded border px-2 py-1 text-sm font-mono"
			placeholder="0.00"
			value={str(obj.decimal)}
			{disabled}
			aria-label="{field.label ?? field.key} value"
			oninput={(e) => patch({ decimal: e.currentTarget.value })}
		/>
		<select
			class="rounded border px-2 py-1 text-sm"
			value={str(obj.unit || field.quantity?.units?.[0] || '')}
			{disabled}
			aria-label="{field.label ?? field.key} unit"
			onchange={(e) => patch({ unit: e.currentTarget.value })}
		>
			{#each field.quantity?.units ?? [field.quantity?.base_unit ?? 'kg'] as unit (unit)}
				<option value={unit}>{unit}</option>
			{/each}
		</select>
		{#if typeof obj.base_decimal === 'string' && typeof obj.base_unit === 'string'}
			<span class="text-xs opacity-70">= {obj.base_decimal} {obj.base_unit}</span>
		{/if}
	</div>
{:else if field.type === 'date_range'}
	<div class="flex flex-col gap-1">
		<div class="flex flex-wrap items-center gap-2">
			<input
				type="date"
				class="rounded border px-2 py-1 text-sm"
				value={str(obj.start)}
				{disabled}
				aria-label="{field.label ?? field.key} start date"
				oninput={(e) => patch({ start: e.currentTarget.value })}
			/>
			<span class="text-xs opacity-70">→</span>
			<input
				type="date"
				class="rounded border px-2 py-1 text-sm"
				value={str(obj.end)}
				{disabled}
				aria-label="{field.label ?? field.key} end date"
				oninput={(e) => patch({ end: e.currentTarget.value })}
			/>
		</div>
		<span class="text-[11px] opacity-70">Half-open [) — end / checkout date is excluded</span>
	</div>
{:else if field.type === 'datetime_range'}
	<div class="grid grid-cols-1 gap-2 sm:grid-cols-3">
		<input
			type="text"
			class="rounded border px-2 py-1 text-xs font-mono"
			placeholder="2026-03-08T01:30:00-05:00"
			value={str(obj.start)}
			{disabled}
			aria-label="{field.label ?? field.key} start timestamp"
			oninput={(e) => patch({ start: e.currentTarget.value })}
		/>
		<input
			type="text"
			class="rounded border px-2 py-1 text-xs font-mono"
			placeholder="2026-03-08T03:30:00-04:00"
			value={str(obj.end)}
			{disabled}
			aria-label="{field.label ?? field.key} end timestamp"
			oninput={(e) => patch({ end: e.currentTarget.value })}
		/>
		<input
			type="text"
			class="rounded border px-2 py-1 text-xs font-mono"
			placeholder="Asia/Tbilisi"
			value={str(obj.zone || field.datetime_range?.zones?.[0] || 'UTC')}
			{disabled}
			aria-label="{field.label ?? field.key} timezone"
			oninput={(e) => patch({ zone: e.currentTarget.value })}
		/>
	</div>
{:else if field.type === 'duration'}
	{@const parts = parseDurationParts(obj.ms)}
	<div class="flex flex-wrap items-center gap-2">
		<label class="flex items-center gap-1 text-xs">
			<input
				type="text"
				inputmode="numeric"
				class="w-16 rounded border px-2 py-1 font-mono"
				value={parts.h}
				{disabled}
				oninput={(e) => updateDurationPart('h', e.currentTarget.value)}
			/>
			<span>h</span>
		</label>
		<label class="flex items-center gap-1 text-xs">
			<input
				type="text"
				inputmode="numeric"
				class="w-14 rounded border px-2 py-1 font-mono"
				value={parts.m}
				{disabled}
				oninput={(e) => updateDurationPart('m', e.currentTarget.value)}
			/>
			<span>m</span>
		</label>
		<label class="flex items-center gap-1 text-xs">
			<input
				type="text"
				inputmode="numeric"
				class="w-14 rounded border px-2 py-1 font-mono"
				value={parts.s}
				{disabled}
				oninput={(e) => updateDurationPart('s', e.currentTarget.value)}
			/>
			<span>s</span>
		</label>
		<label class="flex items-center gap-1 text-xs">
			<input
				type="text"
				inputmode="numeric"
				class="w-16 rounded border px-2 py-1 font-mono"
				value={parts.ms}
				{disabled}
				oninput={(e) => updateDurationPart('ms', e.currentTarget.value)}
			/>
			<span>ms</span>
		</label>
	</div>
{:else if field.type === 'coded_value'}
	<div class="grid grid-cols-1 gap-2 sm:grid-cols-3">
		<input
			type="text"
			class="rounded border px-2 py-1 text-xs font-mono"
			placeholder="system"
			value={str(obj.system || field.coded_value?.systems?.[0] || '')}
			{disabled}
			oninput={(e) => patch({ system: e.currentTarget.value })}
		/>
		<input
			type="text"
			class="rounded border px-2 py-1 text-xs font-mono"
			placeholder="version"
			value={str(obj.version || field.coded_value?.versions?.[0] || '')}
			{disabled}
			oninput={(e) => patch({ version: e.currentTarget.value })}
		/>
		<input
			type="text"
			class="rounded border px-2 py-1 text-xs font-mono"
			placeholder="code"
			value={str(obj.code)}
			{disabled}
			oninput={(e) => patch({ code: e.currentTarget.value })}
		/>
	</div>
{:else if field.type === 'numeric_range'}
	<div class="flex flex-wrap items-center gap-2">
		<label class="flex items-center gap-1 text-xs">
			<input
				type="checkbox"
				checked={obj.lower_inc === true}
				{disabled}
				onchange={(e) => patch({ lower_inc: e.currentTarget.checked })}
			/>
			<span>{obj.lower_inc ? '[' : '('}</span>
		</label>
		<input
			type="text"
			inputmode="decimal"
			class="w-24 rounded border px-2 py-1 text-xs font-mono"
			placeholder="lower"
			value={str(obj.lower)}
			{disabled}
			oninput={(e) => patch({ lower: e.currentTarget.value === '' ? null : e.currentTarget.value })}
		/>
		<input
			type="text"
			inputmode="decimal"
			class="w-24 rounded border px-2 py-1 text-xs font-mono"
			placeholder="upper"
			value={str(obj.upper)}
			{disabled}
			oninput={(e) => patch({ upper: e.currentTarget.value === '' ? null : e.currentTarget.value })}
		/>
		<label class="flex items-center gap-1 text-xs">
			<input
				type="checkbox"
				checked={obj.upper_inc === true}
				{disabled}
				onchange={(e) => patch({ upper_inc: e.currentTarget.checked })}
			/>
			<span>{obj.upper_inc ? ']' : ')'}</span>
		</label>
		<input
			type="text"
			class="w-20 rounded border px-2 py-1 text-xs font-mono"
			placeholder="unit"
			value={str(obj.unit || field.numeric_range?.base_unit || '')}
			{disabled}
			oninput={(e) => patch({ unit: e.currentTarget.value })}
		/>
	</div>
{:else if field.type === 'percentage'}
	<div class="flex items-center gap-2">
		<input
			type="text"
			inputmode="decimal"
			class="w-32 rounded border px-2 py-1 text-sm font-mono"
			placeholder="0.125"
			value={str(obj.ratio)}
			{disabled}
			aria-label="{field.label ?? field.key} ratio"
			oninput={(e) => patch({ ratio: e.currentTarget.value })}
		/>
		<span class="text-xs opacity-70">ratio (0.125 = 12.50%)</span>
	</div>
{:else if field.type === 'multi_currency'}
	<div class="flex flex-wrap items-center gap-2">
		<input
			type="text"
			inputmode="decimal"
			class="w-32 rounded border px-2 py-1 text-sm font-mono"
			placeholder="10.01"
			value={str(obj.decimal)}
			{disabled}
			oninput={(e) => patch({ decimal: e.currentTarget.value })}
		/>
		<select
			class="rounded border px-2 py-1 text-sm"
			value={str(obj.currency || field.multi_currency?.currencies?.[0] || 'USD')}
			{disabled}
			onchange={(e) => patch({ currency: e.currentTarget.value })}
		>
			{#each field.multi_currency?.currencies ?? ['USD', 'EUR', 'GEL', 'CNY'] as cur (cur)}
				<option value={cur}>{cur}</option>
			{/each}
		</select>
		{#if typeof obj.base_decimal === 'string' && typeof obj.base_currency === 'string'}
			<span class="text-xs opacity-70">
				Base: {obj.base_decimal}
				{obj.base_currency} (read-only snapshot)
			</span>
		{/if}
	</div>
{:else if field.type === 'tree_select'}
	<div class="flex flex-col gap-1">
		<input
			type="text"
			class="rounded border px-2 py-1 text-xs font-mono"
			placeholder="node_id_1, node_id_2"
			value={Array.isArray(obj.ids) ? obj.ids.join(', ') : ''}
			{disabled}
			oninput={(e) =>
				patch({
					tree: field.tree_select?.tree ?? str(obj.tree),
					version: field.tree_select?.version ?? str(obj.version),
					ids: e.currentTarget.value
						.split(',')
						.map((s) => s.trim())
						.filter(Boolean)
				})}
		/>
	</div>
{:else if field.type === 'resource'}
	<div class="grid grid-cols-1 gap-2 sm:grid-cols-2">
		<input
			type="text"
			class="rounded border px-2 py-1 text-xs font-mono"
			placeholder="pool"
			value={str(obj.pool || field.resource?.pool || '')}
			{disabled}
			oninput={(e) => patch({ pool: e.currentTarget.value })}
		/>
		<input
			type="text"
			class="rounded border px-2 py-1 text-xs font-mono"
			placeholder="resource_id"
			value={str(obj.resource_id)}
			{disabled}
			oninput={(e) => patch({ resource_id: e.currentTarget.value })}
		/>
	</div>
{:else if field.type === 'geometry'}
	<div class="flex flex-col gap-1">
		<textarea
			rows={3}
			class="rounded border px-2 py-1 text-xs font-mono"
			placeholder={'{"type":"Point","coordinates":[44.8,41.7]}'}
			value={obj.geojson ? JSON.stringify(obj.geojson) : ''}
			{disabled}
			oninput={(e) => {
				try {
					const parsed = JSON.parse(e.currentTarget.value);
					patch({ geojson: parsed });
				} catch {
					// Keep user typing without crashing until valid GeoJSON is entered.
				}
			}}></textarea>
		<span class="text-[11px] opacity-70"
			>Local GeoJSON validation — coordinates are never sent to external map tiles</span
		>
	</div>
{:else if field.type === 'external_reference'}
	<div class="grid grid-cols-1 gap-2 sm:grid-cols-3">
		<input
			type="text"
			class="rounded border px-2 py-1 text-xs font-mono"
			placeholder="connection"
			value={str(obj.connection || field.external_reference?.connection || '')}
			{disabled}
			oninput={(e) => patch({ connection: e.currentTarget.value })}
		/>
		<input
			type="text"
			class="rounded border px-2 py-1 text-xs font-mono"
			placeholder="kind"
			value={str(obj.kind || field.external_reference?.kinds?.[0] || '')}
			{disabled}
			oninput={(e) => patch({ kind: e.currentTarget.value })}
		/>
		<input
			type="text"
			class="rounded border px-2 py-1 text-xs font-mono"
			placeholder="external_id"
			value={str(obj.external_id)}
			{disabled}
			oninput={(e) => patch({ external_id: e.currentTarget.value })}
		/>
	</div>
{/if}
