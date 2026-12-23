//! MCP tools for industry domain actions (`industry.{describe,preview,request}`) and
//! workspace package installation lifecycle (`installations.{preview,request,upgrade}`).

use serde::Deserialize;
use serde_json::{Value, json};

use crate::{
    client::SylvodeClient,
    protocol::{CallToolResult, ToolDefinition},
    tools::forms::drop_nulls,
};

fn pretty(value: &Value) -> String {
    serde_json::to_string_pretty(value).unwrap_or_default()
}

fn parse_input<T: for<'de> Deserialize<'de>>(args: Value) -> Result<T, CallToolResult> {
    serde_json::from_value(args).map_err(|err| CallToolResult::error(format!("Invalid input: {err}")))
}

pub fn describe_industry_tool() -> ToolDefinition {
    ToolDefinition {
        annotations: None,
        name: "industry.describe".to_string(),
        description: "Describe authorized industry profiles, actions, and dependency availability for a project."
            .to_string(),
        input_schema: json!({
            "type": "object",
            "properties": {
                "project_id": { "type": "string", "description": "Project UUID" },
                "form_id": { "type": "string", "description": "Optional form UUID filter" }
            },
            "required": ["project_id"],
            "additionalProperties": false
        }),
    }
}

pub async fn describe_industry(client: &SylvodeClient, args: Value) -> CallToolResult {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Input {
        project_id: String,
        form_id: Option<String>,
    }
    let input: Input = match parse_input(args) {
        Ok(i) => i,
        Err(e) => return e,
    };
    match client
        .describe_industry(&input.project_id, input.form_id.as_deref())
        .await
    {
        Ok(res) => CallToolResult::success(pretty(&res)),
        Err(err) => CallToolResult::error(err),
    }
}

pub fn preview_industry_tool() -> ToolDefinition {
    ToolDefinition {
        annotations: None,
        name: "industry.preview".to_string(),
        description: "Read-only dry-run simulation of a closed-set industry action returning a bound preview_digest."
            .to_string(),
        input_schema: json!({
            "type": "object",
            "properties": {
                "project_id": { "type": "string", "description": "Project UUID" },
                "profile": { "type": "string" },
                "action": { "type": "string" },
                "record_id": { "type": "string" },
                "expected_revision": { "type": "string" },
                "inputs": { "type": "object" }
            },
            "required": ["project_id", "profile", "action"],
            "additionalProperties": false
        }),
    }
}

pub async fn preview_industry(client: &SylvodeClient, args: Value) -> CallToolResult {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Input {
        project_id: String,
        profile: String,
        action: String,
        record_id: Option<String>,
        expected_revision: Option<String>,
        inputs: Option<Value>,
    }
    let input: Input = match parse_input(args) {
        Ok(i) => i,
        Err(e) => return e,
    };
    let body = drop_nulls(json!({
        "profile": input.profile,
        "action": input.action,
        "record_id": input.record_id,
        "expected_revision": input.expected_revision,
        "inputs": input.inputs,
    }));
    match client.preview_industry(&input.project_id, body).await {
        Ok(res) => CallToolResult::success(pretty(&res)),
        Err(err) => CallToolResult::error(err),
    }
}

pub fn request_industry_tool() -> ToolDefinition {
    ToolDefinition {
        annotations: None,
        name: "industry.request".to_string(),
        description: "Execute or queue a closed-set industry action bound to preview_digest and idempotency_key. \
Sensitive actions (posting, reversal, refund, release) create a pending human-approval request."
            .to_string(),
        input_schema: json!({
            "type": "object",
            "properties": {
                "project_id": { "type": "string", "description": "Project UUID" },
                "profile": { "type": "string" },
                "action": { "type": "string" },
                "record_id": { "type": "string" },
                "expected_revision": { "type": "string" },
                "inputs": { "type": "object" },
                "preview_digest": { "type": "string" },
                "idempotency_key": { "type": "string" }
            },
            "required": ["project_id", "profile", "action", "preview_digest", "idempotency_key"],
            "additionalProperties": false
        }),
    }
}

pub async fn request_industry(client: &SylvodeClient, args: Value) -> CallToolResult {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Input {
        project_id: String,
        profile: String,
        action: String,
        record_id: Option<String>,
        expected_revision: Option<String>,
        inputs: Option<Value>,
        preview_digest: String,
        idempotency_key: String,
    }
    let input: Input = match parse_input(args) {
        Ok(i) => i,
        Err(e) => return e,
    };
    let body = drop_nulls(json!({
        "profile": input.profile,
        "action": input.action,
        "record_id": input.record_id,
        "expected_revision": input.expected_revision,
        "inputs": input.inputs,
        "preview_digest": input.preview_digest,
        "idempotency_key": input.idempotency_key,
    }));
    match client.request_industry(&input.project_id, body).await {
        Ok(res) => CallToolResult::success(pretty(&res)),
        Err(err) => CallToolResult::error(err),
    }
}

pub fn preview_installation_tool() -> ToolDefinition {
    ToolDefinition {
        annotations: None,
        name: "installations.preview".to_string(),
        description:
            "Preview installing a signed .svpkg package into a workspace or project scope and obtain preview_digest."
                .to_string(),
        input_schema: json!({
            "type": "object",
            "properties": {
                "workspace_id": { "type": "string", "description": "Optional workspace UUID (defaults to configured workspace)" },
                "package_digest": { "type": "string" },
                "scope": { "type": "object" },
                "bind_map": { "type": "object" }
            },
            "required": ["package_digest", "scope"],
            "additionalProperties": false
        }),
    }
}

pub async fn preview_installation(client: &SylvodeClient, args: Value) -> CallToolResult {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Input {
        workspace_id: Option<String>,
        package_digest: String,
        scope: Value,
        bind_map: Option<Value>,
    }
    let input: Input = match parse_input(args) {
        Ok(i) => i,
        Err(e) => return e,
    };
    let body = drop_nulls(json!({
        "package_digest": input.package_digest,
        "scope": input.scope,
        "bind_map": input.bind_map,
    }));
    match client.preview_installation(input.workspace_id.as_deref(), body).await {
        Ok(res) => CallToolResult::success(pretty(&res)),
        Err(err) => CallToolResult::error(err),
    }
}

pub fn request_installation_tool() -> ToolDefinition {
    ToolDefinition {
        annotations: None,
        name: "installations.request".to_string(),
        description:
            "Submit a package installation request bound to package_digest, scope, bind_map, and preview_digest \
for human admin approval."
                .to_string(),
        input_schema: json!({
            "type": "object",
            "properties": {
                "workspace_id": { "type": "string" },
                "package_digest": { "type": "string" },
                "scope": { "type": "object" },
                "bind_map": { "type": "object" },
                "preview_digest": { "type": "string" }
            },
            "required": ["package_digest", "scope", "preview_digest"],
            "additionalProperties": false
        }),
    }
}

pub async fn request_installation(client: &SylvodeClient, args: Value) -> CallToolResult {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Input {
        workspace_id: Option<String>,
        package_digest: String,
        scope: Value,
        bind_map: Option<Value>,
        preview_digest: String,
    }
    let input: Input = match parse_input(args) {
        Ok(i) => i,
        Err(e) => return e,
    };
    let body = drop_nulls(json!({
        "package_digest": input.package_digest,
        "scope": input.scope,
        "bind_map": input.bind_map,
        "preview_digest": input.preview_digest,
    }));
    match client.request_installation(input.workspace_id.as_deref(), body).await {
        Ok(res) => CallToolResult::success(pretty(&res)),
        Err(err) => CallToolResult::error(err),
    }
}

pub fn upgrade_installation_tool() -> ToolDefinition {
    ToolDefinition {
        annotations: None,
        name: "installations.upgrade".to_string(),
        description: "Request a new generation upgrade for an existing package installation bound to preview_digest."
            .to_string(),
        input_schema: json!({
            "type": "object",
            "properties": {
                "installation_id": { "type": "string", "description": "Installation UUID" },
                "package_digest": { "type": "string" },
                "bind_map": { "type": "object" },
                "preview_digest": { "type": "string" }
            },
            "required": ["installation_id", "package_digest", "preview_digest"],
            "additionalProperties": false
        }),
    }
}

pub async fn upgrade_installation(client: &SylvodeClient, args: Value) -> CallToolResult {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Input {
        installation_id: String,
        package_digest: String,
        bind_map: Option<Value>,
        preview_digest: String,
    }
    let input: Input = match parse_input(args) {
        Ok(i) => i,
        Err(e) => return e,
    };
    let body = drop_nulls(json!({
        "package_digest": input.package_digest,
        "bind_map": input.bind_map,
        "preview_digest": input.preview_digest,
    }));
    match client.upgrade_installation(&input.installation_id, body).await {
        Ok(res) => CallToolResult::success(pretty(&res)),
        Err(err) => CallToolResult::error(err),
    }
}
