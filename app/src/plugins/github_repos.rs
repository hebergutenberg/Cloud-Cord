//! Pure logic for GitHubRepos (`src/equicordplugins/githubRepos`, GPL-3.0-or-later):
//! parses public GitHub repository payloads, sorts by stars, and maps language accent colors.

use serde_json::Value;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RepoInfo {
    pub id: u64,
    pub name: String,
    pub description: Option<String>,
    pub html_url: String,
    pub stargazers_count: u64,
    pub language: Option<String>,
}

pub(crate) fn user_repos_by_id_url(github_id: &str) -> String {
    format!("https://api.github.com/user/{github_id}/repos?sort=stars&direction=desc&per_page=30")
}

pub(crate) fn user_repos_by_name_url(username: &str) -> String {
    format!("https://api.github.com/users/{username}/repos?sort=stars&direction=desc&per_page=30")
}

/// Parse GitHub REST API repository array and sort by descending star count.
pub(crate) fn parse_repos(body: &Value) -> Vec<RepoInfo> {
    let mut repos: Vec<RepoInfo> = body
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|item| {
            let id = item["id"].as_u64()?;
            let name = item["name"].as_str()?.to_owned();
            let html_url = item["html_url"].as_str()?.to_owned();
            let description = item["description"]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned);
            let stargazers_count = item["stargazers_count"].as_u64().unwrap_or(0);
            let language = item["language"]
                .as_str()
                .filter(|s| !s.is_empty())
                .map(str::to_owned);
            Some(RepoInfo {
                id,
                name,
                description,
                html_url,
                stargazers_count,
                language,
            })
        })
        .collect();
    repos.sort_by_key(|a| std::cmp::Reverse(a.stargazers_count));
    repos
}

/// Representative GitHub Linguist language colors for the metadata badge dot.
pub(crate) fn language_color(lang: &str) -> u32 {
    match lang {
        "Rust" => 0xdea584,
        "TypeScript" => 0x3178c6,
        "JavaScript" => 0xf1e05a,
        "Python" => 0x3572a5,
        "Go" => 0x00add8,
        "C" => 0x555555,
        "C++" => 0xf34b7d,
        "C#" => 0x178600,
        "Java" => 0xb07219,
        "Kotlin" => 0xa97bff,
        "Swift" => 0xf05138,
        "Ruby" => 0x701516,
        "PHP" => 0x4f5d95,
        "HTML" => 0xe34c26,
        "CSS" => 0x663399,
        "Shell" => 0x89e051,
        "Lua" => 0x000080,
        "Zig" => 0xec915c,
        "Nix" => 0x7e7eff,
        "Dart" => 0x00b4ab,
        _ => 0x8b949e,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_and_sorts_repos_by_stars() {
        let body = json!([
            {"id": 1, "name": "low", "html_url": "https://github.com/a/low", "stargazers_count": 3, "language": "Python"},
            {"id": 2, "name": "top", "html_url": "https://github.com/a/top", "description": "Fast", "stargazers_count": 99, "language": "Rust"}
        ]);
        let parsed = parse_repos(&body);
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0].name, "top");
        assert_eq!(parsed[0].stargazers_count, 99);
        assert_eq!(language_color("Rust"), 0xdea584);
    }
}
