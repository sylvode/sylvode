import { describe, expect, test } from "bun:test";
import { fieldText, writeValue } from "../src/lib/fields/commerce";
import { inputKind, isBlockedType } from "../src/lib/fields/types";
import { validateField } from "../src/lib/fields/validate";

describe("Site v2 industry fields", () => {
  test("approved 10 v2 types are editable while geometry, external_reference, and secret stay blocked", () => {
    for (const allowed of [
      "quantity",
      "date_range",
      "datetime_range",
      "duration",
      "coded_value",
      "numeric_range",
      "percentage",
      "multi_currency",
      "tree_select",
      "resource",
    ]) {
      expect(inputKind(allowed)).toBe("structured_v2");
      expect(isBlockedType(allowed)).toBe(false);
    }
    for (const closed of ["geometry", "external_reference", "secret"]) {
      expect(inputKind(closed)).toBeNull();
      expect(isBlockedType(closed)).toBe(true);
    }
  });

  test("multi_currency writeValue submits only original currency and public quote token", () => {
    const out = writeValue(
      { key: "expense", label: "Expense", type: "multi_currency" },
      {
        decimal: "10.01",
        currency: "USD",
        quote_id: "q17",
        base_decimal: "999999.99",
        base_currency: "GEL",
      },
      undefined,
      false,
    );
    expect(out).toEqual({ decimal: "10.01", currency: "USD", quote_id: "q17" });
  });

  test("v2 display formatting and validation enforce range order and exact representations", () => {
    expect(fieldText("quantity", { decimal: "500", unit: "g" })).toBe("500 g");
    expect(fieldText("date_range", { start: "2026-12-20", end: "2026-12-22" })).toBe(
      "2026-12-20 → 2026-12-22 [)",
    );
    expect(fieldText("duration", { ms: "5400000" })).toBe("1h 30m 0s");
    expect(fieldText("percentage", { ratio: "0.125" })).toBe("12.50%");

    const badRange = validateField(
      { key: "stay", label: "Stay", type: "date_range", required: true },
      { start: "2026-12-22", end: "2026-12-20" },
    );
    expect(badRange?.code).toBe("range_order");

    const goodRange = validateField(
      { key: "stay", label: "Stay", type: "date_range", required: true },
      { start: "2026-12-20", end: "2026-12-22" },
    );
    expect(goodRange).toBeNull();
  });
});
