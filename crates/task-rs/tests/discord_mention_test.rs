use task_rs::{
    DISCORD_CONTENT_MAX_CHARS, DiscordMention, parse_discord_mentions, routine_finish_message,
};

#[test]
fn empty_mention_pings_nobody() {
    assert_eq!(parse_discord_mentions("  ").expect("valid mention"), vec![]);
}

#[test]
fn every_accepted_form_parses() {
    let got = parse_discord_mentions("@here, 111 <@222> <@!333> <@&444> role:555 @everyone").expect("valid mention");
    assert_eq!(
        got,
        vec![
            DiscordMention::Here,
            DiscordMention::User("111".into()),
            DiscordMention::User("222".into()),
            DiscordMention::User("333".into()),
            DiscordMention::Role("444".into()),
            DiscordMention::Role("555".into()),
            DiscordMention::Everyone,
        ]
    );
}

#[test]
fn duplicates_are_dropped() {
    let got = parse_discord_mentions("111 <@111> <@!111>").expect("valid mention");
    assert_eq!(got, vec![DiscordMention::User("111".into())]);
}

#[test]
fn usernames_and_junk_are_rejected() {
    for bad in ["@alice", "<@abc>", "role:", "<@&>", "everyone"] {
        assert!(parse_discord_mentions(bad).is_err(), "{bad} should fail");
    }
}

#[test]
fn message_puts_pings_first_and_quotes_summary() {
    let m = parse_discord_mentions("<@&9> 7").expect("valid mention");
    let msg = routine_finish_message("digest", true, "line one\nline two", &m);
    assert_eq!(msg, "<@&9> <@7> routine **digest** ✅ finished\n> line one\n> line two");
}

#[test]
fn failed_run_without_summary_or_pings() {
    assert_eq!(routine_finish_message("x", false, "", &[]), "routine **x** ❌ failed");
}

#[test]
fn message_stays_under_discord_limit() {
    let long = "a".repeat(DISCORD_CONTENT_MAX_CHARS * 2);
    let msg = routine_finish_message(&long, true, &long, &[]);
    assert!(msg.chars().count() <= DISCORD_CONTENT_MAX_CHARS);
}
