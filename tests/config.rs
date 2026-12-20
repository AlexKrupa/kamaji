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
    std::fs::write(env.dir.join("config.toml"), text).unwrap();
}

#[test]
fn config_get_prints_merged_value() {
    let env = TestEnv::new();
    write_user_file(&env, "[ticket]\nurl = \"https://u/{id}\"\nplaceholder = \"ABC-0\"\n");
    std::fs::write(env.repo.join(".watchd.toml"), "[ticket]\nurl = \"https://t/{id}\"\n").unwrap();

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
fn config_get_prints_nothing_for_unset_key() {
    let env = TestEnv::new();

    let run = config_get(&env, &env.repo, &["ticket.url"]);

    assert_eq!((run.code, run.out.as_str(), run.err.as_str()), (0, "", ""));
}

#[test]
fn config_get_fails_for_invalid_file() {
    let env = TestEnv::new();
    let project = env.repo.join(".watchd.toml");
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
    std::fs::write(env.repo.join(".watchd.toml"), "[skills]\ndraft-pr = \"repo-mr\"\n").unwrap();

    let mapped = config_get(&env, &env.repo, &["skills.draft-pr"]);
    let plugin = config_get(&env, &env.repo, &["skills.draft-ticket"]);
    let same = config_get(&env, &env.repo, &["skills.review-me"]);

    assert_eq!((mapped.code, mapped.out.as_str()), (0, "repo-mr"), "{}", mapped.err);
    assert_eq!(plugin.out, "work:jira-ticket");
    assert_eq!((same.code, same.out.as_str()), (0, "review-me"), "{}", same.err);
}

#[test]
fn config_get_resolves_the_skill_of_a_phase() {
    let mut env = TestEnv::new();
    let workflow = env.dir.join("workflow");
    std::fs::create_dir_all(workflow.join("superpowers")).unwrap();
    std::fs::write(
        workflow.join("superpowers/phases.toml"),
        "pr-draft = \"draft-pr\"\nplan = \"breakdown\"\n",
    )
    .unwrap();
    env.set_env("WATCHD_WORKFLOW", workflow.to_str().unwrap());
    write_user_file(&env, "[skills]\ndraft-pr = \"mr\"\n");

    let mapped = config_get(&env, &env.repo, &["phases.pr-draft"]);
    let unmapped = config_get(&env, &env.repo, &["phases.plan"]);
    let unknown = config_get(&env, &env.repo, &["phases.nope"]);

    assert_eq!((mapped.code, mapped.out.as_str()), (0, "mr"), "{}", mapped.err);
    assert_eq!(
        (unmapped.code, unmapped.out.as_str()),
        (0, "breakdown"),
        "{}",
        unmapped.err
    );
    assert_eq!(unknown.code, 1);
    assert!(unknown.err.contains("phases.toml"), "{}", unknown.err);
}

#[test]
fn config_get_prints_gitlab_realtime_on_by_default_and_off_from_the_project_file() {
    let env = TestEnv::new();
    let default = config_get(&env, &env.repo, &["gitlab.realtime"]);
    std::fs::write(env.repo.join(".watchd.toml"), "[gitlab]\nrealtime = false\n").unwrap();

    let project = config_get(&env, &env.repo, &["gitlab.realtime"]);

    assert_eq!((default.code, default.out.as_str()), (0, "true"), "{}", default.err);
    assert_eq!((project.code, project.out.as_str()), (0, "false"), "{}", project.err);
}
