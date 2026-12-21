-- Industry domain core tables (revisions/bindings, versioned catalogs & trees, immutable FX quotes,
-- allocatable resources & reservations, inventory/accounting ledgers, and isolated command outbox/inbox).

-- 1. Industry package revisions & active field/service bindings (keyed by form_id + field_id, never label).
CREATE TABLE IF NOT EXISTS industry_revisions (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    workspace_id UUID NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    project_id UUID REFERENCES projects(id) ON DELETE CASCADE,
    installation_id UUID REFERENCES installations(id) ON DELETE CASCADE,
    generation INTEGER NOT NULL DEFAULT 1 CHECK (generation >= 1),
    package_key TEXT NOT NULL,
    package_digest TEXT NOT NULL,
    industry_contract TEXT NOT NULL DEFAULT 'sv.industry.v1',
    profile TEXT NOT NULL,
    policy_family TEXT,
    config JSONB NOT NULL DEFAULT '{}'::jsonb,
    config_digest TEXT NOT NULL,
    dependency_versions JSONB NOT NULL DEFAULT '{}'::jsonb,
    status TEXT NOT NULL DEFAULT 'candidate'
        CHECK (status IN ('candidate', 'active', 'disabled', 'revoked', 'rolled_back')),
    activated_at TIMESTAMPTZ,
    created_by UUID REFERENCES users(id) ON DELETE SET NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX IF NOT EXISTS idx_industry_revisions_scope
    ON industry_revisions (workspace_id, project_id, profile, status);

-- Prevent conflicting mutually exclusive policies (e.g. inventory or posting modes) from being active together.
CREATE UNIQUE INDEX IF NOT EXISTS idx_industry_revisions_exclusive_family
    ON industry_revisions (workspace_id, project_id, policy_family)
    WHERE status = 'active' AND policy_family IS NOT NULL AND project_id IS NOT NULL;

CREATE TABLE IF NOT EXISTS industry_bindings (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    revision_id UUID NOT NULL REFERENCES industry_revisions(id) ON DELETE CASCADE,
    workspace_id UUID NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    project_id UUID NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    form_id UUID NOT NULL,
    role_key TEXT NOT NULL,
    field_id TEXT NOT NULL,
    field_type TEXT NOT NULL,
    binding_config JSONB NOT NULL DEFAULT '{}'::jsonb,
    active BOOLEAN NOT NULL DEFAULT true,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (revision_id, form_id, role_key),
    CONSTRAINT fk_industry_bindings_form
        FOREIGN KEY (form_id, workspace_id, project_id)
        REFERENCES project_forms (id, workspace_id, project_id)
        ON DELETE CASCADE
);

CREATE INDEX IF NOT EXISTS idx_industry_bindings_target
    ON industry_bindings (project_id, form_id, field_id)
    WHERE active = true;

-- 2. Tenant-scoped versioned catalogs (unit sets, code systems, trees, shift calendars).
CREATE TABLE IF NOT EXISTS industry_catalog_versions (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    workspace_id UUID NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    project_id UUID REFERENCES projects(id) ON DELETE CASCADE,
    kind TEXT NOT NULL CHECK (kind IN ('unit_set', 'code_system', 'tree', 'calendar')),
    dataset_key TEXT NOT NULL,
    version TEXT NOT NULL,
    dimension TEXT,
    base_unit TEXT,
    status TEXT NOT NULL DEFAULT 'active' CHECK (status IN ('draft', 'active', 'deprecated', 'revoked')),
    effective_from TIMESTAMPTZ NOT NULL DEFAULT now(),
    effective_to TIMESTAMPTZ,
    metadata JSONB NOT NULL DEFAULT '{}'::jsonb,
    digest TEXT NOT NULL,
    created_by UUID REFERENCES users(id) ON DELETE SET NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE UNIQUE INDEX IF NOT EXISTS idx_industry_catalog_versions_key
    ON industry_catalog_versions (workspace_id, COALESCE(project_id, '00000000-0000-0000-0000-000000000000'::uuid), kind, dataset_key, version);

CREATE TABLE IF NOT EXISTS industry_catalog_entries (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    catalog_version_id UUID NOT NULL REFERENCES industry_catalog_versions(id) ON DELETE CASCADE,
    workspace_id UUID NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    code TEXT NOT NULL,
    parent_code TEXT,
    label TEXT NOT NULL,
    active BOOLEAN NOT NULL DEFAULT true,
    factor_num BIGINT,
    factor_den BIGINT CHECK (factor_den IS NULL OR factor_den > 0),
    attributes JSONB NOT NULL DEFAULT '{}'::jsonb,
    deprecated_at TIMESTAMPTZ,
    UNIQUE (catalog_version_id, code)
);

CREATE INDEX IF NOT EXISTS idx_industry_catalog_entries_lookup
    ON industry_catalog_entries (catalog_version_id, active, code);

CREATE TABLE IF NOT EXISTS industry_catalog_edges (
    catalog_version_id UUID NOT NULL REFERENCES industry_catalog_versions(id) ON DELETE CASCADE,
    workspace_id UUID NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    node_code TEXT NOT NULL,
    ancestor_code TEXT NOT NULL,
    depth INTEGER NOT NULL CHECK (depth >= 0),
    PRIMARY KEY (catalog_version_id, node_code, ancestor_code)
);

CREATE INDEX IF NOT EXISTS idx_industry_catalog_edges_ancestor
    ON industry_catalog_edges (catalog_version_id, ancestor_code, depth);

-- 3. Immutable FX quotes & record value revision/reversal history.
CREATE TABLE IF NOT EXISTS industry_quotes (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    workspace_id UUID NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    project_id UUID REFERENCES projects(id) ON DELETE CASCADE,
    quote_code TEXT NOT NULL,
    from_currency TEXT NOT NULL CHECK (from_currency ~ '^[A-Z]{3}$'),
    to_currency TEXT NOT NULL CHECK (to_currency ~ '^[A-Z]{3}$'),
    rate NUMERIC(38, 12) NOT NULL CHECK (rate > 0),
    direction TEXT NOT NULL,
    source TEXT NOT NULL,
    effective_at TIMESTAMPTZ NOT NULL,
    expires_at TIMESTAMPTZ,
    created_by UUID REFERENCES users(id) ON DELETE SET NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE UNIQUE INDEX IF NOT EXISTS idx_industry_quotes_code
    ON industry_quotes (workspace_id, quote_code);

CREATE INDEX IF NOT EXISTS idx_industry_quotes_pair_time
    ON industry_quotes (workspace_id, from_currency, to_currency, effective_at DESC);

CREATE TABLE IF NOT EXISTS record_value_revisions (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    workspace_id UUID NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    project_id UUID NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    form_id UUID NOT NULL,
    record_id UUID NOT NULL,
    field_id TEXT NOT NULL,
    revision_no INTEGER NOT NULL CHECK (revision_no >= 1),
    policy_version TEXT NOT NULL,
    quote_code TEXT,
    value_snapshot JSONB NOT NULL,
    reversal_of UUID REFERENCES record_value_revisions(id) ON DELETE RESTRICT,
    actor_id UUID REFERENCES users(id) ON DELETE SET NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (record_id, field_id, revision_no),
    CONSTRAINT fk_record_value_revisions_record
        FOREIGN KEY (record_id, form_id, workspace_id, project_id)
        REFERENCES form_records (id, form_id, workspace_id, project_id)
        ON DELETE CASCADE
);

CREATE INDEX IF NOT EXISTS idx_record_value_revisions_record
    ON record_value_revisions (record_id, field_id, revision_no DESC);

-- 4. Allocatable resources & concurrency-safe reservations (single and multi-capacity).
CREATE TABLE IF NOT EXISTS industry_resources (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    workspace_id UUID NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    project_id UUID REFERENCES projects(id) ON DELETE CASCADE,
    pool TEXT NOT NULL,
    resource_id TEXT NOT NULL,
    kind TEXT NOT NULL,
    label TEXT NOT NULL,
    capacity INTEGER NOT NULL DEFAULT 1 CHECK (capacity >= 1),
    calendar_version TEXT,
    revision TEXT NOT NULL DEFAULT '1',
    active BOOLEAN NOT NULL DEFAULT true,
    metadata JSONB NOT NULL DEFAULT '{}'::jsonb,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE UNIQUE INDEX IF NOT EXISTS idx_industry_resources_key
    ON industry_resources (workspace_id, COALESCE(project_id, '00000000-0000-0000-0000-000000000000'::uuid), pool, resource_id);

CREATE TABLE IF NOT EXISTS industry_reservations (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    workspace_id UUID NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    project_id UUID NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    resource_pk UUID NOT NULL REFERENCES industry_resources(id) ON DELETE RESTRICT,
    pool TEXT NOT NULL,
    resource_id TEXT NOT NULL,
    ts_span TSTZRANGE NOT NULL CHECK (NOT isempty(ts_span) AND lower_inc(ts_span) AND NOT upper_inc(ts_span)),
    units INTEGER NOT NULL DEFAULT 1 CHECK (units >= 1),
    status TEXT NOT NULL DEFAULT 'held' CHECK (status IN ('held', 'confirmed', 'released', 'cancelled', 'expired')),
    expires_at TIMESTAMPTZ,
    business_ref TEXT NOT NULL,
    record_id UUID REFERENCES form_records(id) ON DELETE SET NULL,
    idempotency_key TEXT NOT NULL,
    created_by UUID REFERENCES users(id) ON DELETE SET NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (workspace_id, project_id, idempotency_key)
);

CREATE INDEX IF NOT EXISTS idx_industry_reservations_window
    ON industry_reservations USING GIST (ts_span)
    WHERE status IN ('held', 'confirmed');

CREATE INDEX IF NOT EXISTS idx_industry_reservations_resource
    ON industry_reservations (resource_pk, status, expires_at);

-- 5. Inventory / asset / accounting balances, immutable movements, and balanced postings.
CREATE TABLE IF NOT EXISTS industry_balances (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    workspace_id UUID NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    project_id UUID NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    ledger_kind TEXT NOT NULL CHECK (ledger_kind IN ('inventory', 'asset', 'accounting', 'capacity')),
    account_key TEXT NOT NULL,
    sub_key TEXT NOT NULL DEFAULT '',
    lot_key TEXT NOT NULL DEFAULT '',
    unit TEXT NOT NULL,
    on_hand NUMERIC(38, 12) NOT NULL DEFAULT 0,
    reserved NUMERIC(38, 12) NOT NULL DEFAULT 0 CHECK (reserved >= 0),
    available NUMERIC(38, 12) GENERATED ALWAYS AS (on_hand - reserved) STORED,
    version BIGINT NOT NULL DEFAULT 1,
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (workspace_id, project_id, ledger_kind, account_key, sub_key, lot_key, unit)
);

CREATE TABLE IF NOT EXISTS industry_movements (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    workspace_id UUID NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    project_id UUID NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    balance_id UUID NOT NULL REFERENCES industry_balances(id) ON DELETE RESTRICT,
    movement_kind TEXT NOT NULL CHECK (movement_kind IN ('reserve', 'release', 'issue', 'receive', 'adjust', 'transfer', 'reversal')),
    line_no INTEGER NOT NULL DEFAULT 1 CHECK (line_no >= 1),
    unit TEXT NOT NULL,
    delta_on_hand NUMERIC(38, 12) NOT NULL DEFAULT 0,
    delta_reserved NUMERIC(38, 12) NOT NULL DEFAULT 0,
    source_event TEXT NOT NULL,
    reversal_of UUID REFERENCES industry_movements(id) ON DELETE RESTRICT,
    record_id UUID REFERENCES form_records(id) ON DELETE SET NULL,
    metadata JSONB NOT NULL DEFAULT '{}'::jsonb,
    actor_id UUID REFERENCES users(id) ON DELETE SET NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (workspace_id, project_id, source_event, line_no)
);

CREATE INDEX IF NOT EXISTS idx_industry_movements_balance
    ON industry_movements (balance_id, created_at DESC);

CREATE TABLE IF NOT EXISTS industry_postings (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    workspace_id UUID NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    project_id UUID NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    journal_key TEXT NOT NULL,
    posting_group TEXT NOT NULL,
    line_no INTEGER NOT NULL CHECK (line_no >= 1),
    account_code TEXT NOT NULL,
    currency TEXT NOT NULL CHECK (currency ~ '^[A-Z]{3}$'),
    debit NUMERIC(38, 12) NOT NULL DEFAULT 0 CHECK (debit >= 0),
    credit NUMERIC(38, 12) NOT NULL DEFAULT 0 CHECK (credit >= 0),
    base_currency TEXT NOT NULL CHECK (base_currency ~ '^[A-Z]{3}$'),
    base_debit NUMERIC(38, 12) NOT NULL DEFAULT 0 CHECK (base_debit >= 0),
    base_credit NUMERIC(38, 12) NOT NULL DEFAULT 0 CHECK (base_credit >= 0),
    quote_code TEXT,
    source_event TEXT NOT NULL,
    reversal_of UUID REFERENCES industry_postings(id) ON DELETE RESTRICT,
    record_id UUID REFERENCES form_records(id) ON DELETE SET NULL,
    posted_at TIMESTAMPTZ NOT NULL,
    actor_id UUID REFERENCES users(id) ON DELETE SET NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    CHECK ((debit > 0 AND credit = 0) OR (credit > 0 AND debit = 0)),
    UNIQUE (workspace_id, project_id, source_event, line_no)
);

CREATE INDEX IF NOT EXISTS idx_industry_postings_group
    ON industry_postings (workspace_id, project_id, posting_group);

-- 6. Industry commands, isolated inbox/outbox (separate from oauth_event_outbox), and checkpoints.
CREATE TABLE IF NOT EXISTS industry_commands (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    workspace_id UUID NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    project_id UUID NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    profile TEXT NOT NULL,
    action TEXT NOT NULL,
    record_id UUID REFERENCES form_records(id) ON DELETE SET NULL,
    idempotency_key TEXT NOT NULL,
    request_digest TEXT NOT NULL,
    preview_digest TEXT NOT NULL,
    status TEXT NOT NULL CHECK (status IN ('pending', 'committed', 'rejected', 'failed')),
    approval_required BOOLEAN NOT NULL DEFAULT false,
    approval_draft_id UUID REFERENCES artefact_drafts(id) ON DELETE SET NULL,
    attempt INTEGER NOT NULL DEFAULT 0 CHECK (attempt >= 0),
    next_run_at TIMESTAMPTZ,
    receipt JSONB NOT NULL DEFAULT '{}'::jsonb,
    error_code TEXT,
    actor_kind TEXT NOT NULL CHECK (actor_kind IN ('user', 'bot', 'system')),
    actor_id UUID NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (workspace_id, project_id, idempotency_key)
);

CREATE INDEX IF NOT EXISTS idx_industry_commands_pending
    ON industry_commands (status, next_run_at)
    WHERE status = 'pending';

CREATE TABLE IF NOT EXISTS industry_outbox (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    workspace_id UUID NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    project_id UUID NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    command_id UUID REFERENCES industry_commands(id) ON DELETE SET NULL,
    connection_key TEXT NOT NULL,
    topic TEXT NOT NULL,
    business_key TEXT NOT NULL,
    payload JSONB NOT NULL DEFAULT '{}'::jsonb,
    status TEXT NOT NULL DEFAULT 'pending' CHECK (status IN ('pending', 'leased', 'delivered', 'failed', 'dlq')),
    attempt INTEGER NOT NULL DEFAULT 0 CHECK (attempt >= 0),
    max_attempts INTEGER NOT NULL DEFAULT 5 CHECK (max_attempts >= 1),
    lease_owner TEXT,
    lease_expires_at TIMESTAMPTZ,
    next_run_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    last_error_code TEXT,
    receipt JSONB,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (workspace_id, project_id, connection_key, business_key)
);

CREATE INDEX IF NOT EXISTS idx_industry_outbox_dispatch
    ON industry_outbox (status, next_run_at)
    WHERE status IN ('pending', 'leased');

CREATE TABLE IF NOT EXISTS industry_inbox (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    workspace_id UUID NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    project_id UUID NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    connection_key TEXT NOT NULL,
    delivery_id TEXT NOT NULL,
    business_key TEXT NOT NULL,
    payload JSONB NOT NULL DEFAULT '{}'::jsonb,
    status TEXT NOT NULL DEFAULT 'received' CHECK (status IN ('received', 'processed', 'duplicate', 'failed')),
    received_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    processed_at TIMESTAMPTZ,
    error_code TEXT,
    UNIQUE (workspace_id, project_id, connection_key, delivery_id)
);

CREATE TABLE IF NOT EXISTS industry_checkpoints (
    workspace_id UUID NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    project_id UUID NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    stream_key TEXT NOT NULL,
    cursor_value TEXT NOT NULL,
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (workspace_id, project_id, stream_key)
);
