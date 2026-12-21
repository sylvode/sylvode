//! Re-export of industry domain route handlers behind `routes::industry` so router wiring obeys
//! the repository's `routes::<module>::<handler>` boundary convention.

pub use crate::industry::endpoints::{
    describe_project_industry, get_industry_command_receipt, preview_industry_action, request_industry_action,
};
