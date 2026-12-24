// Classify the process snapshot independently of the Windows API. An unreadable
// writer is a conflict, never an implicit target of a desktop restart.
use std::collections::HashMap;
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Process {
    pub pid: u32,
    pub parent: u32,
    pub name: String,
    pub path: String,
    pub created: u64,
}

pub fn is_codex_app_id(id: &str) -> bool {
    id.to_ascii_lowercase()
        .strip_prefix("openai.codex_")
        .and_then(|s| s.strip_suffix("!app"))
        .is_some_and(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric()))
}
fn under(path: &str, root: &str) -> bool {
    !root.is_empty()
        && path
            .strip_prefix(root.trim_end_matches('\\'))
            .is_some_and(|s| s.starts_with('\\'))
}
impl Process {
    pub fn writer(&self) -> bool {
        let path = self.path.to_ascii_lowercase();
        self.name.eq_ignore_ascii_case("codex.exe")
            || self.name.eq_ignore_ascii_case("chatgpt.exe")
                && (path.is_empty()
                    || path.contains(r"\openai.codex_")
                    || path.contains(r"\openai\codex\"))
    }
    pub fn can_confirm(&self) -> bool {
        self.name.eq_ignore_ascii_case("codex.exe")
            && self.created != 0
            && self.path.to_ascii_lowercase().ends_with(r"\codex.exe")
    }
    fn desktop(&self, packages: &[String], local: &str) -> bool {
        let path = self.path.to_ascii_lowercase();
        if !self.writer() || self.created == 0 || path.is_empty() {
            return false;
        }
        // Only desktop entry points own a tree. A packaged CLI launched
        // independently from app\resources must never be treated as a desktop.
        packages.iter().any(|root| {
            !root.is_empty()
                && path.strip_prefix(root).is_some_and(|suffix| {
                    matches!(
                        suffix,
                        r"\app\chatgpt.exe" | r"\app\codex.exe" | r"\codex.exe" | r"\chatgpt.exe"
                    )
                })
        }) || under(&path, local) && !under(&path, &format!(r"{local}\bin"))
    }
}
#[derive(Default)]
pub struct Plan {
    pub desktop: Vec<Process>,
    pub conflicts: Vec<Process>,
}
pub fn plan(all: &[Process], roots: &[&str], local: &str) -> Plan {
    let packages: Vec<_> = roots
        .iter()
        .map(|p| {
            p.strip_prefix(r"\\?\")
                .unwrap_or(p)
                .trim_end_matches('\\')
                .to_ascii_lowercase()
        })
        .collect();
    let local = local.to_ascii_lowercase();
    let mut owned = HashMap::new();
    for p in all.iter().filter(|p| p.desktop(&packages, &local)) {
        owned.insert(p.pid, p.created);
    }
    // Ignore stale parent PIDs if the parent was created after the child.
    loop {
        let n = owned.len();
        for p in all {
            if p.created != 0 && owned.get(&p.parent).is_some_and(|t| *t <= p.created) {
                owned.insert(p.pid, p.created);
            }
        }
        if n == owned.len() {
            break;
        }
    }
    let mut result = Plan::default();
    for p in all.iter().filter(|p| p.writer()) {
        if owned.contains_key(&p.pid) {
            result.desktop.push(p.clone())
        } else {
            result.conflicts.push(p.clone())
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    const ROOT: &str = r"C:\Program Files\WindowsApps\OpenAI.Codex_1";
    const LOCAL: &str = r"C:\User\OpenAI\Codex";
    fn process(pid: u32, parent: u32, path: &str) -> Process {
        Process {
            pid,
            parent,
            name: path.rsplit('\\').next().unwrap().to_string(),
            path: path.to_string(),
            created: pid as u64,
        }
    }
    #[test]
    fn only_registered_codex_ids() {
        assert!(is_codex_app_id("OpenAI.Codex_abc123!App"));
        for id in [
            "OpenAI.Codex_!App",
            "OpenAI.Codex_a!Other",
            "Other.Codex_a!App",
            r"OpenAI.Codex_a\tool!App",
        ] {
            assert!(!is_codex_app_id(id))
        }
    }
    #[test]
    fn store_junction_matches_only_the_registered_desktop_and_its_children() {
        let disk = r"\\?\D:\WindowsApps\OpenAI.Codex_1";
        let desktop = r"D:\WindowsApps\OpenAI.Codex_1\app\ChatGPT.exe";
        let cli = r"D:\WindowsApps\OpenAI.Codex_1\app\resources\codex.exe";
        let all = vec![
            process(2, 1, desktop),
            process(3, 2, desktop),
            process(4, 3, cli),
            process(5, 2, cli),
            process(6, 1, cli), // same binary, independent session
            process(7, 1, r"D:\WindowsApps\OpenAI.Codex_10\app\ChatGPT.exe"),
            process(8, 1, r"D:\WindowsApps\OpenAI.Codex_1\other\codex.exe"),
            process(9, 1, r"C:\Other\ChatGPT.exe"),
        ];
        assert!(plan(&all, &[ROOT], LOCAL).desktop.is_empty());
        let result = plan(&all, &[ROOT, disk], LOCAL);
        assert_eq!(result.desktop, all[..4]);
        assert_eq!(result.conflicts, all[4..7]);
    }

    #[test]
    fn descendants_and_independent_cli_are_distinct() {
        let mut all = vec![
            process(8, 7, r"C:\bin\codex.exe"),
            process(7, 6, r"C:\bin\helper.exe"),
            process(6, 0, &format!(r"{ROOT}\app\Codex.exe")),
            process(4, 6, r"C:\bin\codex.exe"),
            process(10, 0, &format!(r"{ROOT}0\Codex.exe")),
            process(11, 0, &format!(r"{LOCAL}\bin\1\codex.exe")),
            process(12, 0, r"C:\ChatGPT\ChatGPT.exe"),
            process(13, 0, &format!(r"{LOCAL}\ChatGPT.exe")),
        ];
        let mut unknown = process(14, 0, r"C:\bin\codex.exe");
        unknown.path.clear();
        unknown.created = 0;
        all.push(unknown);
        let p = plan(&all, &[ROOT], LOCAL);
        assert_eq!(
            p.desktop.iter().map(|v| v.pid).collect::<Vec<_>>(),
            vec![8, 6, 13]
        );
        assert_eq!(
            p.conflicts.iter().map(|v| v.pid).collect::<Vec<_>>(),
            vec![4, 10, 11, 14]
        );
        assert!(p.conflicts[0].can_confirm());
        assert!(!p.conflicts[3].can_confirm());
        assert!(plan(&all, &[], "").desktop.is_empty());
    }
}
