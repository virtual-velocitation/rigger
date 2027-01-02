//! A live rigger stdio session over a project (`rigger mcp`, `rigger mcp --spawn`), shared by
//! every suite that drives an MCP server through the real subprocess.

use std::collections::VecDeque;
use std::path::Path;
use std::sync::mpsc::{channel, Receiver};
use std::time::{Duration, Instant};

/// A live rigger stdio session over `root`: one request in, one JSON-RPC response line out - a
/// live round trip through the real subprocess, not a batch of requests read back after the
/// process exits. What the server sends unasked is kept apart from its responses
/// ([`pushed_within`](Self::pushed_within)).
pub struct McpSession {
    child: std::process::Child,
    stdin: Option<std::process::ChildStdin>,
    /// Each line the server sends, as it comes.
    lines: Receiver<String>,
    /// The notifications the server sent that no caller took yet, oldest first.
    unasked: VecDeque<serde_json::Value>,
    next_id: i64,
}

impl McpSession {
    pub fn start(root: &Path) -> Self {
        McpSession::start_with(root, &["mcp"])
    }

    /// A rigger stdio session over `rigger <args>` in `root`, built as every short-lived
    /// integration invocation is ([`super::cli::rigger_command`]): no dash, and the instance
    /// registry isolated under `root`.
    pub fn start_with(root: &Path, args: &[&str]) -> Self {
        McpSession::from_command(super::cli::rigger_command(root, args, &[], root))
    }

    /// A rigger stdio session over the already-built `cmd`, its three standard streams piped.
    pub fn from_command(mut cmd: std::process::Command) -> Self {
        use std::io::BufRead;
        use std::process::Stdio;

        let mut child = cmd
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn a rigger stdio session");
        let stdin = child.stdin.take();
        let mut stdout = std::io::BufReader::new(child.stdout.take().unwrap());
        let (line_read, lines) = channel();
        std::thread::spawn(move || loop {
            let mut line = String::new();
            let read = stdout.read_line(&mut line).expect("a line of text");
            if read == 0 || line_read.send(line).is_err() {
                return;
            }
        });
        McpSession {
            child,
            stdin,
            lines,
            unasked: VecDeque::new(),
            next_id: 0,
        }
    }

    /// The session process's id.
    pub fn id(&self) -> u32 {
        self.child.id()
    }

    /// Write one raw `line` and read back the one response line it gets (`why` names the
    /// expectation when none comes).
    pub fn exchange(&mut self, line: &str, why: &str) -> String {
        self.send(line);
        loop {
            let line = self.lines.recv().expect(why);
            match notification(&line) {
                Some(unasked) => self.unasked.push_back(unasked),
                None => return line,
            }
        }
    }

    /// Write one raw `line`, which gets no response.
    fn send(&mut self, line: &str) {
        use std::io::Write;

        let stdin = self
            .stdin
            .as_mut()
            .expect("the session's stdin is still open");
        writeln!(stdin, "{line}").unwrap();
        stdin.flush().unwrap();
    }

    /// The next notification the server sends unasked, `None` where none comes within `bound`.
    pub fn pushed_within(&mut self, bound: Duration) -> Option<serde_json::Value> {
        self.unasked.pop_front().or_else(|| {
            let line = self.lines.recv_timeout(bound).ok()?;
            Some(notification(&line).unwrap_or_else(|| panic!("a response to nothing: {line:?}")))
        })
    }

    /// One JSON-RPC `method` call with `params`, answered by exactly one JSON response line.
    pub fn call(&mut self, method: &str, params: serde_json::Value) -> serde_json::Value {
        self.next_id += 1;
        let req = serde_json::json!({
            "jsonrpc": "2.0", "id": self.next_id, "method": method, "params": params
        });
        let line = self.exchange(&req.to_string(), "the rigger stdio session must answer");
        serde_json::from_str(&line)
            .unwrap_or_else(|e| panic!("not one JSON-RPC response line ({e}): {line:?}"))
    }

    /// The advertised tool names, from `tools/list`.
    pub fn tool_names(&mut self) -> Vec<String> {
        let list = self.call("tools/list", serde_json::json!({}));
        list["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().unwrap().to_string())
            .collect()
    }

    /// `rigger_peers` over `files` (empty = all): each call reads the store afresh from the run's
    /// boundary (spec 101), so the first call already sees every decision recorded before it that is
    /// no obligation of the operator's, no question about a spec, no answer to one but a line of the owner's passed on, and no
    /// claim on one.
    pub fn peers(&mut self, files: &[&str]) -> serde_json::Value {
        self.tool_call("rigger_peers", serde_json::json!({ "files": files }))
    }

    /// One `tools/call` of tool `name` with `arguments`: the whole JSON-RPC response.
    pub fn tool_call(&mut self, name: &str, arguments: serde_json::Value) -> serde_json::Value {
        self.call(
            "tools/call",
            serde_json::json!({"name": name, "arguments": arguments}),
        )
    }

    /// The structured answer of one `rigger_graph` tool call with `arguments`.
    pub fn graph_tool(&mut self, arguments: serde_json::Value) -> serde_json::Value {
        self.tool_call("rigger_graph", arguments)["result"]["structuredContent"].clone()
    }

    /// The site object the `rigger_graph` `show` of `id` answers ([`graph_tool`](Self::graph_tool)).
    pub fn shown_site(&mut self, id: &str) -> serde_json::Value {
        self.graph_tool(serde_json::json!({"show": id}))["site"].clone()
    }

    /// The `rigger_graph` `around` answer of `seed` at depth 1 ([`graph_tool`](Self::graph_tool)).
    pub fn around_answer(&mut self, seed: &str) -> serde_json::Value {
        self.graph_tool(serde_json::json!({"around": seed, "depth": 1}))
    }

    /// The `initialize` handshake a well-behaved MCP client performs first, once per session;
    /// it must succeed.
    pub fn initialize(&mut self) {
        let init = self.initialize_as("rigger-stdio-session-test");
        assert!(
            init.get("result").is_some(),
            "initialize must succeed; got {init}"
        );
    }

    /// What `initialize` answers a client that names itself `client`.
    pub fn initialize_as(&mut self, client: &str) -> serde_json::Value {
        self.call(
            "initialize",
            serde_json::json!({
                "protocolVersion": "2024-11-05",
                "capabilities": {},
                "clientInfo": {"name": client, "version": "0.0.0"},
            }),
        )
    }

    /// Say that the client is ready, the notification that ends the handshake.
    pub fn initialized(&mut self) {
        self.send(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#);
    }

    /// End the session's own child by its handle, drain its stderr, wait it, and panic naming
    /// `why` and that stderr.
    pub fn fail(&mut self, why: &str) -> ! {
        use std::io::Read;

        let _ = self.child.kill();
        let mut err = String::new();
        if let Some(mut stderr) = self.child.stderr.take() {
            let _ = stderr.read_to_string(&mut err);
        }
        let _ = self.child.wait();
        panic!("{why}; stderr:\n{err}");
    }

    /// Close stdin: the EOF that lets `mcpserver::Server::run`'s read loop finish and the process
    /// exit, exactly like the shim closing its side of the pipe.
    pub fn close(&mut self) {
        drop(self.stdin.take());
    }

    /// [`close`](Self::close) the session and collect the exit.
    pub fn finish(mut self) -> std::process::Output {
        self.close();
        self.child
            .wait_with_output()
            .expect("the rigger stdio session must exit")
    }

    /// [`finish`](Self::finish) the session within `bound`: a session still running past it is
    /// ended by [`fail`](Self::fail), so a wait that never ends fails its test instead of hanging
    /// it.
    pub fn finish_within(mut self, bound: Duration) -> std::process::Output {
        self.close();
        let deadline = Instant::now() + bound;
        while matches!(self.child.try_wait(), Ok(None)) {
            if Instant::now() >= deadline {
                self.fail("the rigger stdio session outlived its close");
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        self.child
            .wait_with_output()
            .expect("the rigger stdio session must exit")
    }

    /// [`finish`](Self::finish) the session and insist it exited cleanly.
    pub fn finish_cleanly(self) {
        let out = self.finish();
        assert!(
            out.status.success(),
            "the rigger stdio session exits cleanly; stderr:\n{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
}

/// What `line` notifies of, `None` where it is a response, or is no JSON: a response names no method.
fn notification(line: &str) -> Option<serde_json::Value> {
    let sent: serde_json::Value = serde_json::from_str(line).ok()?;
    sent.get("method").is_some().then_some(sent)
}

/// The node ids of a `rigger_graph` `around` answer ([`McpSession::graph_tool`]), in the order
/// it lists its nodes.
pub fn node_ids(answer: &serde_json::Value) -> Vec<&str> {
    (answer["nodes"].as_array().into_iter().flatten())
        .filter_map(|n| n["id"].as_str())
        .collect()
}

/// What [`peer_surfaces`] returns when both surfaces list exactly `lines`.
pub fn peer_listing(lines: &[&str]) -> (String, serde_json::Value) {
    (
        lines.iter().map(|line| format!("{line}\n")).collect(),
        serde_json::json!({ "records": lines }),
    )
}

/// The whole result of `rigger_messages`, which is text alone.
pub fn messages_given(session: &mut McpSession) -> serde_json::Value {
    session.tool_call("rigger_messages", serde_json::json!({}))["result"].clone()
}

/// The result of a tool whose answer is `text` alone.
pub fn as_text(text: &str) -> serde_json::Value {
    serde_json::json!({"content": [{"type": "text", "text": text}]})
}

/// Both peer surfaces over `root`, scoped to `files` (empty = all): the stdout of `rigger peers`,
/// and the structured content of one `rigger_peers` call in a live [`McpSession`] that then exits
/// cleanly, read first.
pub fn peer_surfaces(root: &Path, files: &[&str]) -> (String, serde_json::Value) {
    let mut mcp = McpSession::start(root);
    let tool = mcp.peers(files)["result"]["structuredContent"].clone();
    mcp.finish_cleanly();
    let args = [&["peers"], files].concat();
    (super::cli::run_rigger_ok(root, &args), tool)
}
