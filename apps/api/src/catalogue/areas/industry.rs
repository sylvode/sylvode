//! Catalogue entries of the `industry` router area (`router/industry.rs`).

use crate::catalogue::types::dsl::{Entry, Find, Get, Post, Project, Read, Write, bot};

#[rustfmt::skip]
pub static ENTRIES: &[Entry] = &[
    bot("industry.commands.read", Get, "/api/v1/projects/{project_id}/industry/commands/{idempotency_key}", Project(Find::Project("project_id")), Read).no_plugin(),
    bot("industry.profiles.read", Get, "/api/v1/projects/{project_id}/industry", Project(Find::Project("project_id")), Read).no_plugin(),
    bot("industry.requests.create", Post, "/api/v1/projects/{project_id}/industry/requests", Project(Find::Project("project_id")), Write).no_plugin(),
    bot("industry.requests.read/preview", Post, "/api/v1/projects/{project_id}/industry/preview", Project(Find::Project("project_id")), Read).no_plugin(),
];

#[cfg(test)]
mod tests {
    use super::ENTRIES;
    use crate::catalogue::bot_class_counts;
    use std::collections::BTreeMap;

    #[test]
    fn the_classes_of_the_area() {
        assert_eq!(
            bot_class_counts(ENTRIES),
            BTreeMap::from([("project-resolved", 4)]),
            "the classes of the industry routes changed"
        );
    }
}
