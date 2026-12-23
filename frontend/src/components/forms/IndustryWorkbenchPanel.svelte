<script lang="ts">
	import { formsApi } from '#lib/api/forms.js';

	interface Props {
		projectId: string;
		formId?: string;
	}

	let { projectId, formId }: Props = $props();

	let loading = $state(false);
	let error = $state<string | null>(null);
	let description = $state<Record<string, unknown> | null>(null);
	let previewResult = $state<Record<string, unknown> | null>(null);
	let receiptResult = $state<Record<string, unknown> | null>(null);

	let selectedProfile = $state('repair-schedule');
	let selectedAction = $state('confirm');
	let recordId = $state('');
	let idempotencyKey = $state('');

	async function loadProfiles() {
		loading = true;
		error = null;
		const res = await formsApi.describeIndustry(projectId, formId);
		loading = false;
		if (res.code === 0 && res.data) {
			description = res.data;
		} else {
			error = res.message ?? 'Failed to load industry profiles';
		}
	}

	async function runPreview() {
		loading = true;
		error = null;
		const res = await formsApi.previewIndustryAction(projectId, {
			profile: selectedProfile,
			action: selectedAction,
			record_id: recordId.trim() || undefined
		});
		loading = false;
		if (res.code === 0 && res.data) {
			previewResult = res.data;
		} else {
			error = res.message ?? 'Preview failed';
		}
	}

	async function runRequest() {
		const digest =
			previewResult && typeof previewResult.preview_digest === 'string'
				? previewResult.preview_digest
				: '';
		if (!digest || !idempotencyKey.trim()) {
			error = 'Run preview first and supply an idempotency key';
			return;
		}
		loading = true;
		error = null;
		const res = await formsApi.requestIndustryAction(projectId, {
			profile: selectedProfile,
			action: selectedAction,
			record_id: recordId.trim() || undefined,
			preview_digest: digest,
			idempotency_key: idempotencyKey.trim()
		});
		loading = false;
		if (res.code === 0 && res.data) {
			receiptResult = res.data;
		} else {
			error = res.message ?? 'Action request failed';
		}
	}
</script>

<section class="flex flex-col gap-3 rounded-lg border p-4" aria-label="Industry Workbench">
	<div class="flex items-center justify-between">
		<h3 class="text-sm font-semibold">Industry Workbench</h3>
		<button
			type="button"
			class="rounded border px-2.5 py-1 text-xs"
			disabled={loading}
			onclick={loadProfiles}
		>
			Refresh Profiles
		</button>
	</div>

	{#if error}
		<p class="text-xs text-red-600" role="alert">{error}</p>
	{/if}

	<div class="grid grid-cols-1 gap-2 sm:grid-cols-4">
		<input
			type="text"
			class="rounded border px-2 py-1 text-xs font-mono"
			placeholder="profile (e.g. repair-schedule)"
			bind:value={selectedProfile}
		/>
		<input
			type="text"
			class="rounded border px-2 py-1 text-xs font-mono"
			placeholder="action (e.g. confirm)"
			bind:value={selectedAction}
		/>
		<input
			type="text"
			class="rounded border px-2 py-1 text-xs font-mono"
			placeholder="record_id (optional)"
			bind:value={recordId}
		/>
		<input
			type="text"
			class="rounded border px-2 py-1 text-xs font-mono"
			placeholder="idempotency_key"
			bind:value={idempotencyKey}
		/>
	</div>

	<div class="flex gap-2">
		<button
			type="button"
			class="rounded border px-3 py-1 text-xs"
			disabled={loading}
			onclick={runPreview}
		>
			Preview Action
		</button>
		<button
			type="button"
			class="rounded border px-3 py-1 text-xs"
			disabled={loading || !previewResult}
			onclick={runRequest}
		>
			Submit Bound Request
		</button>
	</div>

	{#if description}
		<pre class="max-h-40 overflow-auto rounded border p-2 text-[11px] font-mono">{JSON.stringify(
				description,
				null,
				2
			)}</pre>
	{/if}
	{#if previewResult}
		<pre class="max-h-40 overflow-auto rounded border p-2 text-[11px] font-mono">{JSON.stringify(
				previewResult,
				null,
				2
			)}</pre>
	{/if}
	{#if receiptResult}
		<pre class="max-h-40 overflow-auto rounded border p-2 text-[11px] font-mono">{JSON.stringify(
				receiptResult,
				null,
				2
			)}</pre>
	{/if}
</section>
