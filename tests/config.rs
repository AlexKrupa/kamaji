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
fn artifacts_root_is_a_template_that_a_project_file_can_set() {
    let env = TestEnv::new();

    let default = config_get(&env, &env.repo, &["artifacts.root"]);
    std::fs::write(env.repo.join(".watchd.toml"), "[artifacts]\nroot = \"~/docs/{repo}\"\n").unwrap();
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

/// A watchd root with the `phases.toml` of the default adapter.
fn env_with_phases(phases: &str) -> TestEnv {
    let mut env = TestEnv::new();
    let root = env.dir.join("root");
    std::fs::create_dir_all(root.join("workflow/superpowers")).unwrap();
    std::fs::write(root.join("workflow/superpowers/phases.toml"), phases).unwrap();
    env.set_env("WATCHD_ROOT", root.to_str().unwrap());
    env
}

#[test]
fn config_get_resolves_the_skill_of_a_phase() {
    let env = env_with_phases("design = \"design-it\"\nplan = \"breakdown\"\n");
    write_user_file(&env, "[skills]\ndesign-it = \"my-design\"\n");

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
fn phase_of_the_config_wins_over_the_adapter() {
    let env = env_with_phases("plan = \"breakdown\"\n");
    write_user_file(
        &env,
        "[phases]\nplan = \"my-plan\"\nreview = \"review-me\"\n\n[skills]\nreview-me = \"team:review\"\n",
    );

    let plan = config_get(&env, &env.repo, &["phases.plan"]);
    let review = config_get(&env, &env.repo, &["phases.review"]);

    assert_eq!((plan.code, plan.out.as_str()), (0, "my-plan"), "{}", plan.err);
    assert_eq!((review.code, review.out.as_str()), (0, "team:review"), "{}", review.err);
}

#[test]
fn phase_with_no_skill_is_an_error_with_the_config_key() {
    let env = env_with_phases("plan = \"breakdown\"\n");

    let run = config_get(&env, &env.repo, &["phases.review"]);

    assert_eq!((run.code, run.out.as_str()), (1, ""));
    assert!(
        run.err.contains("set phases.review in the watchd config"),
        "{}",
        run.err
    );
}

#[test]
fn root_is_the_folder_of_the_build_or_of_the_variable() {
    let mut env = TestEnv::new();
    let root = |env: &TestEnv| Run::of(env.command().current_dir("/").arg("root").output().unwrap());

    let built = root(&env);
    env.set_env("WATCHD_ROOT", "");
    let empty = root(&env);
    env.set_env("WATCHD_ROOT", "/other/watchd");
    let set = root(&env);

    assert_eq!((built.code, built.out.as_str()), (0, env!("CARGO_MANIFEST_DIR")));
    assert_eq!(empty.out, env!("CARGO_MANIFEST_DIR"));
    assert_eq!((set.code, set.out.as_str()), (0, "/other/watchd"));
}
