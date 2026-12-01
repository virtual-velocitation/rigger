//! The one reader of the models the session host offers, as the host states them in its answer to
//! an `initialize` request, which makes no model call. Of each model it keeps the value, the
//! description and the effort levels; the rest of the answer carries account data, which no
//! result and no error of this module holds. `rigger run` reads them once as it starts, so a
//! planner is told what the host offers now.

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{
        host_model, host_models, host_models_answer, initialize_answer, ACCOUNT_TEXT,
    };
    use serde_json::{json, Value};

    /// Each model a host's answer names is read as its value, its description and its efforts, an
    /// absent or null description or effort list as empty, and one with no value is left out. An
    /// answer that leaves no model is an error. The host's account text, whichever other field
    /// or malformed one carries it, is in no output.
    #[test]
    fn a_models_value_description_and_efforts_are_read_and_no_account_text_is() {
        let no_models = || Err("it listed no models".to_string());
        let listed = |models: Value| initialize_answer(json!({ "models": models }));
        let error = json!({
            "type": "control_response",
            "response": { "subtype": "error", "request_id": "r1", "error": ACCOUNT_TEXT },
        });
        // (name, what the host printed, the models read)
        let rows = [
            ("a full answer", host_models_answer(), Ok(host_models())),
            (
                "a null effort list",
                listed(json!([{
                    "value": "model-a",
                    "description": "Any work",
                    "supportedEffortLevels": null,
                }])),
                Ok(vec![host_model("model-a", "Any work", &[])]),
            ),
            (
                "a null description, then a value alone",
                listed(json!([
                    { "value": "model-a", "description": null, "supportedEffortLevels": ["low"] },
                    { "value": "model-b" },
                ])),
                Ok(vec![
                    host_model("model-a", "", &["low"]),
                    host_model("model-b", "", &[]),
                ]),
            ),
            (
                "no value, a null one and an empty one, then a model",
                listed(json!([
                    { "description": "No value" },
                    { "value": null, "description": "A null value" },
                    { "value": "", "description": "An empty value" },
                    { "value": "model-a" },
                ])),
                Ok(vec![host_model("model-a", "", &[])]),
            ),
            (
                "account text in the other fields",
                initialize_answer(json!({
                    "models": [{
                        "value": "model-a",
                        "description": "Any work",
                        "supportedEffortLevels": ["low"],
                        "displayName": ACCOUNT_TEXT,
                        "resolvedModel": { "owner": ACCOUNT_TEXT },
                    }],
                    "commands": [{ "description": ACCOUNT_TEXT }],
                })),
                Ok(vec![host_model("model-a", "Any work", &["low"])]),
            ),
            (
                "lines before the answer and another answer after it",
                [
                    format!("Logged in as {ACCOUNT_TEXT}"),
                    r#"{"type":"system","subtype":"init"}"#.to_string(),
                    error.to_string(),
                    host_models_answer(),
                    listed(json!([{ "value": "model-c" }])),
                ]
                .join("\n"),
                Ok(host_models()),
            ),
            (
                "an answer with no models",
                initialize_answer(json!({})),
                no_models(),
            ),
            ("null models", listed(Value::Null), no_models()),
            ("an empty list", listed(json!([])), no_models()),
            (
                "only models with no value",
                listed(json!([{ "value": "" }, {}])),
                no_models(),
            ),
            (
                "account text for the models",
                listed(json!(ACCOUNT_TEXT)),
                no_models(),
            ),
            (
                "account text for a model",
                listed(json!([ACCOUNT_TEXT])),
                no_models(),
            ),
            (
                "account text for a model's efforts",
                listed(json!([{
                    "value": "model-a",
                    "supportedEffortLevels": ACCOUNT_TEXT,
                }])),
                no_models(),
            ),
            ("an error", error.to_string(), no_models()),
            (
                "a line of another type in the answer's shape",
                host_models_answer().replace("control_response", "control_request"),
                no_models(),
            ),
            ("nothing", String::new(), no_models()),
        ];
        for (name, printed, expected) in rows {
            let read = parse(&printed);
            assert_eq!(read, expected, "{name}");
            let output = format!("{read:?}");
            assert!(!output.contains(ACCOUNT_TEXT), "{name}: {output}");
        }
    }

    /// The read starts the host on the canary's arguments with no model, sends it the one
    /// `initialize` line and closes its input, which the stand-in waits for, so it answers well
    /// within the bound and reaches neither probe arm. Its errors name the binary: one that lists
    /// no models, and one that does not start.
    #[cfg(unix)]
    #[test]
    fn the_read_sends_one_initialize_line_and_its_errors_name_the_binary() {
        use crate::claude_version::READ_BOUND;
        use crate::test_support::{
            arms_claude, canary_argv, offer_host_models, probe_arms, recorded_argv,
        };
        for (name, offers) in [
            ("a host that lists its models", true),
            ("a host that answers nothing", false),
        ] {
            let fake = tempfile::tempdir().unwrap();
            let at = |file: &str| fake.path().join(file);
            let bin = arms_claude(fake.path(), &probe_arms("", ""));
            if offers {
                offer_host_models(fake.path());
            }
            let started = Instant::now();
            let models = read(&SessionHost::at(bin.clone()), READ_BOUND);
            assert!(started.elapsed() < Duration::from_secs(3), "{name}");
            let asked = at("models-argv").exists().then(|| {
                let first = std::fs::read_to_string(at("models-first")).unwrap();
                (recorded_argv(&at("models-argv")), first)
            });
            let line = "{\"type\":\"control_request\",\"request_id\":\"r1\",\
                        \"request\":{\"subtype\":\"initialize\"}}\n";
            assert_eq!(
                (models, asked),
                if offers {
                    (Ok(host_models()), Some((canary_argv(""), line.to_string())))
                } else {
                    let error = format!("the models read of `{bin}`: it listed no models");
                    (Err(error), None)
                },
                "{name}"
            );
            for log in ["auth-argv", "canary-argv", "canary-cwd", "canary-first"] {
                assert!(!at(log).exists(), "{name}: the read writes no {log}");
            }
        }
        let absent = tempfile::tempdir().unwrap();
        let bin = absent.path().join("claude");
        let bin = bin.to_str().unwrap();
        assert_eq!(
            read(&SessionHost::at(bin), READ_BOUND),
            Err(format!(
                "the models read of `{bin}`: {}",
                std::io::Error::from_raw_os_error(2)
            ))
        );
    }
}
