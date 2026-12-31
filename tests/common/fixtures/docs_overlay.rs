//! Docs-overlay fixtures: what a project's `.rigger/docs-overlay.yml` installs into the registry
//! skills it carries a fact for.

/// `skill`, a rendered `planning-a-spec`, with `list` - a project's constraint block - set
/// between step 6 and step 7: the skill an install carrying that list holds.
pub fn planning_skill_carrying(skill: &str, list: &str) -> String {
    skill.replacen("**7. ", &format!("{list}**7. "), 1)
}
