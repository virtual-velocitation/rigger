# 219: A container runtime that does not answer stops a gate with its reason

## Goal

On 29 December the machine's podman service stopped answering. Three test gates of two fleets
had each started their test containers at the same moment, about ten starts within two minutes.
Every gate that ran afterwards waited on `podman ps` without end, both fleets stood still for
over an hour, and `rigger status` said nothing needed a person. After the service came back its
socket file was missing for four hours: the gate script found no socket and said nothing, and
every test that needs a container skipped and counted as green in every gate of both fleets. A
gate that meets a container runtime that does not answer, or one that is installed and cannot be
reached, ends within a minute saying so, the run is held for it without any piece being charged,
and test containers are not all started at once.

## What exists today

- The gates source `.rigger/gates/container-env.sh` first (`.rigger/gates/test.sh:16`,
  `.rigger/gates/mutation.sh:197`, `.rigger/workflow.yml:153`). It lists and removes leftover
  test containers through the runtime's CLI with no time limit (`container-env.sh:50`, `:56`).
  Its tests drive it with a stand-in `podman` (`tests/principle_gates_wiring.rs:700-930`).
- When the script finds no socket it sets nothing and prints nothing (`container-env.sh:40`),
  and a test that needs a container passes as skipped when no runtime is reachable
  (`tests/common/fixtures/kurrentdb.rs:111-120`). That is how a machine with no runtime at all
  runs the suite, and it stays so.
- A gate has no time limit of its own: the runner waits for the command
  (`crates/rigger-gates-shell/src/gate.rs:546`), inside one of the machine's four build slots.
  A test binary is ended after an hour by the test runner (`.cargo/pidns-runner.sh:148`).
- A red gate whose output matches the infrastructure pattern is rerun without charging the piece,
  and the run is held when it stays red (`crates/rigger-domain/src/failure.rs:255-262`,
  `crates/rigger-conductor/src/conductor/faults.rs:453-480`). Only output text decides it.
- A red post-merge gate drops that class and is charged to the piece as a conflict
  (`crates/rigger-conductor/src/conductor.rs:5429`, `:6174`).
- One fixture starts every test container (`tests/common/fixtures/kurrentdb.rs`). Each call
  starts its own, and one `cargo test --workspace` starts sixteen, fourteen of them from one test
  binary whose tests run side by side. Nothing limits how many start at once.
- Locks shared by every clone on a machine exist for the build slots
  (`crates/rigger-process/src/budget.rs`). The test runner gives tests their own temporary
  directory (`.cargo/pidns-runner.sh:42`), so a lock a fixture takes must name its directory.

## Constraints

- No event type, command or flag is added, and a gate gets no time limit of its own here.
- The reason a gate gives is one line that names the runtime and says it did not answer, and it
  reads as an infrastructure cause by the pattern that exists.
- A runtime that answers slowly but within the limit changes nothing. The limit is one value with
  a default, set where the leftover age is set today.
- The limit is for the gate script's own calls to the runtime, its listing and each removal, made
  before the gate's tests start. Nothing a test does with a container is given a limit here.
- A test that needs a container still gets its own container and still removes it.
- A machine with no container runtime installed still passes its gates with those tests skipped.
- The mechanism is the builder's.

## Done when

The three pieces can be built side by side.

- [ ] A gate whose container runtime does not answer the gate script's calls, or is installed
  with nothing for a test to reach it by, ends within a minute with one line naming the runtime,
  before any test starts. That failure is rerun and then holds the run as an infrastructure
  cause, charging no piece.
- [ ] A post-merge gate that is red for an infrastructure cause is not charged to the piece as a
  conflict: it is rerun and holds the run as any other gate's is.
- [ ] Test containers are started one at a time across the whole machine, whichever clone, gate
  or test binary starts them, and a test that waits for its turn does not fail for the wait.

## Out

- A time limit for a gate, and telling a person that a gate has run for a long time.
- Showing a hold for the orchestrator in `rigger status`.
- Why podman stopped answering.
- A runtime that stops answering while a test is using a container: that test binary is ended by
  the test runner's own limit, as today, and the next gate meets the runtime at its first call.
- Sharing one container between tests.
