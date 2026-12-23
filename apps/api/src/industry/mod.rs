//! Industry domain services (`D01–D12`) and closed-set transactional action dispatcher (`A08`).

pub mod calendar_schedule;
pub mod endpoints;
pub mod finance_inventory;
pub mod spatial_external;
pub mod units_catalog;

#[cfg(test)]
mod scenarios_tests;
#[cfg(test)]
mod tests;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use uuid::Uuid;

/// Static descriptor of one server-compiled industry action in the closed-set catalogue.
///
/// The dispatcher strictly resolves `(profile, action)` against this table and never interpolates
/// action names into SQL, URLs, or dynamic function names.
#[derive(Debug, Clone, Copy, Serialize)]
#[allow(clippy::struct_excessive_bools)]
pub struct ActionDescriptor {
    pub profile: &'static str,
    pub action: &'static str,
    pub service_id: &'static str,
    pub read_only: bool,
    pub destructive: bool,
    pub approval_required: bool,
    pub plugin_allowed: bool,
    pub description: &'static str,
}

/// Complete closed-set catalogue of server-compiled industry actions (`§5.1`, `§7.2`).
pub const ACTION_CATALOGUE: &[ActionDescriptor] = &[
    // D04 Scheduling / Resource Reservations
    ActionDescriptor {
        profile: "repair-schedule",
        action: "hold",
        service_id: "D04",
        read_only: false,
        destructive: false,
        approval_required: false,
        plugin_allowed: true,
        description: "Place a temporary capacity-checked hold on a resource window",
    },
    ActionDescriptor {
        profile: "repair-schedule",
        action: "confirm",
        service_id: "D04",
        read_only: false,
        destructive: false,
        approval_required: false,
        plugin_allowed: true,
        description: "Confirm a resource booking atomically with record transition",
    },
    ActionDescriptor {
        profile: "repair-schedule",
        action: "release",
        service_id: "D04",
        read_only: false,
        destructive: false,
        approval_required: false,
        plugin_allowed: true,
        description: "Idempotently release an active resource reservation",
    },
    ActionDescriptor {
        profile: "repair-schedule",
        action: "cancel",
        service_id: "D04",
        read_only: false,
        destructive: false,
        approval_required: false,
        plugin_allowed: true,
        description: "Idempotently cancel a resource reservation",
    },
    // D05 Finance & Journal Postings (Human approval required!)
    ActionDescriptor {
        profile: "finance-ledger",
        action: "post",
        service_id: "D05",
        read_only: false,
        destructive: false,
        approval_required: true,
        plugin_allowed: false,
        description: "Post an immutable balanced multi-currency journal entry",
    },
    ActionDescriptor {
        profile: "finance-ledger",
        action: "reverse",
        service_id: "D05",
        read_only: false,
        destructive: true,
        approval_required: true,
        plugin_allowed: false,
        description: "Create a linked mirror reversal for a posted journal group",
    },
    // D06 Inventory & Lots
    ActionDescriptor {
        profile: "inventory-control",
        action: "reserve",
        service_id: "D06",
        read_only: false,
        destructive: false,
        approval_required: false,
        plugin_allowed: true,
        description: "Reserve available stock under row lock",
    },
    ActionDescriptor {
        profile: "inventory-control",
        action: "release",
        service_id: "D06",
        read_only: false,
        destructive: false,
        approval_required: false,
        plugin_allowed: true,
        description: "Idempotently release previously reserved stock",
    },
    ActionDescriptor {
        profile: "inventory-control",
        action: "issue",
        service_id: "D06",
        read_only: false,
        destructive: false,
        approval_required: false,
        plugin_allowed: false,
        description: "Issue stock from on-hand balance with immutable movement ledger",
    },
    // D07 Payment Refund & Station Print
    ActionDescriptor {
        profile: "commerce-ops",
        action: "refund",
        service_id: "D07",
        read_only: false,
        destructive: true,
        approval_required: true,
        plugin_allowed: false,
        description: "Request a capped payment refund requiring human approval",
    },
    ActionDescriptor {
        profile: "restaurant-ops",
        action: "dispatch_print",
        service_id: "D07",
        read_only: false,
        destructive: false,
        approval_required: false,
        plugin_allowed: true,
        description: "Enqueue an idempotent station/kitchen print job",
    },
    // D10 Delivery Release & Acceptance
    ActionDescriptor {
        profile: "delivery-acceptance",
        action: "publish_release",
        service_id: "D10",
        read_only: false,
        destructive: false,
        approval_required: true,
        plugin_allowed: false,
        description: "Publish a customer delivery release revision requiring human approval",
    },
    // D12 Controlled Ticket Transition
    ActionDescriptor {
        profile: "service-sla",
        action: "resolve",
        service_id: "D12",
        read_only: false,
        destructive: false,
        approval_required: false,
        plugin_allowed: true,
        description: "Resolve a service ticket after validating required resolution fields",
    },
];

/// Looks up an action strictly inside the closed-set [`ACTION_CATALOGUE`].
#[must_use]
pub fn lookup_action(profile: &str, action: &str) -> Option<&'static ActionDescriptor> {
    ACTION_CATALOGUE
        .iter()
        .find(|d| d.profile == profile && d.action == action)
}

/// Computes a deterministic SHA-256 preview digest binding actor, project, profile, action,
/// `record_id`, `expected_revision`, inputs, and dependency versions (`§5.1`).
#[allow(clippy::too_many_arguments)]
#[must_use]
pub fn compute_action_preview_digest(
    actor_id: Uuid,
    project_id: Uuid,
    profile: &str,
    action: &str,
    record_id: Option<Uuid>,
    expected_revision: &str,
    inputs: &Value,
    dependency_versions: &Value,
) -> String {
    let canonical = serde_jcs::to_string(&json!({
        "actor_id": actor_id,
        "project_id": project_id,
        "profile": profile,
        "action": action,
        "record_id": record_id,
        "expected_revision": expected_revision,
        "inputs": inputs,
        "dependency_versions": dependency_versions,
    }))
    .unwrap_or_default();
    format!("sha256:{}", hex::encode(Sha256::digest(canonical.as_bytes())))
}

#[derive(Debug, Clone, Deserialize)]
pub struct IndustryDescribeQuery {
    #[serde(default)]
    pub form_id: Option<Uuid>,
}
