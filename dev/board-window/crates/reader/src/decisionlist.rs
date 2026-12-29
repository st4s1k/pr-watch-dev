use std::path::{Path, PathBuf};

const TITLES: &str = r"sed -n '/\[(Retired/!s/^- \*\*\[\(.*\)\](decisions.*/\1/p'";
const FILE_OF_A_TITLE: &str = r#"grep -lF "<some words of the title>""#;

pub struct DecisionList;

impl DecisionList {
    pub fn dev_repo_of(tools: &str, repo: &str) -> PathBuf {
        let tools_path = Path::new(tools);
        if let Some(parent) = tools_path.parent().filter(|p| !p.as_os_str().is_empty()) {
            if parent.join(".git").exists() || tools_path.file_name().is_some_and(|n| n == "dev") {
                return parent.to_path_buf();
            }
        }
        PathBuf::from(repo)
    }

    pub fn read(dev_repo: &Path, app_repo: &Path) -> Result<String, (PathBuf, std::io::Error)> {
        let primary = dev_repo.join("DECISIONS.md");
        match std::fs::read_to_string(&primary) {
            Ok(text) => Ok(text),
            Err(err) => {
                if dev_repo != app_repo {
                    if let Ok(text) = std::fs::read_to_string(app_repo.join("DECISIONS.md")) {
                        return Ok(text);
                    }
                }
                Err((primary, err))
            }
        }
    }

    pub fn titles_in(folder: &Path) -> String {
        format!("{TITLES} {}", folder.join("DECISIONS.md").display())
    }

    pub fn file_of_a_title_in(folder: &Path) -> String {
        format!(
            "{FILE_OF_A_TITLE} {}",
            folder.join("decisions/*.md").display()
        )
    }

    pub fn ask_in(folder: &Path) -> String {
        format!(
            "titles in force: `{}`; a title's file: `{}`",
            Self::titles_in(folder),
            Self::file_of_a_title_in(folder)
        )
    }

    pub fn titles_on_main(repo: &Path) -> String {
        format!(
            "git -C {} show origin/main:DECISIONS.md | {TITLES}",
            repo.display()
        )
    }

    pub fn file_of_a_title_on_main(repo: &Path) -> String {
        format!(
            "git -C {} {FILE_OF_A_TITLE} origin/main -- decisions/",
            repo.display()
        )
    }

    pub fn ask_on_main(repo: &Path) -> String {
        format!(
            "{} lists the titles in force; {} names a title's file, open the ones an item touches",
            Self::titles_on_main(repo),
            Self::file_of_a_title_on_main(repo)
        )
    }
}
