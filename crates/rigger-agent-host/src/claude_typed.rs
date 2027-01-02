//! The one reader of the lines a person typed in a session of Claude Code (spec 227), the
//! [`TypedLines`] of the host that records who began each turn. It keeps a log of each session, a row to a
//! line, at `projects/<project>/<session id>.jsonl` in its config directory, which the session's model
//! writes none of. A row holds a line a person typed where its `origin` is of the kind `human`: a row of the
//! type `user`, or, for one typed while the seat was at work, an attachment that queued it. Its `turnOrigin`
//! says no such thing: it also stands on the model's own account of a compacted session.
//!
//! It is the one reader of which session a process is of, too ([`TypedInSession::session`]): a command by its
//! environment, a server by its host's own file, and a hook by its payload (spec 245).

use std::fs::File;
use std::io::{BufRead, BufReader, ErrorKind};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use rigger_domain::eventstore::from_rfc3339;
use rigger_domain::messages::{TypedLine, TypedLines};
use rigger_os::home::non_empty;
use rigger_os::os_process;
use serde_json::Value;
use time::{OffsetDateTime, UtcOffset};

/// The variable Claude Code names its config directory by, `.claude` in the home where it is unset.
const CONFIG_ENV: &str = "CLAUDE_CONFIG_DIR";

/// The variable Claude Code names the session by to what it starts in one.
pub const SESSION_ENV: &str = "CLAUDE_CODE_SESSION_ID";

/// Why no line is known to be a person's: no session is named, no log of it stands, or none of its turns
/// is marked with who began it.
const NOT_RECORDED: &str =
    "rigger finds no record by this session's host of who began each turn, so it \
     knows no line in it as a person's; it reads the one Claude Code keeps";

/// The lines a person typed in one session.
pub struct TypedInSession {
    /// Claude Code's config directory.
    config: Option<PathBuf>,
    /// The session's id, `None` where the host names none.
    session: Option<String>,
}

impl TypedInSession {
    /// Those of the session this process is a command of, by the id the host put in its environment as it
    /// started it.
    pub fn of_a_command() -> Self {
        let session = non_empty(std::env::var_os(SESSION_ENV));
        Self {
            config: config_dir(),
            session: session.and_then(|id| id.into_string().ok()),
        }
    }

    /// Those of the session this process is an MCP server of. Such a server goes on running as its host
    /// begins another session, on `/clear` say, and its environment still names the one it was started in, so
    /// the session is the one the host, its parent, says it is in now.
    pub fn of_a_server() -> Self {
        let config = config_dir();
        let host = os_process::parent(std::process::id());
        let session = config
            .as_deref()
            .zip(host)
            .and_then(|(config, host)| session_of(config, host));
        Self { config, session }
    }

    /// Those of the session whose tool call the payload `payload` of a hook describes, by the id the host
    /// names it by there.
    pub fn of_a_hook(payload: &Value) -> Self {
        let session = payload["session_id"].as_str().filter(|id| !id.is_empty());
        Self {
            config: config_dir(),
            session: session.map(String::from),
        }
    }

    /// The id the host names the session by, `None` where it names none.
    pub fn session(&self) -> Option<&str> {
        self.session.as_deref()
    }
}

impl TypedLines for TypedInSession {
    fn typed(&self) -> Result<Vec<TypedLine>, String> {
        let (Some(config), Some(session)) = (&self.config, &self.session) else {
            return Err(NOT_RECORDED.to_string());
        };
        typed_in(config, session)
    }
}

/// Claude Code's config directory, `None` where no home is known either.
fn config_dir() -> Option<PathBuf> {
    let home = || Some(PathBuf::from(rigger_os::home_dir()?).join(".claude"));
    let named = non_empty(std::env::var_os(CONFIG_ENV)).map(PathBuf::from);
    named.or_else(home)
}

/// The session the host process `host` says it is in now, in the file it keeps of itself under `config`.
fn session_of(config: &Path, host: u32) -> Option<String> {
    let of_the_host = config.join("sessions").join(format!("{host}.json"));
    let says: Value = serde_json::from_slice(&std::fs::read(of_the_host).ok()?).ok()?;
    Some(says["sessionId"].as_str()?.to_string())
}

/// The lines a person typed in `session`, as the host whose config directory is `config` logged them.
fn typed_in(config: &Path, session: &str) -> Result<Vec<TypedLine>, String> {
    let mut lines = Vec::new();
    let mut marked = false;
    for log in logs_of(config, session)? {
        let unread = |e: std::io::Error| format!("{}: {e}", log.display());
        for row in BufReader::new(File::open(&log).map_err(unread)?).split(b'\n') {
            let row = row.map_err(unread)?;
            // A log may run to hundreds of megabytes, so only a row that may be marked is read as JSON; one
            // that is none, as a row still being written is, is passed over.
            let row = std::str::from_utf8(&row).unwrap_or_default();
            let Some(row) = (row.contains("rigin\""))
                .then(|| serde_json::from_str::<Value>(row).ok())
                .flatten()
            else {
                continue;
            };
            let attached = &row["attachment"];
            let (origin, content) = match (row["type"].as_str(), attached["type"].as_str()) {
                (Some("user"), _) => (&row["origin"], &row["message"]["content"]),
                (Some("attachment"), Some("queued_command")) => {
                    (&attached["origin"], &attached["prompt"])
                }
                _ => continue,
            };
            marked |= !origin.is_null() || !row["turnOrigin"].is_null();
            if origin["kind"] == "human" {
                let unnamed = || format!("{}: a person's line has no id or no time", log.display());
                lines.push(typed_line(&row, content).ok_or_else(unnamed)?);
            }
        }
    }
    match marked {
        true => Ok(lines),
        false => Err(NOT_RECORDED.to_string()),
    }
}

/// Each log of `session` under `config`, whichever project's directory holds it; none where there is none.
fn logs_of(config: &Path, session: &str) -> Result<Vec<PathBuf>, String> {
    let projects = config.join("projects");
    let unread = |e: std::io::Error| format!("{}: {e}", projects.display());
    let held = match std::fs::read_dir(&projects) {
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        held => held.map_err(unread)?,
    };
    let name = format!("{session}.jsonl");
    let logs = held.map(|project| Ok(project.map_err(unread)?.path().join(&name)));
    let stands = |log: &Result<PathBuf, String>| log.as_ref().map_or(true, |log| log.is_file());
    logs.filter(stands).collect()
}

/// The line the row `row` records a person typed as `content`; `None` where it has no id or no time.
fn typed_line(row: &Value, content: &Value) -> Option<TypedLine> {
    // A line typed while the seat was at work is written once the seat takes it up, minutes later maybe, and
    // such a row says when it was sent.
    let at = match row["sentAtMs"].as_u64() {
        Some(millis) => SystemTime::UNIX_EPOCH + Duration::from_millis(millis),
        None => from_rfc3339(row["timestamp"].as_str()?)?,
    };
    Some(TypedLine {
        id: row["uuid"].as_str()?.to_string(),
        text: words(content),
        at,
        clock: clock(at)?,
    })
}

/// `at` on this machine's own clock, in UTC where the machine names no zone; `None` where no clock shows it.
fn clock(at: SystemTime) -> Option<String> {
    let past = at.duration_since(SystemTime::UNIX_EPOCH).ok()?;
    let utc = OffsetDateTime::from_unix_timestamp(past.as_secs().try_into().ok()?).ok()?;
    let zone = UtcOffset::local_offset_at(utc).unwrap_or(UtcOffset::UTC);
    let local = utc.checked_to_offset(zone)?;
    let (hour, minute, second) = local.to_hms();
    let day = local.date();
    Some(format!("{day} {hour:02}:{minute:02}:{second:02}"))
}

/// The words of a row's `content`: a string, or a list of blocks, of which an image has none.
fn words(content: &Value) -> String {
    let texts = |blocks: &Vec<Value>| {
        let texts = blocks.iter().filter_map(|block| block["text"].as_str());
        texts.collect::<Vec<_>>().join("\n")
    };
    match content {
        Value::String(words) => words.clone(),
        content => content.as_array().map(texts).unwrap_or_default(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// A TIME NO CLOCK SHOWS, one before the epoch or past the year 9999, has no reading and stops nothing.
    #[test]
    fn a_time_no_clock_shows_has_no_reading() {
        let second = Duration::from_secs(1);
        let past_9999 = SystemTime::UNIX_EPOCH + Duration::from_secs(253_402_300_800);
        assert_eq!(clock(SystemTime::UNIX_EPOCH - second), None);
        assert_eq!(clock(past_9999), None);
    }

    /// A config directory whose project `p` holds `log` as the log of the session `s`.
    fn logged(log: &[u8]) -> tempfile::TempDir {
        let config = tempfile::tempdir().unwrap();
        let project = config.path().join("projects/p");
        std::fs::create_dir_all(&project).unwrap();
        std::fs::write(project.join("s.jsonl"), log).unwrap();
        config
    }

    /// Each line read from the log `rows` make: its id, its words and its milliseconds past the epoch.
    fn read(rows: &[Value]) -> Result<Vec<(String, String, u128)>, String> {
        let log: String = rows.iter().map(|row| format!("{row}\n")).collect();
        let config = logged(log.as_bytes());
        let typed = typed_in(config.path(), "s").map_err(|why| {
            let config = config.path().display().to_string();
            why.replace(&config, "<config>")
        })?;
        let millis = |at: SystemTime| at.duration_since(SystemTime::UNIX_EPOCH).unwrap();
        let read = typed.into_iter();
        Ok(read
            .map(|line| (line.id, line.text, millis(line.at).as_millis()))
            .collect())
    }

    /// The row of the type `user` with the keys `more` too.
    fn user(more: Value) -> Value {
        let mut row = json!({
            "type": "user", "uuid": "l", "timestamp": "1970-01-01T00:00:01.250Z",
            "message": {"role": "user", "content": "words"},
        });
        let more = more.as_object().unwrap().clone();
        row.as_object_mut().unwrap().extend(more);
        row
    }

    /// The row that queued `prompt`, typed or not as `origin` says.
    fn queued(type_: &str, origin: Value, prompt: Value) -> Value {
        json!({
            "type": "attachment", "uuid": "q", "timestamp": "1970-01-01T00:00:02Z",
            "attachment": {"type": type_, "origin": origin, "prompt": prompt},
        })
    }

    /// WHICH ROW HOLDS A LINE A PERSON TYPED: the one whose `origin` is of the kind `human`, of either shape,
    /// and no other, a compaction the host files under a person's turn included; its words as they stand,
    /// without an image beside them; and when it was sent where the row says so, else when it was written.
    #[test]
    fn a_line_is_a_persons_where_its_origin_says_so_and_nowhere_else() {
        let human = || json!({"kind": "human"});
        let one = |id: &str, text: &str, at: u128| vec![(id.to_string(), text.to_string(), at)];
        let blocks = json!([
            {"type": "text", "text": " a\n"},
            {"type": "image", "source": {}},
            {"type": "text", "text": "b"},
        ]);
        let of_blocks = json!({"origin": human(), "message": {"content": blocks.clone()}});
        let summary = json!({"origin": null, "turnOrigin": "human", "isCompactSummary": true});
        let other_offset = json!({"origin": human(), "timestamp": "1970-01-01T01:00:01+01:00"});
        for (row, typed) in [
            (user(json!({"origin": human()})), one("l", "words", 1_250)),
            (
                user(json!({"origin": human(), "sentAtMs": 7})),
                one("l", "words", 7),
            ),
            (user(other_offset), one("l", "words", 1_000)),
            (user(of_blocks), one("l", " a\n\nb", 1_250)),
            (
                queued("queued_command", human(), json!("then")),
                one("q", "then", 2_000),
            ),
            (
                queued("queued_command", human(), blocks),
                one("q", " a\n\nb", 2_000),
            ),
            (
                user(json!({"origin": human(), "message": {"content": [{"type": "image"}]}})),
                one("l", "", 1_250),
            ),
            (user(summary), vec![]),
            (user(json!({"origin": {"kind": "peer"}})), vec![]),
            (
                queued("queued_command", json!({"kind": "peer"}), json!("x")),
                vec![],
            ),
        ] {
            assert_eq!(read(std::slice::from_ref(&row)), Ok(typed), "{row}");
        }
    }

    /// A LOG THAT MARKS NOBODY says nothing of who typed what, and is refused as one that does not stand; a
    /// log is one where a single row is marked. A person's line of no id or no time is refused, never left out
    /// for an older one.
    #[test]
    fn a_log_that_marks_no_turn_is_refused_and_so_is_a_line_with_no_id_or_time() {
        let unmarked = || user(json!({}));
        let not_recorded = || Err(NOT_RECORDED.to_string());
        let other = queued("hook_success", json!({"kind": "human"}), json!("x"));
        assert_eq!(read(&[]), not_recorded());
        assert_eq!(read(&[unmarked(), other]), not_recorded());
        let marked = user(json!({"turnOrigin": "human"}));
        assert_eq!(read(&[unmarked(), marked]), Ok(vec![]));

        let human = json!({"kind": "human"});
        let log = Path::new("<config>").join("projects").join("p/s.jsonl");
        let why = format!("{}: a person's line has no id or no time", log.display());
        for lacks in [json!({"uuid": null}), json!({"timestamp": "soon"})] {
            let mut row = user(lacks);
            row["origin"] = human.clone();
            assert_eq!(
                read(&[user(json!({"origin": human})), row]),
                Err(why.clone())
            );
        }

        let config = tempfile::tempdir().unwrap();
        let typed = |session: &str| typed_in(config.path(), session).err();
        assert_eq!(typed("s"), Some(NOT_RECORDED.to_string()), "no project");
        std::fs::create_dir_all(config.path().join("projects/p")).unwrap();
        assert_eq!(typed("s"), Some(NOT_RECORDED.to_string()), "no log");
        for (config, session) in [(None, Some("s")), (Some(config.path()), None)] {
            let config = config.map(Path::to_path_buf);
            let session = session.map(String::from);
            let typed = TypedInSession { config, session }.typed();
            assert_eq!(typed, Err(NOT_RECORDED.to_string()));
        }
    }

    /// A ROW THAT IS NO JSON, one still being written or one of bytes that are no text, is passed over and
    /// the rows on either side of it are read.
    #[test]
    fn a_torn_row_is_passed_over() {
        let typed = |id: &str| user(json!({"uuid": id, "origin": {"kind": "human"}})).to_string();
        let torn = &typed("t")[..60];
        let log = [
            typed("a").as_bytes(),
            b"\n\xff\"origin\"\n",
            typed("b").as_bytes(),
            b"\n{\"origin\"",
            torn.as_bytes(),
        ]
        .concat();
        let config = logged(&log);
        let read = typed_in(config.path(), "s").unwrap();
        let ids: Vec<_> = read.iter().map(|line| &*line.id).collect();
        assert_eq!(ids, ["a", "b"]);
    }

    /// THE SESSION OF A HOOK'S CALL is the one its payload names, `None` for none, an empty one and one that
    /// is no text.
    #[test]
    fn the_session_of_a_hooks_call_is_the_one_its_payload_names() {
        for (payload, session) in [
            (json!({"session_id": "s-1"}), Some("s-1")),
            (json!({"session_id": ""}), None),
            (json!({"session_id": 7}), None),
            (json!({}), None),
        ] {
            let named = TypedInSession::of_a_hook(&payload);
            assert_eq!(named.session(), session, "{payload}");
        }
    }

    /// THE SESSION A HOST IS IN is the one its own file names, `None` where that does not stand or names none.
    #[test]
    fn the_session_of_a_host_is_the_one_its_own_file_names() {
        let config = tempfile::tempdir().unwrap();
        let sessions = config.path().join("sessions");
        std::fs::create_dir_all(&sessions).unwrap();
        for (host, says) in [
            (7, r#"{"pid":7,"sessionId":"s-7"}"#),
            (8, r#"{"pid":8}"#),
            (9, "{"),
        ] {
            std::fs::write(sessions.join(format!("{host}.json")), says).unwrap();
        }
        let named = [7, 8, 9, 10].map(|host| session_of(config.path(), host));
        assert_eq!(named, [Some("s-7".to_string()), None, None, None]);
    }
}
