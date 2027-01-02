//! The frames a process host closes a spawn's task with, which the driver's tests and the binary's
//! periphery share, each filled from the driver's own texts.

use rigger_agent_host::prompt_surface::{
    CLI_PROGRESS_VERB, PROGRESS_FRAME, PROGRESS_LINE, STREAM_PROGRESS_VERB,
};
use rigger_domain::agent::SPAWN_PROGRESS_TOOL;
use rigger_domain::prompt_surface::fill;

/// The separator a process host's frame opens with, between a spawn's task and its progress line.
pub fn driver_separator() -> String {
    fill(PROGRESS_FRAME, &[("task", "")])
}

/// The frame a process host closes a spawn's task with: the [`driver_separator`], then the line
/// naming how the spawn records a progress line on that host, `report` its verb and that verb's
/// arguments only, since when to report is the communication built-in's.
pub fn progress_frame(report: &str) -> String {
    driver_separator() + &fill(PROGRESS_LINE, &[("report", report)])
}

/// The [`progress_frame`] the cli host closes spawn `id`'s task with: the `rigger progress`
/// command and its arguments.
pub fn cli_progress_frame(id: &str) -> String {
    progress_frame(&fill(CLI_PROGRESS_VERB, &[("id", id)]))
}

/// The [`progress_frame`] the headless host closes a launch's first user message with: the
/// progress tool and its one argument.
pub fn headless_progress_frame() -> String {
    progress_frame(&fill(
        STREAM_PROGRESS_VERB,
        &[("tool", SPAWN_PROGRESS_TOOL)],
    ))
}
