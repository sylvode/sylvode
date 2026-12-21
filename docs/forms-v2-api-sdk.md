# Universal Forms Field Contract v2: REST, MCP, CLI, and TypeScript SDK

This reference summarizes how REST, MCP, CLI, and TypeScript clients interact with Sylvode field contract v2 (44 field types, including 12 extended industry types) and closed-set industry actions.

## 1. Contract Negotiation

- **Default (v1)**: Requests without contract negotiation receive the legacy 32-type catalog on `GET /api/v1/field-types`. Writes to v2 schemas without negotiating contract v2 fail with `400 client_upgrade_required`.
- **Contract v2**: Send `X-SV-Field-Contract: 2` (or `?contract=2` on `GET /api/v1/field-types`). Conflicting query and header values return `400`.
- **Generated Artifacts**: `contracts/forms/v2/` holds `field-types-v1-snapshot.json`, `field-types-v2.json`, `field-types-v2.schema.json`, and `field-types-v2.ts` (verified via `cargo run -p api --bin export_field_contracts -- --check`).

## 2. REST, MCP, and CLI Mapping

| Capability | REST Endpoint | MCP Tool | CLI Shortcut |
|---|---|---|---|
| Field type catalog | `GET /api/v1/field-types?contract=2` | `forms.field_types` | `sylvode forms types --contract 2` |
| Field options | `POST /api/v1/forms/{form_id}/field-options` | `forms.field_options` | `sylvode forms options --form-id <id> --field-id <fid>` |
| Dry-run record validation | `POST /api/v1/forms/{form_id}/validate` | `form_records.validate` | `sylvode forms records validate --form-id <id> --contract 2 --require-valid --input -` |
| Typed query & metrics | `POST /api/v1/forms/{form_id}/records/query` | `form_records.query` | `sylvode forms records query --form-id <id> --input -` |
| Industry describe | `GET /api/v1/projects/{project_id}/industry` | `industry.describe` | `sylvode industry describe --project-id <id>` |
| Industry preview | `POST /api/v1/projects/{project_id}/industry/preview` | `industry.preview` | `sylvode industry preview --project-id <id> --input -` |
| Industry request | `POST /api/v1/projects/{project_id}/industry/requests` | `industry.request` | `sylvode industry request --project-id <id> --input -` |
| Package install preview | `POST /api/v1/workspaces/{workspace_id}/installations/preview` | `installations.preview` | `sylvode industry install-preview --input -` |
| Package install request | `POST /api/v1/workspaces/{workspace_id}/installations` | `installations.request` | `sylvode industry install-request --input -` |
| Package upgrade request | `POST /api/v1/installations/{installation_id}/generations` | `installations.upgrade` | `sylvode industry upgrade-request --installation-id <id> --input -` |

## 3. Structured Validation Errors

Validation failures return `code = 400`, `error_code = "validation_failed"`, and `details.errors[]` carrying `field_id`, `field_key`, `path`, `code`, and optional `row`/`retryable`. Clients should bind errors by `field_id` + `code` rather than matching localized message text.
