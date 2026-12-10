//! Agent sandbox env vars: validation, secret keeping, stored form.

use task_rs::{AgentEnv, AgentEnvError, AgentEnvInput, ENV_MAX_VARS, ENV_SECRET_MASK};

fn input(name: &str, value: Option<&str>, secret: bool) -> AgentEnvInput {
    AgentEnvInput {
        name: name.to_owned(),
        value: value.map(str::to_owned),
        secret,
    }
}

#[test]
fn replace_validates_and_round_trips() {
    let env = AgentEnv::default()
        .replaced_by(vec![
            input(" API_URL ", Some("https://example.test"), false),
            input("API_KEY", Some("s3cret"), true),
        ])
        .expect("valid env");
    assert_eq!(env.names(), vec!["API_URL", "API_KEY"]);
    assert_eq!(
        env.pairs(),
        vec![
            ("API_URL".to_owned(), "https://example.test".to_owned()),
            ("API_KEY".to_owned(), "s3cret".to_owned()),
        ]
    );
    assert_eq!(AgentEnv::from_stored(&env.to_json()), env);
}

#[test]
fn secret_is_masked_and_kept_when_not_retyped() {
    let stored = AgentEnv::default()
        .replaced_by(vec![input("API_KEY", Some("s3cret"), true)])
        .expect("valid env");
    assert_eq!(stored.vars()[0].display_value(), ENV_SECRET_MASK);

    // The UI sends the mask (or nothing) back for an untouched secret.
    for kept in [Some(ENV_SECRET_MASK), None] {
        let next = stored
            .replaced_by(vec![input("API_KEY", kept, true)])
            .expect("kept secret");
        assert_eq!(next.pairs()[0].1, "s3cret");
    }
    // A variable left out of the list is removed.
    assert!(stored.replaced_by(vec![]).expect("empty").is_empty());
}

#[test]
fn bad_input_is_rejected() {
    let empty = AgentEnv::default();
    let cases = [
        (input("", Some("x"), false), AgentEnvError::EmptyName),
        (
            input("1ST", Some("x"), false),
            AgentEnvError::NameStartsWithDigit("1ST".into()),
        ),
        (
            input("A-B", Some("x"), false),
            AgentEnvError::NameBadChars("A-B".into()),
        ),
        (
            input("A", Some("x\0y"), false),
            AgentEnvError::ValueHasNul("A".into()),
        ),
        (
            input("NEW_SECRET", None, true),
            AgentEnvError::NoStoredValue("NEW_SECRET".into()),
        ),
    ];
    for (bad, want) in cases {
        assert_eq!(empty.replaced_by(vec![bad]), Err(want));
    }
    assert_eq!(
        empty.replaced_by(vec![input("A", Some("1"), false), input("A", Some("2"), false)]),
        Err(AgentEnvError::DuplicateName("A".into()))
    );
    let many = (0..=ENV_MAX_VARS)
        .map(|i| input(&format!("V{i}"), Some("x"), false))
        .collect();
    assert_eq!(empty.replaced_by(many), Err(AgentEnvError::TooMany));
}

#[test]
fn unreadable_stored_json_reads_as_empty() {
    assert!(AgentEnv::from_stored("not json").is_empty());
    assert!(AgentEnv::from_stored(r#"[{"name":"BAD NAME","value":"x"}]"#).is_empty());
}
