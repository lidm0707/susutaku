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

#[test]
fn commands_after_the_delimiter_belong_to_the_call() {
    let reply = "TOOL: SHELL cat > inv.rs <<'EOF'\nfn main() {}\nEOF\nrustc --edition 2021 -O -o inv inv.rs && ./inv\n\nI will report the result.";
    match ToolCall::parse(reply) {
        Some(ToolCall::Shell(cmd)) => {
            assert!(cmd.ends_with("rustc --edition 2021 -O -o inv inv.rs && ./inv"), "{cmd}");
            assert!(!cmd.contains("report"));
        }
        other => panic!("expected a shell call, got {other:?}"),
    }
}

#[test]
fn prose_after_the_delimiter_is_left_out() {
    let reply = "TOOL: SHELL cat > a.txt <<EOF\nhi\nEOF\nDone soon.\nจากนั้นรายงานผล";
    assert_eq!(
        ToolCall::parse(reply),
        Some(ToolCall::Shell("cat > a.txt <<EOF\nhi\nEOF".into()))
    );
}

#[test]
fn upper_case_marker_glued_to_prose_still_counts() {
    let reply = "แผน: เขียนไฟล์ → อ่าน outputTOOL: SHELL ls -la";
    assert_eq!(ToolCall::parse(reply), Some(ToolCall::Shell("ls -la".into())));
}

#[test]
fn glued_lower_case_word_is_not_a_tool() {
    assert!(ToolCall::parse("see mytool: shell ls").is_none());
}

/// Routine #27's real output: `<code>` as its own tag, and two blocks in
/// one reply.
const CODE_TAG: &str = "<invoke name=\"coding\"><parameter name=\"path\">thai-rag-pipeline/receipt_ocr.py</parameter><code># receipt_ocr.py\nimport json, re\nprint(json.dumps({}))\n</code></invoke><invoke name=\"coding\"><parameter name=\"path\">other.py</parameter><code>second</code></invoke>";

#[test]
fn a_code_tag_is_the_code_parameter() {
    match ToolCall::parse(CODE_TAG) {
        Some(ToolCall::Coding { path, code }) => {
            assert_eq!(path, "thai-rag-pipeline/receipt_ocr.py");
            assert_eq!(code, "# receipt_ocr.py\nimport json, re\nprint(json.dumps({}))");
        }
        other => panic!("expected a coding call, got {other:?}"),
    }
}

#[test]
fn content_holding_the_closing_tag_is_kept_whole() {
    let reply = "<invoke name=\"coding\"><parameter name=\"path\">a.html</parameter><code><pre><code>x</code></pre></code></invoke>";
    match ToolCall::parse(reply) {
        Some(ToolCall::Coding { code, .. }) => assert_eq!(code, "<pre><code>x</code></pre>"),
        other => panic!("expected a coding call, got {other:?}"),
    }
}

/// `mem_share/1/board-list.md` was saved as `# Board\n- project 1 …` with
/// literal backslash-n: a one-line note has no other way to break lines.
#[test]
fn a_one_line_memory_note_gets_real_line_breaks() {
    let reply = r"TOOL: MEMORY share board-list | # Board\n- project 1\n- card 1";
    match ToolCall::parse(reply) {
        Some(ToolCall::Memory { text, .. }) => assert_eq!(text, "# Board\n- project 1\n- card 1"),
        other => panic!("expected a memory call, got {other:?}"),
    }
}

#[test]
fn a_one_line_file_block_gets_real_line_breaks() {
    let reply = r#"<invoke name="coding"><parameter name="path">notes.md</parameter><parameter name="code"># Notes\r\n- one\n- two</parameter></invoke>"#;
    match ToolCall::parse(reply) {
        Some(ToolCall::Coding { code, .. }) => assert_eq!(code, "# Notes\n- one\n- two"),
        other => panic!("expected a coding call, got {other:?}"),
    }
}

#[test]
fn string_escapes_in_a_real_multi_line_file_are_kept() {
    let code = "fn main() {\n    println!(\"a\\nb\");\n}";
    let reply = format!(
        "<invoke name=\"coding\"><parameter name=\"path\">m.rs</parameter><parameter name=\"code\">{code}</parameter></invoke>"
    );
    match ToolCall::parse(&reply) {
        Some(ToolCall::Coding { code: got, .. }) => assert_eq!(got, code),
        other => panic!("expected a coding call, got {other:?}"),
    }
}

/// A real card run (qwen): the bare tag closed with the other form's tag, and
/// `</parameter>` ended up in the file.
#[test]
fn a_bare_tag_closed_as_a_parameter_leaves_no_tag_in_the_file() {
    let reply = "<invoke name=\"coding\"><parameter name=\"path\">NOTES.md</parameter>\n<code>One line.\n</parameter>\n</invoke>";
    match ToolCall::parse(reply) {
        Some(ToolCall::Coding { path, code }) => {
            assert_eq!(path, "NOTES.md");
            assert_eq!(code, "One line.");
        }
        other => panic!("not a coding call: {other:?}"),
    }
}
