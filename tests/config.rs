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
fn forge_graphql_is_on_by_default() {
    let env = TestEnv::new();

    let run = config_get(&env, &env.repo, &["forge.graphql"]);

    assert_eq!((run.code, run.out.as_str()), (0, "true"), "{}", run.err);
}

#[test]
fn project_file_turns_off_forge_graphql() {
    let env = TestEnv::new();
    write_user_file(&env, "[forge]\ngraphql = true\n");
    std::fs::write(env.repo.join(".watchd.toml"), "[forge]\ngraphql = false\n").unwrap();

    let run = config_get(&env, &env.repo, &["forge.graphql"]);

    assert_eq!((run.code, run.out.as_str()), (0, "false"), "{}", run.err);
}

#[test]
fn unknown_forge_key_is_an_error() {
    let env = TestEnv::new();
    let project = env.repo.join(".watchd.toml");
    std::fs::write(&project, "[forge]\ngraphq = true\n").unwrap();

    let run = config_get(&env, &env.repo, &["forge.graphql"]);

    assert_eq!(run.code, 1);
    assert!(run.err.contains(&project.display().to_string()), "{}", run.err);
    assert!(run.err.contains("graphq"), "{}", run.err);
}
