use clap::{Parser, Subcommand};
use watchd::{client, daemon, forge};

#[derive(Parser)]
#[command(name = "watchd", about = "The daemon, the forge checks, and the clients of watchd")]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

/// Each command parses its own flags, because the skills and the tests compare the error texts.
#[derive(Subcommand)]
enum Commands {
    /// One check of the forge project or PRs of a repo.
    #[command(disable_help_flag = true)]
    Check {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// The daemon, which a client starts.
    Daemon,
    /// Save the watch of the session, remove the stop mark of the work, and exit: --session ID [--repo PATH] [--max-interval MINUTES] [--reset] [--review] [--pr NUMBER]... [--events KIND,KIND]
    #[command(disable_help_flag = true)]
    Watch {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Wait for the events of the watches of the session, one JSON line each: --session ID --harness-pid PID [--inherit-watches] [--dir PATH].
    #[command(disable_help_flag = true)]
    Wait {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// End the watch of the session for the repo and role, and set the stop mark of the work: --session ID [--repo PATH] [--review] [--pr NUMBER]...
    #[command(disable_help_flag = true)]
    Unwatch {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// The daemon, the last forge round of each repo, and the watches.
    Status,
    /// The watches of the session, from the state files, one line each: --session ID.
    #[command(disable_help_flag = true)]
    Watches {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Set the role of the worktree of the current folder: hub|mine|theirs|bot. With hub, --session ID [--manual] gives the session the hub watch.
    #[command(disable_help_flag = true)]
    Role {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Set the work kind of the worktree of the current folder: change|problem|question.
    #[command(disable_help_flag = true)]
    Kind {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Start a new work in the worktree of the current folder: [--title TICKET_TITLE].
    #[command(disable_help_flag = true)]
    Work {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// One value of the merged config of the repo of the current folder: get KEY [--repo PATH].
    #[command(disable_help_flag = true)]
    Config {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Record a file of the active work of the worktree of the current folder: KIND PATH.
    #[command(disable_help_flag = true)]
    Artifact {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// The route action of an opened event of the hub: --pr NUMBER --action bump|review|none [--repo PATH]. The answer to an ask: --row ROW --action start|skip [--note TEXT] [--reset-local] [--repo PATH].
    #[command(disable_help_flag = true)]
    Route {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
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
    #[command(disable_help_flag = true)]
    Rows {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Save the report of the last delivery, and print it with --print: [--repo PATH] [--review] [--pr NUMBER]... [--print] <JSON.
    #[command(disable_help_flag = true)]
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
        Commands::Config { args } => client::config(args),
        Commands::Route { args } => client::route(args).await,
        Commands::Artifact { args } => client::artifact(args).await,
        Commands::Report { args } => client::report(args).await,
        Commands::Rows { args } => client::rows(args).await,
        Commands::Debug {
            command: DebugCommand::State,
        } => client::debug_state().await,
        Commands::Follow { after } => client::follow(after).await,
    };
    std::process::exit(code);
}
