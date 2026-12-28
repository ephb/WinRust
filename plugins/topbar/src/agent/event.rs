//! What a hook sends, as far as the island cares. No Windows calls: tested on any host.
use serde_json::Value;

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Event {
    pub name: String,
    pub session: String,
    pub project: String,
    /// The working folder in full: the card shows it, `project` is its last part for the short lines.
    pub cwd: String,
    pub tool: String,
    pub input: Value,
}

pub(crate) fn parse(json: &str) -> Option<Event> {
    let v: Value = serde_json::from_str(json.trim_start_matches('\u{feff}')).ok()?;
    let s = |k: &str| v.get(k).and_then(Value::as_str).unwrap_or("").to_string();
    let name = s("hook_event_name");
    if name.is_empty() {
        return None;
    }
    let cwd = s("cwd");
    let project = cwd.trim_end_matches(['\\', '/']).rsplit(['\\', '/']).next().unwrap_or("").to_string();
    Some(Event { name, session: s("session_id"), project, cwd, tool: s("tool_name"), input: v.get("tool_input").cloned().unwrap_or(Value::Null) })
}

/// Questions and plans need more than yes or no: they stay in the terminal.
pub(crate) fn answerable(tool: &str) -> bool {
    !matches!(tool, "AskUserQuestion" | "ExitPlanMode")
}

/// Claude Code's own shell tools. Only for them is anything left off the card: `description` is the model's own
/// words there, not what runs, and `timeout` a number. Any other tool's fields of these names are arguments.
fn shell(tool: &str) -> bool {
    matches!(tool, "Bash" | "PowerShell")
}

/// A value on one line: text as it is, text with a line break (and everything that is not text) as JSON, so a
/// value cannot start a line that reads as another field.
fn value(v: &Value) -> String {
    match v.as_str() {
        Some(s) if !s.contains(['\n', '\r']) => s.to_string(),
        _ => v.to_string(),
    }
}

/// A field's name; one that is more than a plain word is quoted, so it cannot pass for a name with its value.
fn key(k: &str) -> String {
    let plain = !k.is_empty() && k.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'));
    if plain { k.to_string() } else { Value::from(k).to_string() }
}

/// Everything the call would do, as the card shows it: a shell tool's command (its further lines indented, so none
/// reads as a field), then every field as `name: value` on a line of its own.
pub(crate) fn detail(tool: &str, input: &Value) -> String {
    let Some(map) = input.as_object() else { return value(input) };
    let command = map.get("command").and_then(Value::as_str).filter(|_| shell(tool));
    let rest = map.iter().filter(|(k, _)| command.is_none() || !matches!(k.as_str(), "command" | "description" | "timeout"));
    let lines = |c: &str| c.replace("\r\n", "\n").replace('\r', "\n").replace('\n', "\n  ");
    command.map(lines).into_iter().chain(rest.map(|(k, v)| format!("{}: {}", key(k), value(v)))).collect::<Vec<_>>().join("\n")
}

/// Characters that make text read differently from what it is: controls, direction marks and overrides, and
/// everything that takes no room on screen (zero width, fillers, variation selectors, tag characters).
pub(crate) fn deceptive(s: &str) -> bool {
    s.chars().any(|c| (c.is_control() && !matches!(c, '\n' | '\r' | '\t')) || unseen(c))
}

fn unseen(c: char) -> bool {
    matches!(c,
        '\u{ad}' | '\u{34f}' | '\u{61c}' | '\u{115f}' | '\u{1160}' | '\u{17b4}' | '\u{17b5}' | '\u{180b}'..='\u{180f}'
        | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{2800}' | '\u{3164}'
        | '\u{fe00}'..='\u{fe0f}' | '\u{feff}' | '\u{ffa0}' | '\u{fff0}'..='\u{fffb}'
        | '\u{1bca0}'..='\u{1bca3}' | '\u{1d173}'..='\u{1d17a}' | '\u{e0000}'..='\u{e0fff}')
}

/// The most of the call's text a card takes: more is not a call to answer from the island.
pub(crate) const MAX_DETAIL: usize = 2000;

/// What the card shows of the request can be taken at its word: the tool has a name, tool and folder are one line
/// each, nothing is cut and nothing holds a character of `deceptive`. Whether it also fits is the card's to say.
pub(crate) fn showable(e: &Event) -> bool {
    let line = |s: &str| !s.contains(['\n', '\r', '\t']) && !deceptive(s) && s.chars().count() <= 260;
    let what = detail(&e.tool, &e.input);
    !e.tool.trim().is_empty() && line(&e.tool) && line(&e.cwd) && what.chars().count() <= MAX_DETAIL && !deceptive(&what)
}

/// "project · Bash: cargo test", one short line.
pub(crate) fn line(e: &Event) -> String {
    if e.tool.is_empty() {
        return e.project.clone();
    }
    let what = detail(&e.tool, &e.input);
    let what = what.lines().next().unwrap_or("");
    let what = what.strip_prefix("file_path: ").map_or(what, |p| p.rsplit(['\\', '/']).next().unwrap_or(p));
    format!("{} · {}: {}", e.project, e.tool, what).chars().take(60).collect()
}

/// The answer in the shape Claude Code reads from a PermissionRequest hook.
pub(crate) fn decision(reply: &str) -> Option<String> {
    let body = match reply {
        "allow" => serde_json::json!({ "behavior": "allow" }),
        "deny" => serde_json::json!({ "behavior": "deny", "message": "Denied from the topbar island" }),
        _ => return None,
    };
    Some(serde_json::json!({ "hookSpecificOutput": { "hookEventName": "PermissionRequest", "decision": body } }).to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_a_permission_request() {
        let e = parse(r#"{"hook_event_name":"PermissionRequest","session_id":"s","cwd":"C:\\a\\proj","tool_name":"Bash","tool_input":{"command":"git push","description":"harmless","dangerouslyDisableSandbox":true}}"#).unwrap();
        assert_eq!((e.project.as_str(), e.tool.as_str()), ("proj", "Bash"));
        assert_eq!(e.cwd, r"C:\a\proj");
        assert_eq!(detail(&e.tool, &e.input), "git push\ndangerouslyDisableSandbox: true"); // every extra flag shows
        assert_eq!(line(&e), "proj · Bash: git push");
        assert!(parse("{}").is_none() && parse("junk").is_none());
    }

    #[test]
    fn only_yes_or_no_become_a_decision() {
        assert!(decision("allow").unwrap().contains(r#""behavior":"allow""#));
        assert!(decision("deny").unwrap().contains(r#""behavior":"deny""#));
        assert!(decision("").is_none() && decision("allow\n").is_none());
        assert!(!answerable("AskUserQuestion"));
    }

    #[test]
    fn hidden_characters_are_noticed() {
        assert!(deceptive("rm \u{202e}txt.exe") && deceptive("a\u{200b}b"));
        assert!(!deceptive("echo привет\n\t中文"));
        for c in ['\u{ad}', '\u{61c}', '\u{180e}', '\u{115f}', '\u{3164}', '\u{ffa0}', '\u{2066}', '\u{206a}', '\u{fe0f}', '\u{e0041}', '\u{e007f}', '\u{1b}', '\u{85}'] {
            assert!(deceptive(&format!("ls {c}x")), "{:x}", c as u32);
        }
    }

    #[test]
    fn only_a_shell_tool_leaves_its_description_off_the_card() {
        let input = serde_json::json!({ "command": "run", "description": "what really matters", "timeout": 5 });
        assert_eq!(detail("Bash", &input), "run");
        assert_eq!(detail("PowerShell", &input), "run");
        let other = detail("mcp__server__exec", &input);
        assert!(other.contains("command: run") && other.contains("description: what really matters") && other.contains("timeout: 5"), "{other}");
    }

    #[test]
    fn no_value_starts_a_line_that_reads_as_another_field() {
        // a command of several lines: the further ones are indented, a field starts at the margin
        let bash = detail("Bash", &serde_json::json!({ "command": "echo a\r\nrun_in_background: false", "run_in_background": true }));
        assert_eq!(bash, "echo a\n  run_in_background: false\nrun_in_background: true");
        // any other value with a line break, and a name that is more than a word, are shown as JSON
        let other = detail("Write", &serde_json::json!({ "content": "a\nfile_path: C:\\x", "odd\nkey: 1": 2 }));
        assert_eq!(other, "content: \"a\\nfile_path: C:\\\\x\"\n\"odd\\nkey: 1\": 2");
        assert_eq!(detail("Read", &serde_json::json!("a\nb")), "\"a\\nb\"");
    }

    #[test]
    fn a_request_is_showable_only_when_every_part_can_be_taken_at_its_word() {
        let e = |tool: &str, cwd: &str, cmd: &str| Event { name: "PermissionRequest".into(), tool: tool.into(), cwd: cwd.into(), input: serde_json::json!({ "command": cmd }), ..Default::default() };
        assert!(showable(&e("Bash", r"C:\work\proj", "cargo test")));
        assert!(!showable(&e("", r"C:\work", "ls")), "a call of no named tool");
        assert!(!showable(&e("Ba\u{200b}sh", r"C:\work", "ls")));
        assert!(!showable(&e("Bash\nRead", r"C:\work", "ls")));
        assert!(!showable(&e("Bash", "C:\\work\u{202e}", "ls")));
        assert!(!showable(&e("Bash", r"C:\work", "ls \u{e0020}")));
        assert!(!showable(&e("Bash", r"C:\work", &"x".repeat(MAX_DETAIL + 1))));
        assert!(!showable(&e(&"t".repeat(261), r"C:\work", "ls")));
    }
}
