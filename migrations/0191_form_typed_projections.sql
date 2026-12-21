-- Typed projections, multi-value tree closures, optional PostGIS spatial index,
-- field projection epochs, backfill jobs, business migrations, and canonical v2 unique keys.

-- Composite scope unique constraints so typed projection tables enforce tenant/project/form integrity.
DO $$
BEGIN
    IF NOT EXISTS (
        SELECT 1 FROM pg_constraint
        WHERE conrelid = 'project_forms'::regclass
          AND conname = 'project_forms_id_scope_unique'
    ) THEN
        ALTER TABLE project_forms
            ADD CONSTRAINT project_forms_id_scope_unique UNIQUE (id, workspace_id, project_id);
    END IF;

    IF NOT EXISTS (
        SELECT 1 FROM pg_constraint
        WHERE conrelid = 'form_records'::regclass
          AND conname = 'form_records_id_scope_unique'
    ) THEN
        ALTER TABLE form_records
            ADD CONSTRAINT form_records_id_scope_unique UNIQUE (id, form_id, workspace_id, project_id);
    END IF;
END $$;

-- 1. Projection epochs per (form_id, field_id) supporting online backfill, shadow read, flip, and rollback.
CREATE TABLE IF NOT EXISTS form_field_epochs (
    workspace_id UUID NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    project_id UUID NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    form_id UUID NOT NULL,
    field_id TEXT NOT NULL,
    epoch INTEGER NOT NULL DEFAULT 1 CHECK (epoch >= 1),
    schema_version INTEGER NOT NULL DEFAULT 1 CHECK (schema_version >= 1),
    source_epoch INTEGER CHECK (source_epoch IS NULL OR source_epoch >= 1),
    target_epoch INTEGER CHECK (target_epoch IS NULL OR target_epoch >= 1),
    status TEXT NOT NULL CHECK (status IN ('pending', 'building', 'verified', 'active', 'failed', 'rolled_back')),
    cursor_record_id UUID,
    total_rows BIGINT NOT NULL DEFAULT 0 CHECK (total_rows >= 0),
    processed_rows BIGINT NOT NULL DEFAULT 0 CHECK (processed_rows >= 0),
    error_count BIGINT NOT NULL DEFAULT 0 CHECK (error_count >= 0),
    error_samples JSONB NOT NULL DEFAULT '[]'::jsonb,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    activated_at TIMESTAMPTZ,
    PRIMARY KEY (form_id, field_id, epoch),
    CONSTRAINT fk_form_field_epochs_form
        FOREIGN KEY (form_id, workspace_id, project_id)
        REFERENCES project_forms (id, workspace_id, project_id)
        ON DELETE CASCADE
);

CREATE UNIQUE INDEX IF NOT EXISTS idx_form_field_epochs_single_active
    ON form_field_epochs (form_id, field_id)
    WHERE status = 'active';

CREATE INDEX IF NOT EXISTS idx_form_field_epochs_scope
    ON form_field_epochs (workspace_id, project_id, form_id, status);

-- 2. Resumable projection backfill & verification jobs.
CREATE TABLE IF NOT EXISTS form_projection_jobs (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    workspace_id UUID NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    project_id UUID NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    form_id UUID NOT NULL,
    field_id TEXT NOT NULL,
    schema_version INTEGER NOT NULL DEFAULT 1,
    source_epoch INTEGER,
    target_epoch INTEGER NOT NULL CHECK (target_epoch >= 1),
    status TEXT NOT NULL CHECK (status IN ('pending', 'building', 'paused', 'verified', 'active', 'failed', 'rolled_back')),
    cursor_record_id UUID,
    scanned_rows BIGINT NOT NULL DEFAULT 0 CHECK (scanned_rows >= 0),
    projected_rows BIGINT NOT NULL DEFAULT 0 CHECK (projected_rows >= 0),
    mismatch_rows BIGINT NOT NULL DEFAULT 0 CHECK (mismatch_rows >= 0),
    error_rows BIGINT NOT NULL DEFAULT 0 CHECK (error_rows >= 0),
    error_samples JSONB NOT NULL DEFAULT '[]'::jsonb,
    last_error TEXT,
    paused_at TIMESTAMPTZ,
    started_at TIMESTAMPTZ,
    completed_at TIMESTAMPTZ,
    created_by UUID REFERENCES users(id) ON DELETE SET NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    CONSTRAINT fk_form_projection_jobs_form
        FOREIGN KEY (form_id, workspace_id, project_id)
        REFERENCES project_forms (id, workspace_id, project_id)
        ON DELETE CASCADE
);

CREATE INDEX IF NOT EXISTS idx_form_projection_jobs_lookup
    ON form_projection_jobs (form_id, field_id, created_at DESC);

CREATE INDEX IF NOT EXISTS idx_form_projection_jobs_active
    ON form_projection_jobs (status, updated_at)
    WHERE status IN ('pending', 'building');

-- 3. Primary typed projection table for all 12 extended field types (scalar, numeric, interval, identity).
CREATE TABLE IF NOT EXISTS form_typed_values (
    workspace_id UUID NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    project_id UUID NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    form_id UUID NOT NULL,
    record_id UUID NOT NULL,
    field_id TEXT NOT NULL,
    epoch INTEGER NOT NULL DEFAULT 1 CHECK (epoch >= 1),
    field_type TEXT NOT NULL,
    value_version INTEGER NOT NULL DEFAULT 1,
    source_revision TEXT,
    n NUMERIC(38, 12),
    n2 NUMERIC(38, 12),
    i BIGINT,
    unit TEXT,
    dimension TEXT,
    currency TEXT,
    base_currency TEXT,
    start_date DATE,
    end_date DATE,
    start_ts TIMESTAMPTZ,
    end_ts TIMESTAMPTZ,
    date_span DATERANGE,
    ts_span TSTZRANGE,
    num_span NUMRANGE,
    identity TEXT,
    snapshot_ref TEXT,
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (record_id, field_id, epoch),
    CONSTRAINT fk_form_typed_values_record
        FOREIGN KEY (record_id, form_id, workspace_id, project_id)
        REFERENCES form_records (id, form_id, workspace_id, project_id)
        ON DELETE CASCADE
);

CREATE INDEX IF NOT EXISTS idx_form_typed_values_num
    ON form_typed_values (project_id, form_id, field_id, epoch, n, record_id)
    WHERE n IS NOT NULL;

CREATE INDEX IF NOT EXISTS idx_form_typed_values_num2
    ON form_typed_values (project_id, form_id, field_id, epoch, n2, record_id)
    WHERE n2 IS NOT NULL;

CREATE INDEX IF NOT EXISTS idx_form_typed_values_int
    ON form_typed_values (project_id, form_id, field_id, epoch, i, record_id)
    WHERE i IS NOT NULL;

CREATE INDEX IF NOT EXISTS idx_form_typed_values_identity
    ON form_typed_values (project_id, form_id, field_id, epoch, identity, record_id)
    WHERE identity IS NOT NULL;

CREATE INDEX IF NOT EXISTS idx_form_typed_values_currency
    ON form_typed_values (project_id, form_id, field_id, epoch, currency, n, record_id)
    WHERE currency IS NOT NULL;

CREATE INDEX IF NOT EXISTS idx_form_typed_values_base_currency
    ON form_typed_values (project_id, form_id, field_id, epoch, base_currency, n2, record_id)
    WHERE base_currency IS NOT NULL;

CREATE INDEX IF NOT EXISTS idx_form_typed_values_start_date
    ON form_typed_values (project_id, form_id, field_id, epoch, start_date, end_date, record_id)
    WHERE start_date IS NOT NULL;

CREATE INDEX IF NOT EXISTS idx_form_typed_values_start_ts
    ON form_typed_values (project_id, form_id, field_id, epoch, start_ts, end_ts, record_id)
    WHERE start_ts IS NOT NULL;

CREATE INDEX IF NOT EXISTS idx_form_typed_values_date_span
    ON form_typed_values USING GIST (date_span)
    WHERE date_span IS NOT NULL;

CREATE INDEX IF NOT EXISTS idx_form_typed_values_ts_span
    ON form_typed_values USING GIST (ts_span)
    WHERE ts_span IS NOT NULL;

CREATE INDEX IF NOT EXISTS idx_form_typed_values_num_span
    ON form_typed_values USING GIST (num_span)
    WHERE num_span IS NOT NULL;

-- 4. Multi-value / hierarchical tree membership closure (one row per (node, ancestor)).
CREATE TABLE IF NOT EXISTS form_typed_members (
    workspace_id UUID NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    project_id UUID NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    form_id UUID NOT NULL,
    record_id UUID NOT NULL,
    field_id TEXT NOT NULL,
    epoch INTEGER NOT NULL DEFAULT 1 CHECK (epoch >= 1),
    tree_key TEXT NOT NULL,
    tree_version TEXT NOT NULL,
    node_id TEXT NOT NULL,
    ancestor_id TEXT NOT NULL,
    depth INTEGER NOT NULL DEFAULT 0 CHECK (depth >= 0),
    PRIMARY KEY (record_id, field_id, epoch, tree_version, node_id, ancestor_id),
    CONSTRAINT fk_form_typed_members_record
        FOREIGN KEY (record_id, form_id, workspace_id, project_id)
        REFERENCES form_records (id, form_id, workspace_id, project_id)
        ON DELETE CASCADE
);

CREATE INDEX IF NOT EXISTS idx_form_typed_members_ancestor
    ON form_typed_members (project_id, form_id, field_id, epoch, tree_version, ancestor_id, depth, record_id);

CREATE INDEX IF NOT EXISTS idx_form_typed_members_node
    ON form_typed_members (project_id, form_id, field_id, epoch, tree_version, node_id, record_id);

-- 5. Geometry bounding-box table (always present) + optional PostGIS spatial table when PostGIS is available.
CREATE TABLE IF NOT EXISTS form_typed_geometry_bbox (
    workspace_id UUID NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    project_id UUID NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    form_id UUID NOT NULL,
    record_id UUID NOT NULL,
    field_id TEXT NOT NULL,
    epoch INTEGER NOT NULL DEFAULT 1 CHECK (epoch >= 1),
    shape TEXT NOT NULL CHECK (shape IN ('Point', 'LineString', 'Polygon', 'MultiPolygon')),
    min_lon DOUBLE PRECISION NOT NULL,
    min_lat DOUBLE PRECISION NOT NULL,
    max_lon DOUBLE PRECISION NOT NULL,
    max_lat DOUBLE PRECISION NOT NULL,
    geojson JSONB NOT NULL,
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (record_id, field_id, epoch),
    CONSTRAINT fk_form_typed_geometry_bbox_record
        FOREIGN KEY (record_id, form_id, workspace_id, project_id)
        REFERENCES form_records (id, form_id, workspace_id, project_id)
        ON DELETE CASCADE
);

CREATE INDEX IF NOT EXISTS idx_form_typed_geometry_bbox_lookup
    ON form_typed_geometry_bbox (project_id, form_id, field_id, epoch, min_lon, max_lon, min_lat, max_lat);

DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_available_extensions WHERE name = 'postgis') THEN
        CREATE EXTENSION IF NOT EXISTS postgis;
        CREATE TABLE IF NOT EXISTS form_typed_geometry (
            workspace_id UUID NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
            project_id UUID NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
            form_id UUID NOT NULL,
            record_id UUID NOT NULL,
            field_id TEXT NOT NULL,
            epoch INTEGER NOT NULL DEFAULT 1 CHECK (epoch >= 1),
            geom geometry(Geometry, 4326) NOT NULL,
            bbox BOX2D,
            updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
            PRIMARY KEY (record_id, field_id, epoch),
            CONSTRAINT fk_form_typed_geometry_record
                FOREIGN KEY (record_id, form_id, workspace_id, project_id)
                REFERENCES form_records (id, form_id, workspace_id, project_id)
                ON DELETE CASCADE
        );
        CREATE INDEX IF NOT EXISTS idx_form_typed_geometry_gist
            ON form_typed_geometry USING GIST (geom);
        CREATE INDEX IF NOT EXISTS idx_form_typed_geometry_scope
            ON form_typed_geometry (project_id, form_id, field_id, epoch, record_id);
    END IF;
END $$;

-- 6. Controlled business migrations (schema field type conversion, preview, approval, apply).
CREATE TABLE IF NOT EXISTS form_business_migrations (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    workspace_id UUID NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    project_id UUID NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    form_id UUID NOT NULL,
    source_schema_version INTEGER NOT NULL,
    target_schema_version INTEGER,
    mapping JSONB NOT NULL,
    preview_digest TEXT NOT NULL,
    sample_report JSONB NOT NULL DEFAULT '{}'::jsonb,
    compensation_policy TEXT NOT NULL DEFAULT 'readonly_fallback'
        CHECK (compensation_policy IN ('readonly_fallback', 'abort_on_error', 'quarantine')),
    status TEXT NOT NULL DEFAULT 'previewed'
        CHECK (status IN ('previewed', 'approved', 'applied', 'failed', 'cancelled')),
    approved_by UUID REFERENCES users(id) ON DELETE SET NULL,
    approved_at TIMESTAMPTZ,
    applied_by UUID REFERENCES users(id) ON DELETE SET NULL,
    applied_at TIMESTAMPTZ,
    created_by UUID REFERENCES users(id) ON DELETE SET NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    CONSTRAINT fk_form_business_migrations_form
        FOREIGN KEY (form_id, workspace_id, project_id)
        REFERENCES project_forms (id, workspace_id, project_id)
        ON DELETE CASCADE
);

CREATE INDEX IF NOT EXISTS idx_form_business_migrations_form
    ON form_business_migrations (form_id, created_at DESC);

-- 7. Extend sv_form_unique_key so coded_value, resource, and external_reference deduplicate strictly
--    on canonical business identity rather than display labels or raw JSON text.
CREATE OR REPLACE FUNCTION sv_form_unique_key(row_id uuid, data jsonb, parts jsonb)
RETURNS jsonb LANGUAGE sql STABLE AS $$
    SELECT jsonb_agg(
        CASE
            WHEN part ? 'relation' THEN
                (SELECT to_jsonb(l.target_id) FROM form_record_links l
                 WHERE l.source_record_id = row_id AND l.field_id = part->>'relation')
            WHEN part->>'type' IN ('number', 'amount') THEN
                to_jsonb((data->(part->>'key')->>'decimal')::numeric)
            WHEN part->>'type' = 'coded_value' THEN
                CASE WHEN data->(part->>'key') IS NULL OR jsonb_typeof(data->(part->>'key')) <> 'object'
                    THEN NULL::jsonb
                    ELSE jsonb_build_array(
                        data->(part->>'key')->>'system',
                        data->(part->>'key')->>'version',
                        data->(part->>'key')->>'code'
                    )
                END
            WHEN part->>'type' = 'resource' THEN
                CASE WHEN data->(part->>'key') IS NULL OR jsonb_typeof(data->(part->>'key')) <> 'object'
                    THEN NULL::jsonb
                    ELSE jsonb_build_array(
                        data->(part->>'key')->>'pool',
                        data->(part->>'key')->>'resource_id'
                    )
                END
            WHEN part->>'type' = 'external_reference' THEN
                CASE WHEN data->(part->>'key') IS NULL OR jsonb_typeof(data->(part->>'key')) <> 'object'
                    THEN NULL::jsonb
                    ELSE jsonb_build_array(
                        data->(part->>'key')->>'connection',
                        data->(part->>'key')->>'kind',
                        data->(part->>'key')->>'external_id'
                    )
                END
            ELSE data->(part->>'key')
        END
        ORDER BY ordinal
    )
    FROM jsonb_array_elements(parts) WITH ORDINALITY AS p(part, ordinal)
$$;
