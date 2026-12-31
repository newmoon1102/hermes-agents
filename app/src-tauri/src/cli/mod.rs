//! Optional Claude Code CLI backend: spawn `claude -p` as a child process, feed the prompt on stdin,
//! parse its stream-json output into the same `AgentEvent`s the API backend emits.
//! The app never reads the CLI's credentials. Contract: outputs/T1-contract.md sections 3-5.

pub mod athena;
pub mod quota;
pub mod gate;
pub mod login;
pub mod record;
pub mod spawn;
pub mod stream;

pub use spawn::{check_batch_cwd, build_args, build_env, check, effective_mode, run_cli, CliOutcome, CliRun, app_note};
pub use gate::Gate;
pub use record::{run_cli_recorded, run_cli_message, CliMessage, CliEnv, RecordedRun};
pub use stream::CliParser;
