use clap::{Parser, Subcommand};
use kamaji::{client, daemon, forge, job};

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
    Check {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// The daemon, which a client starts.
    Daemon,
    /// Save the watch of the session, remove the stop mark of the work, and exit: --session ID [--repo PATH] [--max-interval MINUTES] [--reset] [--review] [--pr NUMBER]... [--events KIND,KIND]
    Watch {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Wait for the events of the watches of the session and the work lines of its worktree, one JSON line each: --session ID --harness-pid PID [--inherit-watches] [--dir PATH].
    Wait {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// End the watch of the session for the repo and role, and set the stop mark of the work: --session ID [--repo PATH] [--review] [--pr NUMBER]...
    Unwatch {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// The daemon, the last forge round of each repo, and the watches.
    Status,
    /// The watches of the session, from the state files, one line each: --session ID.
    Watches {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Set the role of the worktree of the current folder: hub|mine|theirs|bot. With hub, --session ID [--manual] gives the session the hub watch.
    Role {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Set the work kind of the worktree of the current folder, one of the kinds of the config, and print the next phases: KIND. It opens a work again that `kamaji done` ended.
    Kind {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Start a new work in the worktree of the current folder: [--ticket ID] [--title TICKET_TITLE] [--name TITLE] [--parent PATH]. PATH is the worktree of the parent work. With no --parent, the new work keeps the parent of the work that it replaces.
    Work {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// The open works of the repo of the current folder and their ended children, one line each with tabs: ID, PHASE, TITLE, BRANCHES, FILES. An empty field is `-`.
    Works,
    /// Send a text to the agents of other open works of the repo: WORK_ID|parent|children TEXT. Prints a line for each work with no running agent. The message waits there.
    Message {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Give the end of another work to the agent of the current folder, at once if the work ended already: WORK_ID.
    After {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// End the active work of the current folder, which has nothing to merge, and give the result to its parent work and to each work that waits for it: RESULT.
    Done {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Save the ticket of the work of the checked-out branch, or print its id with no arguments: [ID [--title TICKET_TITLE]].
    Ticket {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// The name of a new branch, from `branch.format` of the config of the repo of the current folder: [--ticket ID] SLUG.
    BranchName {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// One value of the merged config of the repo of the current folder: get KEY [--repo PATH].
    Config {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Record a file of the active work of the worktree of the current folder, and print the next phases: [--new] PATH. With --new, print them only at the first record of the file. With --folders, the folders of such files below `artifacts.root`.
    Artifact {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// The artifact folder of a repo: [REPO_NAME], by default the repo of the current folder.
    ArtifactsRoot {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// The name of a repo, the value of `{repo}` in `artifacts.root`: [FOLDER], by default the current folder.
    RepoName {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// A PR of the forge: show URL|NUMBER|BRANCH, fetch BRANCH, role BRANCH, or merged BRANCH COMMIT.
    Pr {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// The CI of the forge: failed-logs ID.
    Ci {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Retry a job of the repo of the current folder, wait until the new job finishes, and print it as one JSON line: retry JOB_ID [--interval SECONDS] [--timeout SECONDS].
    Job {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// After the turn of the agent in PANE, submit each action and then the prompt: PANE [--clear TITLE] [ACTION]... <PROMPT.
    SubmitAfterTurn {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// The route action of an opened event of the hub: --pr NUMBER --action bump|review|none [--repo PATH]. The answer to an ask: --row ROW --action start|skip [--note TEXT] [--reset-local] [--repo PATH].
    Route {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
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
    /// The view of the watch as text, one row a line with its id: [--repo PATH] [--review] [--pr NUMBER]...
    Rows {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Save the report of the last delivery, and print it with --print: [--repo PATH] [--review] [--pr NUMBER]... [--print] <JSON.
    Report {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
}

#[derive(Subcommand)]
enum DebugCommand {
    /// All state as JSON, also the parts in memory only.
    State,
}

#[tokio::main]
async fn main() {
    let code = match Cli::parse().command {
        Commands::Check { args } => forge::main(args).await,
        Commands::Daemon => daemon::main().await,
        Commands::Watch { args } => client::watch(args).await,
        Commands::Wait { args } => client::wait(args).await,
        Commands::Unwatch { args } => client::unwatch(args).await,
        Commands::Status => client::status().await,
        Commands::Watches { args } => client::watches(args),
        Commands::Role { args } => client::role(args).await,
        Commands::Kind { args } => client::kind(args).await,
        Commands::Work { args } => client::work(args).await,
        Commands::Works => client::works().await,
        Commands::Message { args } => client::message(args).await,
        Commands::After { args } => client::after(args).await,
        Commands::Done { args } => client::done(args).await,
        Commands::Ticket { args } => client::ticket(args).await,
        Commands::BranchName { args } => client::branch_name(args),
        Commands::Config { args } => client::config(args),
        Commands::Root => client::root(),
        Commands::Route { args } => client::route(args).await,
        Commands::Artifact { args } => client::artifact(args).await,
        Commands::ArtifactsRoot { args } => client::artifacts_root(args),
        Commands::RepoName { args } => client::repo_name(args),
        Commands::Pr { args } => forge::commands::pr(args).await,
        Commands::Ci { args } => forge::commands::ci(args).await,
        Commands::Job { args } => job::main(args).await,
        Commands::SubmitAfterTurn { args } => client::submit_after_turn(args).await,
        Commands::Report { args } => client::report(args).await,
        Commands::Rows { args } => client::rows(args).await,
        Commands::Debug {
            command: DebugCommand::State,
        } => client::debug_state().await,
        Commands::Follow { after } => client::follow(after).await,
    };
    std::process::exit(code);
}
