//! Connection test of a GitLab integration: the API and the git transport.

use crate::config;
use crate::consts;
use crate::git_allowlist::{
    enforced_entries, gitlab_git_host, GitForgeService, GITLAB_DEFAULT_HOST_URL,
};
use crate::http_client::{build_hardened_client, error_chain};
use reqwest::header::HeaderValue;
use reqwest::StatusCode;
use serde::Serialize;
use speedwave_secret_store::{SecretName, SecretStore};
use std::path::Path;

const API_USER_PATH: &str = "/api/v4/user";
const GIT_LOGIN: &str = "oauth2";
const MISSING_TOKEN: &str = "Brak tokenu: wpisz token albo zapisz integrację z tokenem.";
const TOKEN_NOT_A_HEADER: &str = "Token zawiera znaki niedozwolone w nagłówku.";
const ADDRESS_NOT_A_WEB_URL: &str = "Adres GitLaba musi być adresem http:// lub https://.";
const ADDRESS_WITH_CREDENTIALS: &str = "Adres GitLaba nie może zawierać loginu ani hasła.";
const GIT_NEEDS_HTTPS: &str =
    "Transport git wymaga adresu https://. Zmień adres GitLaba na https://.";
const NO_REPOSITORIES: &str = "Nie udało się przetestować git: brak repozytoriów na liście.";
const WILDCARD_ENTRY: &str =
    "Nie udało się przetestować: wpis z gwiazdką nie wskazuje konkretnego repozytorium.";

/// What the GitLab connection test found, per channel.
#[derive(Debug, PartialEq, Serialize)]
pub struct GitLabTestResult {
    tested_host_url: String,
    api: Outcome,
    git: Outcome,
    repos: Vec<RepoOutcome>,
}

#[derive(Debug, PartialEq, Serialize)]
struct Outcome {
    ok: bool,
    error: Option<String>,
}

#[derive(Debug, PartialEq, Serialize)]
struct RepoOutcome {
    entry: String,
    #[serde(flatten)]
    outcome: Outcome,
}

impl Outcome {
    fn ok() -> Self {
        Self {
            ok: true,
            error: None,
        }
    }

    fn failed(error: impl Into<String>) -> Self {
        Self {
            ok: false,
            error: Some(error.into()),
        }
    }
}

/// Tests the GitLab address and token of a project: the API, and git for each listed repository.
pub async fn test_gitlab_connection(
    project: &str,
    host_url: &str,
    token: Option<&str>,
) -> Result<GitLabTestResult, String> {
    let user_config = config::load_user_config().map_err(|e| e.to_string())?;
    let entry = user_config
        .require_project(project)
        .map_err(|e| e.to_string())?;
    let stored_repositories = entry
        .integrations
        .as_ref()
        .map(|integrations| integrations.repositories_of(GitForgeService::Gitlab))
        .unwrap_or_default();
    let token = match token.map(str::trim).filter(|typed| !typed.is_empty()) {
        Some(typed) => Some(typed.to_string()),
        None => saved_token_in(consts::data_dir(), project),
    };
    log::info!(
        "testing the gitlab connection project={project} repositories={}",
        stored_repositories.len()
    );
    test_connection(host_url, token.as_deref(), stored_repositories).await
}

fn saved_token_in(data_dir: &Path, project: &str) -> Option<String> {
    let name =
        SecretName::integration(project, GitForgeService::Gitlab.config_key(), "token").ok()?;
    match SecretStore::open(data_dir).and_then(|store| store.read(&name)) {
        Ok(token) => token
            .map(|saved| saved.trim().to_string())
            .filter(|saved| !saved.is_empty()),
        Err(_) => {
            log::warn!("could not read the saved gitlab token");
            None
        }
    }
}

async fn test_connection(
    host_url: &str,
    token: Option<&str>,
    stored_repositories: &[String],
) -> Result<GitLabTestResult, String> {
    let host_url = host_url_or_default(host_url);
    let client = build_hardened_client(concat!("Speedwave/", env!("SPEEDWAVE_VERSION")), None)?;
    let git_host = gitlab_git_host(&host_url);
    let Some(token) = token else {
        let git = match git_host {
            Some(_) => Outcome::failed(MISSING_TOKEN),
            None => Outcome::failed(GIT_NEEDS_HTTPS),
        };
        return Ok(GitLabTestResult {
            tested_host_url: host_url,
            api: Outcome::failed(MISSING_TOKEN),
            git,
            repos: Vec::new(),
        });
    };
    let api = api_outcome(&client, &host_url, token).await;
    let (git, repos) = match git_host {
        Some(host) => {
            let (entries, _) = enforced_entries(stored_repositories, &host);
            git_outcome(&client, &host.base_url(), token, &entries).await
        }
        None => (Outcome::failed(GIT_NEEDS_HTTPS), Vec::new()),
    };
    Ok(GitLabTestResult {
        tested_host_url: host_url,
        api,
        git,
        repos,
    })
}

fn host_url_or_default(host_url: &str) -> String {
    match host_url.trim().trim_end_matches('/') {
        "" => GITLAB_DEFAULT_HOST_URL.to_string(),
        typed => typed.to_string(),
    }
}

async fn api_outcome(client: &reqwest::Client, host_url: &str, token: &str) -> Outcome {
    let Some(address) = url::Url::parse(host_url)
        .ok()
        .filter(|url| matches!(url.scheme(), "http" | "https"))
    else {
        return Outcome::failed(ADDRESS_NOT_A_WEB_URL);
    };
    if !address.username().is_empty() || address.password().is_some() {
        return Outcome::failed(ADDRESS_WITH_CREDENTIALS);
    }
    let Ok(mut header) = HeaderValue::from_str(token) else {
        return Outcome::failed(TOKEN_NOT_A_HEADER);
    };
    header.set_sensitive(true);
    let url = format!("{host_url}{API_USER_PATH}");
    match client
        .get(&url)
        .header("PRIVATE-TOKEN", header)
        .send()
        .await
    {
        Ok(response) => api_status_outcome(response.status(), &url),
        Err(e) => Outcome::failed(format!(
            "Nie udało się połączyć z GitLabem pod {host_url}: {}.",
            error_chain(&e.without_url())
        )),
    }
}

fn api_status_outcome(status: StatusCode, url: &str) -> Outcome {
    let code = status.as_u16();
    match status {
        status if status.is_success() => Outcome::ok(),
        StatusCode::UNAUTHORIZED => Outcome::failed(format!(
            "GitLab API odpowiedział {code} pod {url}. Token jest nieprawidłowy lub wygasł."
        )),
        StatusCode::FORBIDDEN => Outcome::failed(format!(
            "GitLab API odpowiedział {code} pod {url}. Token nie ma wymaganych uprawnień."
        )),
        StatusCode::NOT_FOUND => Outcome::failed(format!(
            "GitLab API odpowiedział {code} pod {url}. Sprawdź adres GitLaba."
        )),
        status if status.is_redirection() => Outcome::failed(format!(
            "GitLab API odpowiedział przekierowaniem ({status}) pod {url}. Sprawdź adres GitLaba, na przykład https:// zamiast http://."
        )),
        _ => Outcome::failed(format!(
            "GitLab API odpowiedział statusem {code} pod {url}."
        )),
    }
}

async fn git_outcome(
    client: &reqwest::Client,
    base_url: &str,
    token: &str,
    entries: &[String],
) -> (Outcome, Vec<RepoOutcome>) {
    if entries.is_empty() {
        return (Outcome::failed(NO_REPOSITORIES), Vec::new());
    }
    let mut repos = Vec::with_capacity(entries.len());
    for entry in entries {
        repos.push(RepoOutcome {
            entry: entry.clone(),
            outcome: repo_outcome(client, base_url, token, entry).await,
        });
    }
    (Outcome::ok(), repos)
}

async fn repo_outcome(
    client: &reqwest::Client,
    base_url: &str,
    token: &str,
    entry: &str,
) -> Outcome {
    if entry.contains('*') {
        return Outcome::failed(WILDCARD_ENTRY);
    }
    let Some(url) = upload_pack_url(base_url, entry) else {
        return Outcome::failed(format!(
            "Nie udało się zbudować adresu repozytorium {entry}."
        ));
    };
    match client
        .get(url)
        .basic_auth(GIT_LOGIN, Some(token))
        .send()
        .await
    {
        Ok(response) => repo_status_outcome(response.status(), entry),
        Err(e) => Outcome::failed(format!(
            "Nie udało się połączyć z GitLabem dla repozytorium {entry}: {}.",
            error_chain(&e.without_url())
        )),
    }
}

fn upload_pack_url(base_url: &str, entry: &str) -> Option<url::Url> {
    let mut url = url::Url::parse(base_url).ok()?;
    url.path_segments_mut()
        .ok()?
        .pop_if_empty()
        .extend(format!("{entry}.git").split('/'))
        .extend(["info", "refs"]);
    url.query_pairs_mut()
        .append_pair("service", "git-upload-pack");
    Some(url)
}

fn repo_status_outcome(status: StatusCode, entry: &str) -> Outcome {
    let code = status.as_u16();
    match status {
        status if status.is_success() => Outcome::ok(),
        StatusCode::UNAUTHORIZED => Outcome::failed(format!(
            "GitLab odrzucił token dla repozytorium {entry} ({code}). Sprawdź token."
        )),
        StatusCode::FORBIDDEN => Outcome::failed(format!(
            "Token nie ma dostępu do repozytorium {entry} ({code})."
        )),
        StatusCode::NOT_FOUND => Outcome::failed(format!(
            "GitLab nie zna repozytorium {entry} ({code}). Sprawdź nazwę repozytorium, adres GitLaba i dostęp tokenu."
        )),
        status if status.is_redirection() => Outcome::failed(format!(
            "GitLab przekierował żądanie dla repozytorium {entry} ({status}). Sprawdź adres GitLaba."
        )),
        _ => Outcome::failed(format!(
            "GitLab odpowiedział statusem {code} dla repozytorium {entry}."
        )),
    }
}

#[cfg(test)]
#[expect(clippy::unwrap_used, reason = "test code")]
mod tests {
    use super::*;

    const TOKEN: &str = "glpat-test";
    const BASIC_OAUTH2_TOKEN: &str = "Basic b2F1dGgyOmdscGF0LXRlc3Q=";

    async fn api_outcome_at(status: usize) -> (Outcome, String) {
        let mut server = mockito::Server::new_async().await;
        let _mock = server
            .mock("GET", "/api/v4/user")
            .with_status(status)
            .create_async()
            .await;
        let result = test_connection(&server.url(), Some(TOKEN), &[])
            .await
            .unwrap();
        (result.api, server.url())
    }

    fn client() -> reqwest::Client {
        crate::http_client::build_hardened_client("test-agent", None).unwrap()
    }

    fn entries(list: &[&str]) -> Vec<String> {
        list.iter().map(|e| e.to_string()).collect()
    }

    #[tokio::test]
    async fn the_api_is_ok_when_the_token_reads_its_user() {
        let mut server = mockito::Server::new_async().await;
        let mock = server
            .mock("GET", "/api/v4/user")
            .match_header("private-token", TOKEN)
            .with_status(200)
            .with_body("{}")
            .create_async()
            .await;

        let result = test_connection(&server.url(), Some(TOKEN), &[])
            .await
            .unwrap();

        assert_eq!(result.api, Outcome::ok());
        mock.assert_async().await;
    }

    #[tokio::test]
    async fn a_401_from_the_api_blames_the_token() {
        let (api, url) = api_outcome_at(401).await;
        assert_eq!(
            api,
            Outcome::failed(format!(
                "GitLab API odpowiedział 401 pod {url}/api/v4/user. Token jest nieprawidłowy lub wygasł."
            ))
        );
    }

    #[tokio::test]
    async fn a_403_from_the_api_blames_the_permissions() {
        let (api, url) = api_outcome_at(403).await;
        assert_eq!(
            api,
            Outcome::failed(format!(
                "GitLab API odpowiedział 403 pod {url}/api/v4/user. Token nie ma wymaganych uprawnień."
            ))
        );
    }

    #[tokio::test]
    async fn a_404_from_the_api_blames_the_address() {
        let (api, url) = api_outcome_at(404).await;
        assert_eq!(
            api,
            Outcome::failed(format!(
                "GitLab API odpowiedział 404 pod {url}/api/v4/user. Sprawdź adres GitLaba."
            ))
        );
    }

    #[tokio::test]
    async fn a_redirect_from_the_api_is_an_error_that_names_the_status() {
        let (api, url) = api_outcome_at(302).await;
        assert_eq!(
            api,
            Outcome::failed(format!(
                "GitLab API odpowiedział przekierowaniem (302 Found) pod {url}/api/v4/user. Sprawdź adres GitLaba, na przykład https:// zamiast http://."
            ))
        );
    }

    #[tokio::test]
    async fn another_status_from_the_api_is_reported_with_its_code() {
        let (api, url) = api_outcome_at(500).await;
        assert_eq!(
            api,
            Outcome::failed(format!(
                "GitLab API odpowiedział statusem 500 pod {url}/api/v4/user."
            ))
        );
    }

    #[tokio::test]
    async fn an_unreachable_api_says_the_connection_failed() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        drop(listener);

        let result = test_connection(&format!("http://127.0.0.1:{port}"), Some(TOKEN), &[])
            .await
            .unwrap();

        let error = result.api.error.unwrap();
        assert!(!result.api.ok);
        assert!(
            error.starts_with(&format!(
                "Nie udało się połączyć z GitLabem pod http://127.0.0.1:{port}"
            )),
            "{error}"
        );
        assert!(error.contains("os error"), "{error}");
    }

    #[tokio::test]
    async fn a_token_that_cannot_be_a_header_is_reported_without_a_request() {
        let result = test_connection("http://127.0.0.1:9", Some("bad\ntoken"), &[])
            .await
            .unwrap();

        assert_eq!(
            result.api,
            Outcome::failed("Token zawiera znaki niedozwolone w nagłówku.")
        );
    }

    #[tokio::test]
    async fn the_form_address_is_tested_and_shown_with_its_sub_path() {
        let mut server = mockito::Server::new_async().await;
        let mock = server
            .mock("GET", "/projA/api/v4/user")
            .with_status(404)
            .create_async()
            .await;
        let typed = format!("  {}/projA/ ", server.url());

        let result = test_connection(&typed, Some(TOKEN), &[]).await.unwrap();

        let tested = format!("{}/projA", server.url());
        assert_eq!(result.tested_host_url, tested);
        assert_eq!(
            result.api,
            Outcome::failed(format!(
                "GitLab API odpowiedział 404 pod {tested}/api/v4/user. Sprawdź adres GitLaba."
            ))
        );
        mock.assert_async().await;
    }

    #[tokio::test]
    async fn an_http_address_with_a_good_token_has_a_working_api_and_a_git_error() {
        let mut server = mockito::Server::new_async().await;
        let _mock = server
            .mock("GET", "/api/v4/user")
            .with_status(200)
            .create_async()
            .await;

        let result = test_connection(&server.url(), Some(TOKEN), &entries(&["grupa/repo"]))
            .await
            .unwrap();

        assert_eq!(result.api, Outcome::ok());
        assert_eq!(
            result.git,
            Outcome::failed(
                "Transport git wymaga adresu https://. Zmień adres GitLaba na https://."
            )
        );
        assert!(result.repos.is_empty());
    }

    #[tokio::test]
    async fn an_address_with_a_login_or_password_is_refused_without_a_request() {
        for typed in [
            "https://user:secret@127.0.0.1:9",
            "http://user@127.0.0.1:9/gitlab",
            "https://:secret@127.0.0.1:9",
        ] {
            let result = test_connection(typed, Some(TOKEN), &[]).await.unwrap();

            assert_eq!(
                result.api,
                Outcome::failed("Adres GitLaba nie może zawierać loginu ani hasła."),
                "{typed}"
            );
        }
    }

    #[tokio::test]
    async fn an_http_address_without_a_token_reports_the_https_requirement_for_git() {
        let result = test_connection("http://127.0.0.1:9", None, &[])
            .await
            .unwrap();

        assert_eq!(
            result.api,
            Outcome::failed("Brak tokenu: wpisz token albo zapisz integrację z tokenem.")
        );
        assert_eq!(
            result.git,
            Outcome::failed(
                "Transport git wymaga adresu https://. Zmień adres GitLaba na https://."
            )
        );
    }

    #[tokio::test]
    async fn without_a_token_nothing_is_requested_and_both_channels_say_so() {
        let result = test_connection("https://127.0.0.1:9", None, &[])
            .await
            .unwrap();

        let missing = "Brak tokenu: wpisz token albo zapisz integrację z tokenem.";
        assert_eq!(result.api, Outcome::failed(missing));
        assert_eq!(result.git, Outcome::failed(missing));
        assert!(result.repos.is_empty());
    }

    #[tokio::test]
    async fn each_concrete_repository_is_fetched_as_git_upload_pack_with_basic_auth() {
        let mut server = mockito::Server::new_async().await;
        let mock = server
            .mock(
                "GET",
                "/gitlab/grupa/repo.git/info/refs?service=git-upload-pack",
            )
            .match_header("authorization", BASIC_OAUTH2_TOKEN)
            .with_status(200)
            .create_async()
            .await;

        let (git, repos) = git_outcome(
            &client(),
            &format!("{}/gitlab", server.url()),
            TOKEN,
            &entries(&["grupa/repo"]),
        )
        .await;

        assert_eq!(git, Outcome::ok());
        assert_eq!(
            repos,
            vec![RepoOutcome {
                entry: "grupa/repo".to_string(),
                outcome: Outcome::ok()
            }]
        );
        mock.assert_async().await;
    }

    #[tokio::test]
    async fn a_rejected_token_is_an_access_error_on_every_repository() {
        let mut server = mockito::Server::new_async().await;
        let _mock = server
            .mock("GET", mockito::Matcher::Any)
            .with_status(401)
            .create_async()
            .await;

        let (_, repos) = git_outcome(
            &client(),
            &server.url(),
            TOKEN,
            &entries(&["grupa/a", "grupa/b"]),
        )
        .await;

        assert_eq!(
            repos,
            vec![
                RepoOutcome {
                    entry: "grupa/a".to_string(),
                    outcome: Outcome::failed(
                        "GitLab odrzucił token dla repozytorium grupa/a (401). Sprawdź token."
                    )
                },
                RepoOutcome {
                    entry: "grupa/b".to_string(),
                    outcome: Outcome::failed(
                        "GitLab odrzucił token dla repozytorium grupa/b (401). Sprawdź token."
                    )
                },
            ]
        );
    }

    #[tokio::test]
    async fn a_403_and_a_404_name_different_causes_for_a_repository() {
        let mut server = mockito::Server::new_async().await;
        let _forbidden = server
            .mock(
                "GET",
                "/grupa/zamkniete.git/info/refs?service=git-upload-pack",
            )
            .with_status(403)
            .create_async()
            .await;
        let _missing = server
            .mock("GET", "/grupa/brak.git/info/refs?service=git-upload-pack")
            .with_status(404)
            .create_async()
            .await;

        let (_, repos) = git_outcome(
            &client(),
            &server.url(),
            TOKEN,
            &entries(&["grupa/zamkniete", "grupa/brak"]),
        )
        .await;

        assert_eq!(
            repos[0].outcome,
            Outcome::failed("Token nie ma dostępu do repozytorium grupa/zamkniete (403).")
        );
        assert_eq!(
            repos[1].outcome,
            Outcome::failed(
                "GitLab nie zna repozytorium grupa/brak (404). Sprawdź nazwę repozytorium, adres GitLaba i dostęp tokenu."
            )
        );
    }

    #[tokio::test]
    async fn a_redirect_and_another_status_on_a_repository_are_reported() {
        let mut server = mockito::Server::new_async().await;
        let _moved = server
            .mock("GET", "/grupa/stare.git/info/refs?service=git-upload-pack")
            .with_status(301)
            .create_async()
            .await;
        let _broken = server
            .mock("GET", "/grupa/awaria.git/info/refs?service=git-upload-pack")
            .with_status(502)
            .create_async()
            .await;

        let (_, repos) = git_outcome(
            &client(),
            &server.url(),
            TOKEN,
            &entries(&["grupa/stare", "grupa/awaria"]),
        )
        .await;

        assert_eq!(
            repos[0].outcome,
            Outcome::failed(
                "GitLab przekierował żądanie dla repozytorium grupa/stare (301 Moved Permanently). Sprawdź adres GitLaba."
            )
        );
        assert_eq!(
            repos[1].outcome,
            Outcome::failed("GitLab odpowiedział statusem 502 dla repozytorium grupa/awaria.")
        );
    }

    #[tokio::test]
    async fn an_unreachable_git_host_is_an_error_on_the_repository() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        drop(listener);

        let (_, repos) = git_outcome(
            &client(),
            &format!("http://127.0.0.1:{port}"),
            TOKEN,
            &entries(&["grupa/repo"]),
        )
        .await;

        let error = repos[0].outcome.error.clone().unwrap();
        assert!(
            error.starts_with("Nie udało się połączyć z GitLabem dla repozytorium grupa/repo"),
            "{error}"
        );
    }

    #[tokio::test]
    async fn a_wildcard_entry_cannot_be_tested_and_says_what_is_missing() {
        let (git, repos) = git_outcome(
            &client(),
            "http://127.0.0.1:9",
            TOKEN,
            &entries(&["grupa/*"]),
        )
        .await;

        assert_eq!(git, Outcome::ok());
        assert_eq!(
            repos,
            vec![RepoOutcome {
                entry: "grupa/*".to_string(),
                outcome: Outcome::failed(
                    "Nie udało się przetestować: wpis z gwiazdką nie wskazuje konkretnego repozytorium."
                )
            }]
        );
    }

    #[tokio::test]
    async fn an_empty_repository_list_is_a_git_error() {
        let (git, repos) = git_outcome(&client(), "http://127.0.0.1:9", TOKEN, &[]).await;

        assert_eq!(
            git,
            Outcome::failed("Nie udało się przetestować git: brak repozytoriów na liście.")
        );
        assert!(repos.is_empty());
    }

    #[tokio::test]
    async fn an_address_without_a_scheme_is_reported_without_a_request() {
        let result = test_connection("gitlab.example.com", Some(TOKEN), &[])
            .await
            .unwrap();

        assert_eq!(
            result.api,
            Outcome::failed("Adres GitLaba musi być adresem http:// lub https://.")
        );
    }

    #[test]
    fn the_result_serialises_to_the_shape_the_desktop_reads() {
        let result = GitLabTestResult {
            tested_host_url: "https://gitlab.example.com/projA".to_string(),
            api: Outcome::failed("api"),
            git: Outcome::ok(),
            repos: vec![RepoOutcome {
                entry: "grupa/repo".to_string(),
                outcome: Outcome::ok(),
            }],
        };

        assert_eq!(
            serde_json::to_value(&result).unwrap(),
            serde_json::json!({
                "tested_host_url": "https://gitlab.example.com/projA",
                "api": { "ok": false, "error": "api" },
                "git": { "ok": true, "error": null },
                "repos": [{ "entry": "grupa/repo", "ok": true, "error": null }]
            })
        );
    }

    #[test]
    fn the_saved_token_is_read_from_the_secret_store() {
        let dir = tempfile::tempdir().unwrap();
        let name =
            speedwave_secret_store::SecretName::integration("proj", "gitlab", "token").unwrap();
        speedwave_secret_store::SecretStore::open(dir.path())
            .unwrap()
            .write(&name, "glpat-saved")
            .unwrap();

        assert_eq!(
            saved_token_in(dir.path(), "proj").as_deref(),
            Some("glpat-saved")
        );
        assert_eq!(saved_token_in(dir.path(), "other"), None);
    }
}
