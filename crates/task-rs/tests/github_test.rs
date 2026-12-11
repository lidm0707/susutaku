//! GitHub device-flow sign-in: poll replies, identity → env, env upsert.

use task_rs::{AgentEnv, AgentEnvInput, DevicePoll, ENV_SECRET_MASK, GitEnv, GithubIdentity};

fn identity(name: &str, email: &str) -> GithubIdentity {
    GithubIdentity {
        id: 42,
        login: "bot-agent".to_owned(),
        name: name.to_owned(),
        email: email.to_owned(),
    }
}

#[test]
fn poll_reply_maps_every_device_flow_error() {
    assert_eq!(DevicePoll::from_reply("", "authorization_pending", ""), DevicePoll::Pending);
    assert_eq!(DevicePoll::from_reply("", "slow_down", ""), DevicePoll::SlowDown);
    assert_eq!(DevicePoll::from_reply("", "access_denied", ""), DevicePoll::Denied);
    assert_eq!(DevicePoll::from_reply("", "expired_token", ""), DevicePoll::Expired);
    assert_eq!(
        DevicePoll::from_reply(" gho_abc ", "", ""),
        DevicePoll::Token("gho_abc".to_owned())
    );
    assert_eq!(
        DevicePoll::from_reply("", "device_flow_disabled", "Device Flow must be enabled"),
        DevicePoll::Failed("device_flow_disabled: Device Flow must be enabled".to_owned())
    );
    assert!(matches!(DevicePoll::from_reply("", "", ""), DevicePoll::Failed(_)));
    assert!(!DevicePoll::Pending.is_final());
    assert!(!DevicePoll::SlowDown.is_final());
    assert!(DevicePoll::Denied.is_final());
}

#[test]
fn identity_falls_back_to_login_and_noreply_email() {
    let bare = identity(" ", "");
    assert_eq!(bare.git_name(), "bot-agent");
    assert_eq!(bare.git_email(), "42+bot-agent@users.noreply.github.com");
    let full = identity("Bot Agent", "bot@example.test");
    assert_eq!(full.git_name(), "Bot Agent");
    assert_eq!(full.git_email(), "bot@example.test");
}

#[test]
fn env_vars_hold_token_as_secret_and_git_identity() {
    let vars = identity("Bot Agent", "bot@example.test").env_vars("gho_abc");
    let names: Vec<&str> = vars.iter().map(|v| v.name.as_str()).collect();
    assert_eq!(names, GitEnv::ALL.map(GitEnv::name).to_vec());
    let token = &vars[0];
    assert_eq!((token.value.as_str(), token.secret), ("gho_abc", true));
    assert!(vars[1..].iter().all(|v| !v.secret));
    assert_eq!(vars[3].value, "bot@example.test");
}

#[test]
fn upsert_replaces_same_names_and_keeps_the_rest() {
    let env = AgentEnv::default()
        .replaced_by(vec![
            AgentEnvInput { name: "API_URL".into(), value: Some("u".into()), secret: false },
            AgentEnvInput { name: "GH_TOKEN".into(), value: Some("old".into()), secret: true },
        ])
        .expect("valid env");
    assert!(env.has_github_token());
    let next = env
        .upserted(identity("", "").env_vars("new"))
        .expect("upsert");
    assert_eq!(
        next.names(),
        vec![
            "API_URL",
            "GH_TOKEN",
            "GIT_AUTHOR_NAME",
            "GIT_COMMITTER_NAME",
            "GIT_AUTHOR_EMAIL",
            "GIT_COMMITTER_EMAIL"
        ]
    );
    assert_eq!(next.pairs()[1].1, "new");
    assert_eq!(next.vars()[1].display_value(), ENV_SECRET_MASK);
    assert!(!AgentEnv::default().has_github_token());
}

#[test]
fn without_github_drops_only_the_github_vars() {
    let env = AgentEnv::default()
        .replaced_by(vec![AgentEnvInput { name: "API_URL".into(), value: Some("u".into()), secret: false }])
        .expect("valid env")
        .upserted(identity("", "").env_vars("tok"))
        .expect("upsert");
    let cleared = env.without_github();
    assert_eq!(cleared.names(), vec!["API_URL"]);
    assert!(!cleared.has_github_token());
}
