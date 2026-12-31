//! Setting up an agent: what to paste where, so it finds this Gradient, and
//! which agents have. Nothing here grants access to a tab; see `agent.rs`.
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

/// Shown after sharing a tab with nobody there; its bar offers the setup.
pub const NOBODY: &str = "This tab is shared, but no agent is connected to Gradient yet.";

/// The apps with a setup of their own in Settings.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum App {
    ClaudeCode,
    Codex,
    Other,
}

impl App {
    pub const ALL: [Self; 3] = [Self::ClaudeCode, Self::Codex, Self::Other];

    pub fn name(self) -> &'static str {
        match self {
            Self::ClaudeCode => "Claude Code",
            Self::Codex => "Codex",
            Self::Other => "Claude app, Cursor and others",
        }
    }

    pub fn steps(self) -> &'static str {
        match self {
            Self::ClaudeCode | Self::Codex => {
                "Paste the command into Terminal once, then start a new session."
            }
            Self::Other => "Add this to the app’s MCP server settings, then restart the app.",
        }
    }

    pub fn copy_label(self) -> &'static str {
        match self {
            Self::Other => "Copy Config",
            _ => "Copy Command",
        }
    }

    /// What to paste, for the Gradient at `program`. `profile` is set when
    /// it runs on a profile of its own; the agent has to be told of it.
    pub fn setup(self, program: &Path, profile: Option<&Path>) -> String {
        let program = program.to_string_lossy();
        let env = profile.map(|dir| format!("GRADIENT_DATA_DIR={}", dir.display()));
        // Beside the everyday Gradient's entry, not in its place.
        let name = if env.is_some() { "gradient-test" } else { "gradient" };
        let command = |start: &str, flag: &str| {
            let env = env
                .as_deref()
                .map(|env| format!(" {flag} {}", quote(env)))
                .unwrap_or_default();
            format!("{start} {name}{env} -- {} mcp", quote(&program))
        };
        match self {
            Self::ClaudeCode => command("claude mcp add --scope user", "-e"),
            Self::Codex => command("codex mcp add", "--env"),
            Self::Other => {
                let mut server = json!({ "command": program, "args": ["mcp"] });
                if let Some(dir) = profile {
                    server["env"] = json!({ "GRADIENT_DATA_DIR": dir });
                }
                serde_json::to_string_pretty(&json!({ "mcpServers": { name: server } }))
                    .unwrap_or_default()
            }
        }
    }
}

/// Where this Gradient is, and its profile if that isn't the usual one.
/// `None` while macOS runs it from a temporary place, as it does an app
/// opened from Downloads: that path is gone once Gradient quits.
pub fn here() -> Option<(PathBuf, Option<PathBuf>)> {
    let program = std::env::current_exe().ok()?;
    if program.components().any(|part| part.as_os_str() == "AppTranslocation") {
        return None;
    }
    Some((program, std::env::var_os("GRADIENT_DATA_DIR").map(PathBuf::from)))
}

fn quote(value: &str) -> String {
    let plain = |c: char| c.is_ascii_alphanumeric() || "/._-=".contains(c);
    if !value.is_empty() && value.chars().all(plain) {
        return value.into();
    }
    format!("'{}'", value.replace('\'', "'\\''"))
}

/// What to call an agent, from how it introduces itself. That's its own
/// word, so it's kept short and plain, and nothing is decided by it.
pub fn agent_name(info: &Value) -> String {
    let id = info["name"].as_str().unwrap_or_default();
    let known = match id {
        "claude-code" => "Claude Code",
        "claude-ai" => "Claude",
        "codex-mcp-client" => "Codex",
        "cursor-vscode" => "Cursor",
        _ => "",
    };
    if !known.is_empty() {
        return known.into();
    }
    let given = info["title"].as_str().unwrap_or(id);
    let name: String = given.chars().filter(|c| c.is_alphanumeric() || " .-_".contains(*c)).take(32).collect();
    match name.trim() {
        "" => "An agent".into(),
        name => name.into(),
    }
}

/// “Claude Code”, “Claude Code and Codex”, “Claude Code and 2 others”.
pub fn names(agents: &[String]) -> Option<String> {
    Some(match agents {
        [] => return None,
        [one] => one.clone(),
        [one, two] => format!("{one} and {two}"),
        [one, rest @ ..] => format!("{one} and {} others", rest.len()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn setups_name_the_program_and_an_unusual_profile() {
        let app = Path::new("/Applications/Gradient.app/Contents/MacOS/gradient");
        assert_eq!(
            App::ClaudeCode.setup(app, None),
            "claude mcp add --scope user gradient -- /Applications/Gradient.app/Contents/MacOS/gradient mcp"
        );
        let odd = Path::new("/tmp/It's here/gradient");
        assert_eq!(
            App::Codex.setup(odd, Some(Path::new("/tmp/a b"))),
            r"codex mcp add gradient-test --env 'GRADIENT_DATA_DIR=/tmp/a b' -- '/tmp/It'\''s here/gradient' mcp"
        );
        let config: Value = serde_json::from_str(&App::Other.setup(app, None)).unwrap();
        assert_eq!(config["mcpServers"]["gradient"]["args"], json!(["mcp"]));
        assert!(config["mcpServers"]["gradient"].get("env").is_none());
    }

    #[test]
    fn agents_are_named_short_and_plain() {
        assert_eq!(agent_name(&json!({"name": "claude-code"})), "Claude Code");
        assert_eq!(agent_name(&json!({"name": "x", "title": "My\nAgent"})), "MyAgent");
        assert_eq!(agent_name(&json!({})), "An agent");
        assert_eq!(agent_name(&json!({"name": "a".repeat(200)})).len(), 32);
        let three = ["A", "B", "C"].map(String::from);
        assert_eq!(names(&three[..2]).unwrap(), "A and B");
        assert_eq!(names(&three).unwrap(), "A and 2 others");
    }
}
