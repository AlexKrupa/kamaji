use clap::{Args, Parser, Subcommand};
use kamaji::{client, daemon, forge, job};

/// Claude Code gives the ID of the session to the commands of its agent.
const HARNESS_SESSION: &str = "CLAUDE_CODE_SESSION_ID";

fn harness_session() -> Option<String> {
    std::env::var(HARNESS_SESSION).ok()
}

#[derive(Parser)]
#[command(name = "kamaji", about = "The daemon, the forge checks, and the clients of kamaji")]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

/// Each command parses its own flags, because the skills and the tests compare the error texts.
#[derive(Subcommand)]
enum Commands {
    /// One check of the forge project or PRs of a repo.
    Check(Trailing),
    /// The daemon, which a client starts.
    Daemon,
    /// Save the watch of the session, remove the stop mark of the work, and exit: --session ID [--repo PATH] [--max-interval MINUTES] [--reset] [--review] [--pr NUMBER]... [--events KIND,KIND]
    Watch(Trailing),
    /// Wait for the events of the watches of the session and the work lines of its worktree, one JSON line each: --session ID --harness-pid PID [--inherit-watches] [--dir PATH].
    Wait(Trailing),
    /// End the watch of the session for the repo and role, and set the stop mark of the work: --session ID [--repo PATH] [--review] [--pr NUMBER]...
    Unwatch(Trailing),
    /// The daemon, the last forge round of each repo, and the watches.
    Status,
    /// The watches of the session, from the state files, one line each: --session ID.
    Watches(Trailing),
    /// Set the role of the worktree of the current folder: hub|mine|theirs|bot. With hub, --session ID [--manual] gives the session the hub watch.
    Role(Trailing),
    /// Set the work kind of the worktree of the current folder, one of the kinds of the config, and print the next phases: KIND [--session ID]. It opens a work again that `kamaji done` ended. Outside git, the work is of the session, by default the session of the harness. This also applies to `work`, `artifact`, and `done`.
    Kind(Trailing),
    /// Start a new work in the worktree of the current folder: [--ticket ID] [--title TICKET_TITLE] [--name TITLE] [--parent PATH] [--session ID]. Outside git, only --session has an effect. PATH is the worktree of the parent work. With no --parent, the new work has no parent, but a work that starts again on its only branch keeps its id and its parent.
    Work(Trailing),
    /// The open works of the repo of the current folder and their ended children, one line each with tabs: ID, PHASE, TITLE, BRANCHES, FILES. An empty field is `-`.
    Works,
    /// Send a text to the agents of other open works of the repo: WORK_ID|parent|children TEXT. Prints a line for each work with no running agent. The message waits there.
    Message(Trailing),
    /// Give the end of another work to the agent of the current folder, at once if the work ended already: WORK_ID.
    After(Trailing),
    /// End the active work of the current folder, which has nothing to merge, and give the result to its parent work and to each work that waits for it: RESULT [--session ID].
    Done(Trailing),
    /// Save the ticket of the work of the checked-out branch, or print its id with no arguments: [ID [--title TICKET_TITLE]].
    Ticket(Trailing),
    /// The name of a new branch, from `branch.format` of the config of the repo of the current folder: [--ticket ID] SLUG.
    BranchName(Trailing),
    /// One value of the merged config of the repo of the current folder: get KEY [--repo PATH].
    Config(Trailing),
    /// Record a Markdown file of the active work of the worktree of the current folder, and print the next phases: [--new] PATH [--session ID]. With --new, print them only at the first record of the file. With --folders, the folders of such files below `artifacts.root`.
    Artifact(Trailing),
    /// The workflow of the repo of the current folder and the current work, for the context of an agent, or nothing for a hub session and with no kinds: [--session ID].
    Context(Trailing),
    /// After a shell command of an agent, record the artifact files that it wrote, and print the next phases for each new file and after a new commit: --since UNIX_MILLISECONDS [--session ID] COMMAND_TEXT.
    AfterCommand(Trailing),
    /// The artifact folder of a repo: [REPO_NAME], by default the repo of the current folder.
    ArtifactsRoot(Trailing),
    /// The name of a repo, the value of `{repo}` in `artifacts.root`: [FOLDER], by default the current folder.
    RepoName(Trailing),
    /// A PR of the forge: show URL|NUMBER|BRANCH, fetch BRANCH, role BRANCH, or merged BRANCH COMMIT.
    Pr(Trailing),
    /// The CI of the forge: failed-logs ID.
    Ci(Trailing),
    /// Retry a job of the repo of the current folder, wait until the new job finishes, and print it as one JSON line: retry JOB_ID [--interval SECONDS] [--timeout SECONDS].
    Job(Trailing),
    /// After the turn of the agent in PANE, submit each action and then the prompt: PANE [--clear TITLE] [ACTION]... <PROMPT.
    SubmitAfterTurn(Trailing),
    /// The route action of an opened event of the hub: --pr NUMBER --action bump|review|none [--repo PATH]. The answer to an ask: --row ROW --action start|skip [--note TEXT] [--reset-local] [--repo PATH].
    Route(Trailing),
    /// The kamaji folder, with the skills and the role files.
    Root,
    /// Diagnostics.
    Debug {
        #[command(subcommand)]
        command: DebugCommand,
    },
    /// The sidebar state, then the event log lines and the sidebar changes, one JSON line each.
    Follow {
        /// First the event log lines with a greater id.
        #[arg(long)]
        after: Option<u64>,
    },
    /// Connect an integration that runs texts itself to the daemon, until stdin or the daemon closes. stdout has the texts of `submit-after-turn`, and stdin takes the results and whether the agent waits for the user, one JSON line each.
    Attach {
        #[arg(long)]
        harness_pid: u32,
    },
    /// The view of the watch as text, one row a line with its id: [--repo PATH] [--review] [--pr NUMBER]...
    Rows(Trailing),
    /// Save the report of the deliveries since the last report, and print it with --print: [--repo PATH] [--review] [--pr NUMBER]... [--print] <JSON.
    Report(Trailing),
}

#[derive(Args)]
struct Trailing {
    #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
    args: Vec<String>,
}

#[derive(Subcommand)]
enum DebugCommand {
    /// All state as JSON, also the parts in memory only.
    State,
}

#[tokio::main]
async fn main() {
    let result = match Cli::parse().command {
        Commands::Check(Trailing { args }) => Ok(forge::main(args).await),
        Commands::Daemon => Ok(daemon::main().await),
        Commands::Watch(Trailing { args }) => client::watch(args).await,
        Commands::Wait(Trailing { args }) => client::wait(args).await,
        Commands::Unwatch(Trailing { args }) => client::unwatch(args).await,
        Commands::Status => client::status().await,
        Commands::Watches(Trailing { args }) => client::watches(args),
        Commands::Role(Trailing { args }) => client::role(args).await,
        Commands::Kind(Trailing { args }) => client::kind(args, harness_session()).await,
        Commands::Work(Trailing { args }) => client::work(args, harness_session()).await,
        Commands::Works => client::works().await,
        Commands::Message(Trailing { args }) => client::message(args).await,
        Commands::After(Trailing { args }) => client::after(args).await,
        Commands::Done(Trailing { args }) => client::done(args, harness_session()).await,
        Commands::Ticket(Trailing { args }) => client::ticket(args).await,
        Commands::BranchName(Trailing { args }) => client::branch_name(args),
        Commands::Config(Trailing { args }) => client::config(args),
        Commands::Root => client::root(),
        Commands::Route(Trailing { args }) => client::route(args).await,
        Commands::Artifact(Trailing { args }) => client::artifact(args, harness_session()).await,
        Commands::Context(Trailing { args }) => client::context(args, harness_session()),
        Commands::AfterCommand(Trailing { args }) => client::after_command(args, harness_session()).await,
        Commands::ArtifactsRoot(Trailing { args }) => client::artifacts_root(args),
        Commands::RepoName(Trailing { args }) => client::repo_name(args),
        Commands::Pr(Trailing { args }) => Ok(forge::commands::pr(args).await),
        Commands::Ci(Trailing { args }) => Ok(forge::commands::ci(args).await),
        Commands::Job(Trailing { args }) => Ok(job::main(args).await),
        Commands::SubmitAfterTurn(Trailing { args }) => client::submit_after_turn(args).await,
        Commands::Report(Trailing { args }) => client::report(args).await,
        Commands::Rows(Trailing { args }) => client::rows(args).await,
        Commands::Debug {
            command: DebugCommand::State,
        } => client::debug_state().await,
        Commands::Follow { after } => client::follow(after).await,
        Commands::Attach { harness_pid } => client::attach(harness_pid).await,
    };
    let code = result.unwrap_or_else(|message| {
        eprintln!("kamaji: {message}");
        1
    });
    std::process::exit(code);
}
