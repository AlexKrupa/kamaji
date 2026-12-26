mod support;

use std::path::Path;

use support::{Run, TestEnv};

fn config_get(env: &TestEnv, folder: &Path, args: &[&str]) -> Run {
    Run::of(
        env.command()
            .current_dir(folder)
            .args(["config", "get"])
            .args(args)
            .output()
            .unwrap(),
    )
}

fn write_user_file(env: &TestEnv, text: &str) {
    env.write_config(text);
}

#[test]
fn config_get_prints_merged_value() {
    let env = TestEnv::new();
    write_user_file(&env, "[ticket]\nurl = \"https://u/{id}\"\nplaceholder = \"ABC-0\"\n");
    std::fs::write(env.repo.join(".kamaji.toml"), "[ticket]\nurl = \"https://t/{id}\"\n").unwrap();

    let url = config_get(&env, &env.repo, &["ticket.url"]);
    let placeholder = config_get(&env, &env.dir, &["ticket.placeholder", "--repo", "app"]);
    let skill = config_get(&env, &env.repo, &["routes.review.skill"]);
    let notify = config_get(&env, &env.repo, &["routes.bump.notify"]);

    assert_eq!((url.code, url.out.as_str()), (0, "https://t/{id}"), "{}", url.err);
    assert_eq!(
        (placeholder.code, placeholder.out.as_str()),
        (0, "ABC-0"),
        "{}",
        placeholder.err
    );
    assert_eq!(skill.out, "review-pr");
    assert_eq!(notify.out, "true");
}

#[test]
fn artifacts_root_is_a_template_that_a_project_file_can_set() {
    let env = TestEnv::new();

    let default = config_get(&env, &env.repo, &["artifacts.root"]);
    std::fs::write(env.repo.join(".kamaji.toml"), "[artifacts]\nroot = \"~/docs/{repo}\"\n").unwrap();
    let project = config_get(&env, &env.repo, &["artifacts.root"]);

    assert_eq!(
        (default.code, default.out.as_str()),
        (0, "~/.ai/{repo}"),
        "{}",
        default.err
    );
    assert_eq!(project.out, "~/docs/{repo}", "{}", project.err);
}

#[test]
fn branch_name_uses_the_format_of_the_repo() {
    let env = TestEnv::new();
    let name = |args: &[&str]| {
        let mut command = env.command();
        command.current_dir(&env.repo).arg("branch-name").args(args);
        Run::of(command.output().unwrap())
    };

    let default = name(&["--ticket", "ABC-1", "login"]);
    std::fs::write(
        env.repo.join(".kamaji.toml"),
        "[branch]\nformat = \"{ticket-id}/{slug}\"\n",
    )
    .unwrap();
    let with_ticket = name(&["--ticket", "ABC-1", "login"]);
    let with_none = name(&["login"]);
    let bad_id = name(&["--ticket", "", "login"]);
    let no_slug = name(&["--ticket", "ABC-1"]);

    assert_eq!((default.code, default.out.as_str()), (0, "login"), "{}", default.err);
    assert_eq!(with_ticket.out, "ABC-1/login", "{}", with_ticket.err);
    assert_eq!(with_none.out, "login", "{}", with_none.err);
    assert_eq!((bad_id.code, bad_id.out.as_str()), (1, ""));
    assert_eq!(
        (no_slug.code, no_slug.err.as_str()),
        (1, "kamaji: branch-name needs a slug")
    );
}

#[test]
fn config_get_prints_nothing_for_unset_key() {
    let env = TestEnv::new();

    let run = config_get(&env, &env.repo, &["ticket.url"]);

    assert_eq!((run.code, run.out.as_str(), run.err.as_str()), (0, "", ""));
}

#[test]
fn config_get_fails_for_invalid_file() {
    let env = TestEnv::new();
    let project = env.repo.join(".kamaji.toml");
    std::fs::write(&project, "[routes.review\n").unwrap();

    let run = config_get(&env, &env.repo, &["routes.review.skill"]);

    assert_eq!((run.code, run.out.as_str()), (1, ""));
    assert!(run.err.contains(&project.display().to_string()), "{}", run.err);
}

#[test]
fn config_get_fails_for_unknown_key() {
    let env = TestEnv::new();

    let run = config_get(&env, &env.repo, &["routes.nope.skill"]);

    assert_eq!(run.code, 1);
    assert!(run.err.contains("unknown key: routes.nope.skill"), "{}", run.err);
}

#[test]
fn config_get_prints_a_list_one_item_on_each_line() {
    let env = TestEnv::new();
    write_user_file(&env, "[bots]\nauthors = []\n");

    let default = config_get(&TestEnv::new(), &env.repo, &["bots.authors"]);
    let empty = config_get(&env, &env.repo, &["bots.authors"]);

    assert_eq!(
        (default.code, default.out.as_str()),
        (0, "renovate\ndependabot"),
        "{}",
        default.err
    );
    assert_eq!((empty.code, empty.out.as_str()), (0, ""), "{}", empty.err);
}

#[test]
fn config_get_prints_the_mapped_skill_or_the_same_name() {
    let env = TestEnv::new();
    write_user_file(
        &env,
        "[skills]\ndraft-pr = \"mr\"\ndraft-ticket = \"work:jira-ticket\"\n",
    );
    std::fs::write(env.repo.join(".kamaji.toml"), "[skills]\ndraft-pr = \"repo-mr\"\n").unwrap();

    let mapped = config_get(&env, &env.repo, &["skills.draft-pr"]);
    let plugin = config_get(&env, &env.repo, &["skills.draft-ticket"]);
    let same = config_get(&env, &env.repo, &["skills.review-me"]);

    assert_eq!((mapped.code, mapped.out.as_str()), (0, "repo-mr"), "{}", mapped.err);
    assert_eq!(plugin.out, "work:jira-ticket");
    assert_eq!((same.code, same.out.as_str()), (0, "review-me"), "{}", same.err);
}

#[test]
fn config_get_resolves_the_skill_of_a_phase() {
    let env = TestEnv::new();
    env.write_config("[skills]\nrefine = \"my-design\"\n");

    let mapped = config_get(&env, &env.repo, &["phases.design"]);
    let unmapped = config_get(&env, &env.repo, &["phases.plan"]);

    assert_eq!((mapped.code, mapped.out.as_str()), (0, "my-design"), "{}", mapped.err);
    assert_eq!(
        (unmapped.code, unmapped.out.as_str()),
        (0, "breakdown"),
        "{}",
        unmapped.err
    );
}

#[test]
fn phase_with_no_skill_is_an_error_with_the_config_key() {
    let env = TestEnv::new();

    let no_skill = config_get(&env, &env.repo, &["phases.implement"]);
    let unknown = config_get(&env, &env.repo, &["phases.ship"]);

    assert_eq!((no_skill.code, no_skill.out.as_str()), (1, ""));
    assert!(
        no_skill.err.contains("set phases.implement.skill in the kamaji config"),
        "{}",
        no_skill.err
    );
    assert_eq!((unknown.code, unknown.err.as_str()), (1, "kamaji: unknown phase: ship"));
}

#[test]
fn config_get_prints_the_kinds_and_the_approval_of_a_phase() {
    let env = TestEnv::new();

    let get = |key: &str| config_get(&env, &env.repo, &[key]).out;

    assert_eq!(
        get("kinds"),
        "change design spec plan implement review pr-draft\n\
         problem diagnose spec plan implement review pr-draft\n\
         question probe implement report"
    );
    assert_eq!(get("kinds.question"), "probe\nimplement\nreport");
    assert_eq!(get("workflow.theirs"), "review");
    assert_eq!(get("phases.design.approval"), "true");
    assert_eq!(get("phases.spec.approval"), "false");
}

#[test]
fn root_is_the_folder_of_the_build_or_of_the_variable() {
    let mut env = TestEnv::new();
    let root = |env: &TestEnv| Run::of(env.command().current_dir("/").arg("root").output().unwrap());

    let built = root(&env);
    env.set_env("KAMAJI_ROOT", "");
    let empty = root(&env);
    env.set_env("KAMAJI_ROOT", "/other/kamaji");
    let set = root(&env);

    assert_eq!((built.code, built.out.as_str()), (0, env!("CARGO_MANIFEST_DIR")));
    assert_eq!(empty.out, env!("CARGO_MANIFEST_DIR"));
    assert_eq!((set.code, set.out.as_str()), (0, "/other/kamaji"));
}

fn artifacts_root(env: &TestEnv, folder: &Path, args: &[&str]) -> Run {
    Run::of(
        env.command()
            .current_dir(folder)
            .arg("artifacts-root")
            .args(args)
            .output()
            .unwrap(),
    )
}

fn repo_name(env: &TestEnv, folder: &Path, args: &[&str]) -> Run {
    Run::of(
        env.command()
            .current_dir(folder)
            .arg("repo-name")
            .args(args)
            .output()
            .unwrap(),
    )
}

#[test]
fn artifacts_root_is_the_folder_of_the_current_or_the_given_repo() {
    let env = TestEnv::new();
    let default = env.dir.join("home/.ai");

    let current = artifacts_root(&env, &env.repo, &[]);
    let given = artifacts_root(&env, &env.repo, &["other"]);
    let outside = artifacts_root(&env, &env.dir, &[]);

    assert_eq!(
        (current.code, current.out),
        (0, default.join("app").display().to_string()),
        "{}",
        current.err
    );
    assert_eq!(given.out, default.join("other").display().to_string());
    assert_eq!(outside.out, default.join("_no-repo").display().to_string());
}

#[test]
fn artifacts_root_fills_the_template_of_the_config() {
    let env = TestEnv::new();
    let root = |template: &str, args: &[&str]| {
        let text = format!("[artifacts]\nroot = \"{template}\"\n");
        std::fs::write(env.repo.join(".kamaji.toml"), text).unwrap();
        artifacts_root(&env, &env.repo, args).out
    };

    assert_eq!(
        root("~/docs/{repo}/ai", &[]),
        env.dir.join("home/docs/app/ai").display().to_string()
    );
    assert_eq!(root("/work/{repo}", &["other"]), "/work/other");
    assert_eq!(root("/work/ai", &[]), "/work/ai");
}

#[test]
fn artifacts_root_fails_for_an_invalid_file_and_a_second_argument() {
    let env = TestEnv::new();

    let second = artifacts_root(&env, &env.repo, &["a", "b"]);
    std::fs::write(env.repo.join(".kamaji.toml"), "[artifacts\n").unwrap();
    let invalid = artifacts_root(&env, &env.repo, &[]);

    assert_eq!(
        (second.code, second.err.as_str()),
        (1, "kamaji: unexpected argument: b")
    );
    assert_eq!((invalid.code, invalid.out.as_str()), (1, ""));
    assert!(invalid.err.contains(".kamaji.toml"), "{}", invalid.err);
}

#[test]
fn repo_name_is_the_same_for_each_worktree_of_a_repo() {
    let env = TestEnv::new();
    env.git(&env.dir, &["init", "-q", "My Repo"]);
    let repo = env.dir.join("My Repo");
    env.commit(&repo, "one");
    env.git(&repo, &["worktree", "add", "-q", "../wt", "-b", "a"]);
    env.git(&env.dir, &["clone", "-q", "--bare", "My Repo", "Bare.git"]);
    env.git(
        &env.dir.join("Bare.git"),
        &["worktree", "add", "-q", "../bare-wt", "main"],
    );
    std::fs::create_dir(repo.join("src")).unwrap();

    let name = |folder: &str| repo_name(&env, &env.dir.join(folder), &[]).out;

    assert_eq!(name("My Repo"), "my-repo");
    assert_eq!(name("My Repo/src"), "my-repo");
    assert_eq!(name("wt"), "my-repo");
    assert_eq!(name("Bare.git"), "bare");
    assert_eq!(name("bare-wt"), "bare");
}

#[test]
fn repo_name_of_a_submodule_is_the_last_part_of_its_name() {
    let env = TestEnv::new();
    env.git(&env.dir, &["init", "-q", "library"]);
    let library = env.dir.join("library");
    env.commit(&library, "one");
    let add = ["-c", "protocol.file.allow=always", "submodule", "add", "-q"];
    env.git(
        &env.repo,
        &[&add[..], &[library.to_str().unwrap(), "libs/Core Lib"]].concat(),
    );

    let run = repo_name(&env, &env.repo.join("libs/Core Lib"), &[]);

    assert_eq!((run.code, run.out.as_str()), (0, "core-lib"), "{}", run.err);
}

#[test]
fn repo_name_takes_a_folder() {
    let env = TestEnv::new();

    let given = repo_name(&env, &env.dir, &["app"]);
    let outside = repo_name(&env, &env.repo, &[".."]);
    let missing = repo_name(&env, &env.dir, &["nope"]);
    let second = repo_name(&env, &env.dir, &["app", "b"]);

    assert_eq!((given.code, given.out.as_str()), (0, "app"), "{}", given.err);
    assert_eq!((outside.code, outside.out.as_str()), (0, "_no-repo"), "{}", outside.err);
    assert_eq!((missing.code, missing.err.as_str()), (1, "kamaji: no folder: nope"));
    assert_eq!(
        (second.code, second.err.as_str()),
        (1, "kamaji: unexpected argument: b")
    );
}
