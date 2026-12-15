//! Tool calls models get slightly wrong: a GLM `</parameter name="x">` slip
//! is repaired, a broken `<invoke>` block still counts as an offered tool
//! (so the turn gets a "malformed" retry instead of ending on raw XML), and
//! a `TOOL: SHELL` command keeps its heredoc body and `\` continuations.

use backend::domain::service::tool_call::ToolCall;

const GLUED: &str = "Writing it now.\n<invoke name=\"coding\"><parameter name=\"path\">det.rs</parameter name=\"code\">fn main() {}\n</parameter></invoke>";

#[test]
fn glued_parameter_tags_are_repaired() {
    match ToolCall::parse(GLUED) {
        Some(ToolCall::Coding { path, code }) => {
            assert_eq!(path, "det.rs");
            assert_eq!(code, "fn main() {}");
        }
        other => panic!("expected a coding call, got {other:?}"),
    }
}

#[test]
fn a_broken_invoke_block_is_still_offered() {
    let broken = "<invoke name=\"coding\"><parameter name=\"file\">a.rs</parameter></invoke>";
    assert!(ToolCall::parse(broken).is_none());
    assert!(ToolCall::offers(broken), "must trigger the malformed retry");
}

#[test]
fn plain_prose_is_not_offered() {
    assert!(!ToolCall::offers("det = 0, so the matrix is not invertible."));
}

#[test]
fn heredoc_body_stays_with_the_shell_command() {
    let reply = "Writing the file.\nTOOL: SHELL cat > det.rs <<'EOF' && rustc det.rs && ./det\nfn main() {\n    println!(\"hi\");\n}\nEOF\nDone soon.";
    match ToolCall::parse(reply) {
        Some(ToolCall::Shell(cmd)) => {
            assert!(cmd.starts_with("cat > det.rs <<'EOF' && rustc det.rs"));
            assert!(cmd.contains("println!(\"hi\");"));
            assert!(cmd.ends_with("EOF"), "{cmd}");
            assert!(!cmd.contains("Done soon"));
        }
        other => panic!("expected a shell call, got {other:?}"),
    }
}

#[test]
fn indented_dash_heredoc_and_double_quotes() {
    let reply = "TOOL: SHELL cat <<-\"END\" > notes.md\n\tline one\n\tEND\nafter";
    match ToolCall::parse(reply) {
        Some(ToolCall::Shell(cmd)) => assert!(cmd.ends_with("END") && cmd.contains("line one")),
        other => panic!("expected a shell call, got {other:?}"),
    }
}

#[test]
fn unclosed_heredoc_keeps_the_first_line() {
    let reply = "TOOL: SHELL cat > a.txt <<EOF\nno end marker here";
    assert_eq!(
        ToolCall::parse(reply),
        Some(ToolCall::Shell("cat > a.txt <<EOF".into()))
    );
}

#[test]
fn here_string_is_one_line() {
    let reply = "TOOL: SHELL grep x <<< \"$VAL\"\nprose";
    assert_eq!(
        ToolCall::parse(reply),
        Some(ToolCall::Shell("grep x <<< \"$VAL\"".into()))
    );
}

#[test]
fn backslash_continuation_joins_lines() {
    let reply = "TOOL: SHELL cargo build \\\n  --release\nthen test";
    assert_eq!(
        ToolCall::parse(reply),
        Some(ToolCall::Shell("cargo build \\\n  --release".into()))
    );
}

#[test]
fn other_tools_stay_one_line() {
    let reply = "TOOL: SEARCH rust jobs <<x\nnext line";
    assert_eq!(
        ToolCall::parse(reply),
        Some(ToolCall::Search("rust jobs <<x".into()))
    );
}
