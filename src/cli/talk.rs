//! The acts by which the orchestrator of this clone takes part in what is said on the project's record,
//! `rigger say` and `rigger listen` (spec 223), and an agent of a run says something there and reads what is
//! said and decided about its piece's files (spec 225), as a command prints them and as the tools of `rigger mcp` answer them
//! ([`ThisSession`]).

use super::{listen, say, IfMoved};
use rigger::claude_typed::TypedInSession;
use rigger::listening::Asked;
use rigger::messages::{ClockTime, Saying, Talk};
use serde_json::Value;

/// What came of an act: the words it is told in, empty for nothing to tell, and the same as a program
/// reads it.
pub(super) struct Done {
    pub(super) words: String,
    pub(super) view: Value,
}

/// An act done, or why it was not.
pub(super) type Did = Result<Done, Box<dyn std::error::Error>>;

impl Done {
    /// Print it, as `json` or in words.
    pub(super) fn print(&self, json: bool) {
        if json {
            println!("{}", self.view);
        } else if !self.words.is_empty() {
            println!("{}", self.words);
        }
    }
}

/// The session this process serves the tools of `rigger mcp` to, in the clone it runs in. Each act finds the
/// clone's record anew, since a session outlives a move of it, and is refused where the record moved: what
/// a command says of that on stderr reaches no session.
pub(super) struct ThisSession {
    /// The spawn the server is bound to, whose session it then is: its process need not be told.
    pub(super) spawn: Option<String>,
}

impl Talk for ThisSession {
    fn say(&self, saying: &Saying) -> Result<Value, String> {
        view(say::send(saying, self.spawn.as_deref()))
    }

    fn pass_on(&self, at: Option<&ClockTime>, answers: Option<&str>) -> Result<Value, String> {
        match self.spawn {
            Some(_) => Err(say::NO_OWNERS_WORD.to_string()),
            None => view(say::pass_on(at, answers, TypedInSession::of_a_server)),
        }
    }

    fn listen(&self, asked: Asked) -> Result<Value, String> {
        view(listen::act(asked, IfMoved::Refuse))
    }

    fn untold(&self) -> Result<String, String> {
        let did = say::read(self.spawn.as_deref(), TypedInSession::of_a_server);
        did.map(|done| done.words).map_err(|e| e.to_string())
    }
}

/// What `did` answers a program.
fn view(did: Did) -> Result<Value, String> {
    did.map(|done| done.view).map_err(|e| e.to_string())
}
