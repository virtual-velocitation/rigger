//! The review ceremony example of a sequence of steps in `docs/handbook/authoring-loops.md` is an
//! operator-copyable fragment, so it is spliced under a minimal workflow and run through the production
//! parser and `Validate::validate` to the five steps it declares; a page that drops the block fails.

use crate::common;

use common::fixtures::{
    agent_with_prompt, cfg_for, markdown_section as section, read_text as read, repeated_kind_steps,
};
use common::repo::repo_root;
use rigger::config_store::{parse_workflow, Validate};
use rigger::spec::fenced_code_lines;

/// The text of the handbook page `page`.
fn handbook_page(page: &str) -> String {
    read(&repo_root().join("docs").join("handbook").join(page))
}

/// The text `heading` opens on `page`, up to the next `## ` or `### ` heading.
fn under_heading<'a>(page: &'a str, heading: &str) -> &'a str {
    let whole = section(page, heading);
    let next = whole[heading.len()..].find("\n### ");
    next.map_or(whole, |at| &whole[..heading.len() + at])
}

/// The first fenced block of `text`, held to be a `yaml` block, without its fences.
fn yaml_block(text: &str) -> String {
    let mut fenced = text
        .lines()
        .zip(fenced_code_lines(text))
        .skip_while(|(_, inside)| !inside)
        .take_while(|(_, inside)| *inside)
        .map(|(line, _)| line);
    assert_eq!(
        fenced.next(),
        Some("```yaml"),
        "expected a fenced yaml block in:\n{text}"
    );
    let mut body: Vec<&str> = fenced.collect();
    body.pop();
    body.join("\n")
}

/// What opens the part of the review ceremony on a review run as steps, which the example follows.
const A_SEQUENCE_OF_STEPS: &str = "**A sequence of steps.**";

/// The heading of the section holding the example, in of `authoring-loops.md`.
const WHAT_RIGGER_PRESCRIBES: &str = "## What rigger prescribes";

/// The minimal workflow the ceremony example is spliced into: one stage, run by an agent the
/// example's panel also names.
const ONE_STAGE: &str = "stages:\n  s:\n    agent: a\n";

/// The adjudicator's persona: the verdict line a gating role's output ends with.
const ADJUDICATOR_BODY: &str = "End your output with the line {\"verdict\":\"approve\"}.";

#[test]
fn the_review_ceremony_example_validates_to_its_five_steps() {
    let text = handbook_page("authoring-loops.md");
    let prescribes = section(&text, WHAT_RIGGER_PRESCRIBES);
    let ceremony = under_heading(prescribes, "### The review ceremony");
    let (_, of_steps) = ceremony
        .split_once(A_SEQUENCE_OF_STEPS)
        .expect("the ceremony says how a review runs as steps");
    let example = yaml_block(of_steps);
    let workflow = format!("{example}\n{ONE_STAGE}");

    let mut cfg = cfg_for(&["a", "b", "c", "x"]);
    cfg.agents
        .insert("z".to_string(), agent_with_prompt("z", ADJUDICATOR_BODY));
    cfg.workflow = parse_workflow(&workflow).unwrap_or_else(|e| panic!("parse {workflow}: {e}"));
    if let Err(e) = cfg.validate() {
        panic!("validate {workflow}: {e}");
    }

    assert_eq!(
        cfg.workflow.defaults.review.steps(),
        repeated_kind_steps("c"),
        "the example declares lenses [a, b], adversary x, lenses [c], adversary x, adjudicator z, \
         in that order: {workflow}"
    );
}
