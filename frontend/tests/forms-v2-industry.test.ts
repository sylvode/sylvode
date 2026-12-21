import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import {
	FIELD_TYPES,
	fieldTypeDescriptor,
	isKnownFieldType
} from '../src/lib/forms/types/descriptors.js';
import { fieldTypeGroups, fieldTypeOptions } from '../src/lib/forms/page-constants.js';
import { formatPercentageRatio } from '../src/lib/forms/field-display.js';
import { stripTransientSnapshotsOnCopy } from '../src/lib/forms/record-values.js';
import { buildRecordMapping, describeFormFields } from '../src/lib/flow/convert-wizard.js';

let failures = 0;
function check(name: string, fn: () => void) {
	try {
		fn();
	} catch (err) {
		failures += 1;
		console.error(`FAIL ${name}:`, err);
	}
}

check('all 44 field types exist in descriptors and grouped picker', () => {
	const allTypes = Object.keys(FIELD_TYPES);
	assert.equal(allTypes.length, 44);
	assert.equal(fieldTypeOptions.length, 43); // payment is server-managed, not in create picker
	const grouped = new Set(fieldTypeGroups.flatMap((g) => g.types));
	for (const t of fieldTypeOptions) {
		assert.equal(grouped.has(t), true, `missing ${t} in fieldTypeGroups`);
	}
	assert.equal(isKnownFieldType('quantity'), true);
	assert.equal(isKnownFieldType('external_reference'), true);
	assert.equal(isKnownFieldType('future_v3_type'), false);
});

check('v2 descriptors reject invalid inputs and keep canonical precision', () => {
	const qty = fieldTypeDescriptor({ type: 'quantity' });
	assert.equal(
		qty.normalize({ key: 'm', type: 'quantity' }, { decimal: '500', unit: 'g' }).ok,
		true
	);
	assert.equal(
		qty.normalize({ key: 'm', type: 'quantity' }, { decimal: 500, unit: 'g' }).ok,
		false
	);

	const dr = fieldTypeDescriptor({ type: 'date_range' });
	assert.equal(
		dr.normalize({ key: 's', type: 'date_range' }, { start: '2026-12-22', end: '2026-12-20' }).ok,
		false
	);

	const dtr = fieldTypeDescriptor({ type: 'datetime_range' });
	assert.equal(
		dtr.normalize(
			{ key: 'w', type: 'datetime_range' },
			{ start: '2026-03-08T01:30:00', end: '2026-03-08T03:30:00', zone: 'America/New_York' }
		).ok,
		false
	);

	assert.equal(formatPercentageRatio('0.125', 2), '12.50');
	assert.equal(formatPercentageRatio('1', 2), '100.00');
});

check('copying records strips frozen FX quote snapshots and resource booking receipts', () => {
	const mc = stripTransientSnapshotsOnCopy(
		{ key: 'expense', type: 'multi_currency' },
		{
			decimal: '10.01',
			currency: 'USD',
			quote_id: 'q17',
			base_decimal: '27.03',
			base_currency: 'GEL'
		}
	);
	assert.deepEqual(mc, { decimal: '10.01', currency: 'USD' });

	const res = stripTransientSnapshotsOnCopy(
		{ key: 'room', type: 'resource' },
		{ pool: 'rooms', resource_id: 'r101', reservation_id: 'res-99', label: 'Room 101' }
	);
	assert.deepEqual(res, { pool: 'rooms', resource_id: 'r101' });
});

check(
	'Flow convert-wizard maps v2 structured fields and reports unmappable_required for unsupported required fields',
	() => {
		const fields = describeFormFields({
			schema: {
				version: 'sv.form.schema.v2',
				fields: [
					{ key: 'stay', label: 'Stay', type: 'date_range', required: true },
					{ key: 'zone', label: 'Zone', type: 'geometry', required: true },
					{ key: 'mass', label: 'Mass', type: 'quantity', required: false }
				]
			}
		});
		const result = buildRecordMapping('form-1', 'Booking', fields, {
			stay: '2026-12-20..2026-12-22',
			mass: '{"decimal":"500","unit":"g"}'
		});
		assert.deepEqual(result.mapping.values.stay, { start: '2026-12-20', end: '2026-12-22' });
		assert.deepEqual(result.mapping.values.mass, { decimal: '500', unit: 'g' });
		assert.equal(result.problems.zone, 'unmappable_required');
	}
);

check('EN and ZH form locales maintain 100% key parity for all v2 field keys', () => {
	const enPath = path.resolve(import.meta.dirname, '../src/lib/forms/locale.en.json');
	const zhPath = path.resolve(import.meta.dirname, '../src/lib/forms/locale.zh.json');
	const en = JSON.parse(fs.readFileSync(enPath, 'utf8')) as { forms: Record<string, unknown> };
	const zh = JSON.parse(fs.readFileSync(zhPath, 'utf8')) as { forms: Record<string, unknown> };
	const enKeys = Object.keys(en.forms).sort();
	const zhKeys = Object.keys(zh.forms).sort();
	assert.deepEqual(enKeys, zhKeys);
});

if (failures > 0) {
	console.error(`${failures} check(s) failed`);
	process.exit(1);
}
console.log('forms-v2-industry: all checks passed');
