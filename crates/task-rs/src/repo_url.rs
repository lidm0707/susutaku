//! A project's bound git repository: a validated https URL and the folder it
//! is cloned into. The URL ends up in a shell command inside the sandbox, so
//! only plain URL characters pass, and never a credential.

pub const REPO_URL_MAX_CHARS: usize = 300;
const HTTPS: &str = "https://";
const GITHUB_BASE: &str = "https://github.com/";
const GIT_SUFFIX: &str = ".git";
const SHORTHAND_PARTS: usize = 2;
/// Host + at least owner + name.
const MIN_PARTS: usize = 3;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepoUrl(String);

impl RepoUrl {
    /// Accepts `https://host/owner/name(.git)`, `github.com/owner/name` or
    /// the GitHub shorthand `owner/name`.
    pub fn parse(text: &str) -> Result<Self, String> {
        let text = text.trim().trim_end_matches('/');
        if text.len() > REPO_URL_MAX_CHARS {
            return Err(format!(
                "repository URL over {REPO_URL_MAX_CHARS} characters"
            ));
        }
        let full = if text.starts_with(HTTPS) {
            text.to_owned()
        } else if text.contains(':') {
            return Err("use an https:// repository URL (no ssh, no http)".to_owned());
        } else if text.split('/').count() == SHORTHAND_PARTS {
            format!("{GITHUB_BASE}{text}")
        } else {
            format!("{HTTPS}{text}")
        };
        let path = &full[HTTPS.len()..];
        if path.contains('@') {
            return Err(
                "leave tokens out of the URL — connect the agent's GitHub account instead"
                    .to_owned(),
            );
        }
        let parts: Vec<&str> = path.split('/').collect();
        let plain = |p: &&str| {
            !p.is_empty()
                && !p.starts_with(['.', '-'])
                && p.chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
        };
        // only the host may carry a port
        let host = parts[0].split_once(':').map_or(parts[0], |(h, _)| h);
        let port_ok = parts[0]
            .split_once(':')
            .is_none_or(|(_, p)| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()));
        let ok = parts.len() >= MIN_PARTS
            && host.contains('.')
            && port_ok
            && plain(&host)
            && parts[1..].iter().all(plain);
        let url = Self(full);
        if !ok || url.dir().is_empty() {
            return Err("not a repository URL (use https://github.com/owner/name)".to_owned());
        }
        Ok(url)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Folder name `git clone` uses: the last path part without `.git`.
    pub fn dir(&self) -> &str {
        let last = self.0.rsplit('/').next().unwrap_or_default();
        last.strip_suffix(GIT_SUFFIX).unwrap_or(last)
    }
}
