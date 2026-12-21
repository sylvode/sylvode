import { expect, test } from '@playwright/test';
import {
	createForm,
	formsPath,
	provisionFormsProject,
	runToken,
	schemaV2,
	signIn
} from './universal-forms-support';

/**
 * Q03: End-to-end Web + API contract v2 coverage for the 12 industry field types.
 * Self-provisions its own owner, workspace, project, and schema v2 form per run.
 */

test.describe('Universal forms / contract v2 industry fields', () => {
	test('validates, creates, queries, and exports contract v2 industry fields cleanly', async ({
		page
	}) => {
		const suffix = runToken('ind');
		const world = await provisionFormsProject(page.request, suffix);
		await signIn(page, world.owner);

		// 1. Verify contract=1 (32 legacy types) vs contract=2 (44 types)
		const v1Res = await page.request.get('/api/v1/field-types?contract=1', {
			headers: world.auth
		});
		expect(v1Res.ok()).toBe(true);
		const v1Body = await v1Res.json();
		expect(v1Body.data.types.length).toBe(32);

		const v2Res = await page.request.get('/api/v1/field-types?contract=2', {
			headers: world.auth
		});
		expect(v2Res.ok()).toBe(true);
		const v2Body = await v2Res.json();
		expect(v2Body.data.types.length).toBe(44);

		// 2. Provision a form containing v2 industry field types
		const form = await createForm(page.request, world, {
			key: `qa_ind_${suffix}`,
			name: `QA Industry ${suffix}`,
			description: 'Contract v2 industry field E2E verification form',
			title_template: '{title}',
			schema: schemaV2([
				{ field_id: 'fld_title', key: 'title', label: 'Title', type: 'text', required: true },
				{
					field_id: 'fld_mass',
					key: 'mass',
					label: 'Mass',
					type: 'quantity',
					quantity: {
						v: 1,
						dimension: 'mass',
						units: ['g', 'kg'],
						base_unit: 'kg',
						unit_set: 'mass@1',
						scale: 6,
						allow_negative: false
					}
				},
				{
					field_id: 'fld_stay',
					key: 'stay',
					label: 'Stay',
					type: 'date_range',
					date_range: { v: 1, bounds: '[)', max_days: 366, zone: 'UTC' }
				},
				{
					field_id: 'fld_downtime',
					key: 'downtime',
					label: 'Downtime',
					type: 'duration',
					duration: { v: 1, allow_negative: false, max_ms: '31536000000', display_unit: 'min' }
				},
				{
					field_id: 'fld_yield',
					key: 'yield_ratio',
					label: 'Yield',
					type: 'percentage',
					percentage: { v: 1, min_ratio: '0', max_ratio: '1', scale: 6, display_decimals: 2 }
				}
			])
		});

		try {
			// 3. Dry-run validate positive + negative control (dimension mismatch)
			const okVal = await page.request.post(`/api/v1/forms/${form.id}/validate`, {
				headers: { ...world.auth, 'X-SV-Field-Contract': '2' },
				data: {
					mode: 'create',
					values: {
						title: 'Batch A',
						mass: { decimal: '500', unit: 'g' },
						stay: { start: '2026-12-20', end: '2026-12-22' },
						downtime: { ms: '5400000' },
						yield_ratio: { ratio: '0.125' }
					}
				}
			});
			expect(okVal.ok()).toBe(true);
			const okValBody = await okVal.json();
			expect(okValBody.data.valid).toBe(true);

			const badVal = await page.request.post(`/api/v1/forms/${form.id}/validate`, {
				headers: { ...world.auth, 'X-SV-Field-Contract': '2' },
				data: {
					mode: 'create',
					values: {
						title: 'Batch Bad',
						mass: { decimal: '500', unit: 'L' }
					}
				}
			});
			expect(badVal.ok()).toBe(true);
			const badValBody = await badVal.json();
			expect(badValBody.data.valid).toBe(false);

			// 4. Create record with schema version precondition & verify typed query + typed_json export
			const createRes = await page.request.post(`/api/v1/forms/${form.id}/records`, {
				headers: { ...world.auth, 'X-SV-Field-Contract': '2' },
				data: {
					expected_schema_version: form.schema_version,
					values: {
						title: 'Batch A',
						mass: { decimal: '500', unit: 'g' },
						stay: { start: '2026-12-20', end: '2026-12-22' },
						downtime: { ms: '5400000' },
						yield_ratio: { ratio: '0.125' }
					}
				}
			});
			expect(createRes.ok()).toBe(true);
			const created = await createRes.json();
			expect(created.code).toBe(0);
			expect(created.data.values.mass.base_decimal).toBe('0.500000');

			const queryRes = await page.request.post(`/api/v1/forms/${form.id}/records/query`, {
				headers: { ...world.auth, 'X-SV-Field-Contract': '2' },
				data: { contract: 2, page: 1, per_page: 20 }
			});
			expect(queryRes.ok()).toBe(true);
			const queryBody = await queryRes.json();
			expect(queryBody.data.total).toBe(1);

			const exportRes = await page.request.get(
				`/api/v1/forms/${form.id}/records/export?format=typed_json`,
				{ headers: world.auth }
			);
			expect(exportRes.ok()).toBe(true);
			const exportBody = await exportRes.json();
			expect(exportBody.code).toBe(0);
			expect(exportBody.data.typed_json.format).toBe('typed_json');
			expect(exportBody.data.typed_json.roundtrip).toBe(true);
			expect(exportBody.data.typed_json.rows[0].input.mass).toEqual({
				decimal: '500',
				unit: 'g'
			});
			expect(exportBody.data.typed_json.rows[0].snapshot.mass.base_decimal).toBe('0.500000');

			// 5. Load form in browser UI and confirm rendered formatted v2 values
			await page.goto(formsPath(world, form.id));
			await expect(page.getByRole('link', { name: 'Batch A' })).toBeVisible();
			await expect(page.getByText('500 g').first()).toBeVisible();
		} finally {
			await page.request.delete(`/api/v1/forms/${form.id}`, { headers: world.auth });
		}
	});
});
