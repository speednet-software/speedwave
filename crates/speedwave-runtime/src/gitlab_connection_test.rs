//! Connection test of a GitLab integration: the API and the git transport.

use crate::config;
use crate::consts;
use crate::git_allowlist::{
    enforced_entries, gitlab_git_host, gitlab_host_url_or_default, GitForgeService, GitHost,
    GitHostRefusal,
};
use crate::http_client::{build_hardened_client, error_chain};
use crate::url_validation::{is_private_on_premise, validate_url, PrivatePolicy};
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
const ADDRESS_NOT_ALLOWED: &str =
    "Adres GitLaba wskazuje na adres, który jest zablokowany (localhost, loopback lub link-local).";
const SAVED_TOKEN_OVER_HTTP: &str = "Zapisany token nie jest wysyłany po http: wpisz token w formularzu albo zmień adres na https://.";
const GIT_NEEDS_HTTPS: &str =
    "Transport git wymaga adresu https://. Zmień adres GitLaba na https://.";
const GIT_SUB_PATH_NOT_PLAIN: &str = "Transport git nie obsłuży podścieżki w adresie GitLaba: może mieć tylko litery, cyfry i znaki . _ ~ - (segment nie zaczyna się od kropki).";
const ENTRY_OFF_ADDRESS: &str =
    "Wpis nie pasuje do testowanego adresu GitLaba i nie został sprawdzony.";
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

enum Token {
    Typed(String),
    Saved(String),
}

impl Token {
    fn value(&self) -> &str {
        match self {
            Self::Typed(token) | Self::Saved(token) => token,
        }
    }
}

struct Refused {
    tested_host_url: String,
    error: &'static str,
}

impl Refused {
    fn into_result(self) -> GitLabTestResult {
        GitLabTestResult {
            tested_host_url: self.tested_host_url,
            api: Outcome::failed(self.error),
            git: Outcome::failed(self.error),
            repos: Vec::new(),
        }
    }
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
    let host_url = gitlab_host_url_or_default(host_url);
    let address =
        parse_address(&host_url).and_then(|address| allow_destination(&host_url, address));
    let token = match token.map(str::trim).filter(|typed| !typed.is_empty()) {
        Some(typed) => Some(Token::Typed(typed.to_string())),
        None if address.is_ok() => saved_token_in(consts::data_dir(), project).map(Token::Saved),
        None => None,
    };
    log::info!(
        "testing the gitlab connection project={project} repositories={}",
        stored_repositories.len()
    );
    test_connection(address, token, stored_repositories).await
}

fn parse_address(host_url: &str) -> Result<url::Url, Refused> {
    let refuse = |error| Refused {
        tested_host_url: without_userinfo(host_url),
        error,
    };
    let address = url::Url::parse(host_url).map_err(|_| refuse(ADDRESS_NOT_A_WEB_URL))?;
    if !address.username().is_empty() || address.password().is_some() {
        return Err(refuse(ADDRESS_WITH_CREDENTIALS));
    }
    if host_url.contains('\\') || !matches!(address.scheme(), "http" | "https") {
        return Err(refuse(ADDRESS_NOT_A_WEB_URL));
    }
    Ok(address)
}

fn without_userinfo(host_url: &str) -> String {
    match url::Url::parse(host_url) {
        Ok(mut address) if address.host().is_some() => {
            let _ = address.set_username("");
            let _ = address.set_password(None);
            address.as_str().trim_end_matches('/').to_string()
        }
        _ if host_url.contains('@') => String::new(),
        _ => host_url.to_string(),
    }
}

fn allow_destination(host_url: &str, address: url::Url) -> Result<url::Url, Refused> {
    if is_private_on_premise(&address, PrivatePolicy::BlockLoopback)
        || validate_url(host_url).is_ok()
    {
        return Ok(address);
    }
    Err(Refused {
        tested_host_url: host_url.to_string(),
        error: ADDRESS_NOT_ALLOWED,
    })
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
    address: Result<url::Url, Refused>,
    token: Option<Token>,
    stored_repositories: &[String],
) -> Result<GitLabTestResult, String> {
    let address = match address {
        Ok(address) => address,
        Err(refused) => return Ok(refused.into_result()),
    };
    let host_url = address.as_str().trim_end_matches('/').to_string();
    let git_host = gitlab_git_host(&host_url);
    let token = match token {
        Some(Token::Saved(_)) if address.scheme() == "http" => {
            return Ok(without_request(host_url, SAVED_TOKEN_OVER_HTTP, &git_host))
        }
        Some(token) => token,
        None => {
            return Ok(without_request(host_url, MISSING_TOKEN, &git_host));
        }
    };
    let client = build_hardened_client(concat!("Speedwave/", env!("SPEEDWAVE_VERSION")), None)?;
    let api = api_outcome(&client, &host_url, token.value()).await;
    let (git, repos) = match git_host {
        Ok(host) => {
            let (entries, unmatched) = enforced_entries(stored_repositories, &host);
            let unmatched: Vec<String> = unmatched
                .into_iter()
                .map(|index| stored_repositories[index].clone())
                .collect();
            git_outcome(
                &client,
                &host.base_url(),
                token.value(),
                &entries,
                &unmatched,
            )
            .await
        }
        Err(refusal) => (Outcome::failed(git_refusal_message(refusal)), Vec::new()),
    };
    Ok(GitLabTestResult {
        tested_host_url: host_url,
        api,
        git,
        repos,
    })
}

fn without_request(
    host_url: String,
    api_error: &'static str,
    git_host: &Result<GitHost, GitHostRefusal>,
) -> GitLabTestResult {
    let git = match git_host {
        Ok(_) => Outcome::failed(MISSING_TOKEN),
        Err(refusal) => Outcome::failed(git_refusal_message(*refusal)),
    };
    GitLabTestResult {
        tested_host_url: host_url,
        api: Outcome::failed(api_error),
        git,
        repos: Vec::new(),
    }
}

fn git_refusal_message(refusal: GitHostRefusal) -> &'static str {
    match refusal {
        GitHostRefusal::NotHttps => GIT_NEEDS_HTTPS,
        GitHostRefusal::Credentials => ADDRESS_WITH_CREDENTIALS,
        GitHostRefusal::SubPath => GIT_SUB_PATH_NOT_PLAIN,
    }
}

async fn api_outcome(client: &reqwest::Client, host_url: &str, token: &str) -> Outcome {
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
    unmatched: &[String],
) -> (Outcome, Vec<RepoOutcome>) {
    if entries.is_empty() && unmatched.is_empty() {
        return (Outcome::failed(NO_REPOSITORIES), Vec::new());
    }
    let mut repos = Vec::with_capacity(entries.len() + unmatched.len());
    for entry in entries {
        repos.push(RepoOutcome {
            entry: entry.clone(),
            outcome: repo_outcome(client, base_url, token, entry).await,
        });
    }
    repos.extend(unmatched.iter().map(|entry| RepoOutcome {
        entry: entry.clone(),
        outcome: Outcome::failed(ENTRY_OFF_ADDRESS),
    }));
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

    fn typed() -> Option<Token> {
        Some(Token::Typed(TOKEN.to_string()))
    }

    async fn run(host_url: &str, token: Option<Token>, stored: &[String]) -> GitLabTestResult {
        let host_url = gitlab_host_url_or_default(host_url);
        test_connection(parse_address(&host_url), token, stored)
            .await
            .unwrap()
    }

    async fn api_outcome_at(status: usize) -> (Outcome, String) {
        let mut server = mockito::Server::new_async().await;
        let _mock = server
            .mock("GET", "/api/v4/user")
            .with_status(status)
            .create_async()
            .await;
        let result = run(&server.url(), typed(), &[]).await;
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

        let result = run(&server.url(), typed(), &[]).await;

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

        let result = run(&format!("http://127.0.0.1:{port}"), typed(), &[]).await;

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
        let result = run(
            "http://127.0.0.1:9",
            Some(Token::Typed("bad\ntoken".to_string())),
            &[],
        )
        .await;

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
        let address = format!("  {}/projA/ ", server.url());

        let result = run(&address, typed(), &[]).await;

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

        let result = run(&server.url(), typed(), &entries(&["grupa/repo"])).await;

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
        let refused = Outcome::failed("Adres GitLaba nie może zawierać loginu ani hasła.");
        for (address, shown) in [
            ("https://user:secret@127.0.0.1:9", "https://127.0.0.1:9"),
            (
                "http://user@127.0.0.1:9/gitlab",
                "http://127.0.0.1:9/gitlab",
            ),
            ("https://:secret@127.0.0.1:9", "https://127.0.0.1:9"),
            ("https://glpat-test@127.0.0.1:9", "https://127.0.0.1:9"),
        ] {
            for token in [typed(), None] {
                let result = run(address, token, &[]).await;

                assert_eq!(result.api, refused, "{address}");
                assert_eq!(result.git, refused, "{address}");
                assert_eq!(result.tested_host_url, shown, "{address}");
            }
        }
    }

    #[tokio::test]
    async fn an_address_that_is_not_a_url_never_echoes_what_may_be_a_login() {
        let login = format!("{}:{}@{}", "user", "secret", "gitlab.example.com");
        let result = run(&login, None, &[]).await;

        assert_eq!(
            result.api,
            Outcome::failed("Adres GitLaba musi być adresem http:// lub https://.")
        );
        assert_eq!(result.tested_host_url, "");
    }

    #[test]
    fn a_destination_is_allowed_on_a_lan_and_blocked_on_loopback_and_link_local() {
        let allowed = |host_url: &str| {
            parse_address(host_url)
                .and_then(|address| allow_destination(host_url, address))
                .is_ok()
        };
        for ok in [
            "https://gitlab.example.com",
            "http://gitlab.example.com/gitlab",
            "https://10.1.2.3",
            "http://172.16.0.1:8080",
            "http://192.168.0.5/gitlab",
            "http://100.64.0.1",
            "https://[fd00::1]",
        ] {
            assert!(allowed(ok), "{ok}");
        }
        for blocked in [
            "http://127.0.0.1:8080",
            "http://localhost",
            "https://app.localhost",
            "http://[::1]",
            "http://169.254.169.254/latest",
            "http://0.0.0.0",
        ] {
            assert!(!allowed(blocked), "{blocked}");
        }
    }

    #[test]
    fn a_blocked_destination_is_refused_with_its_own_message() {
        let host_url = "http://169.254.169.254";
        let refused = parse_address(host_url)
            .and_then(|address| allow_destination(host_url, address))
            .err()
            .unwrap();

        let result = refused.into_result();

        let message = Outcome::failed(
            "Adres GitLaba wskazuje na adres, który jest zablokowany (localhost, loopback lub link-local).",
        );
        assert_eq!(result.api, message);
        assert_eq!(result.git, message);
        assert_eq!(result.tested_host_url, host_url);
    }

    #[tokio::test]
    async fn an_https_address_git_cannot_carry_gets_its_own_git_message() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        drop(listener);
        let address = format!("https://127.0.0.1:{port}/a%20b");
        let sub_path = Outcome::failed(
            "Transport git nie obsłuży podścieżki w adresie GitLaba: może mieć tylko litery, cyfry i znaki . _ ~ - (segment nie zaczyna się od kropki).",
        );

        let with_token = run(&address, typed(), &entries(&["grupa/repo"])).await;
        let without_token = run(&address, None, &[]).await;

        assert_eq!(with_token.git, sub_path);
        assert!(with_token.repos.is_empty());
        assert!(with_token
            .api
            .error
            .unwrap()
            .starts_with("Nie udało się połączyć"));
        assert_eq!(without_token.git, sub_path);
        assert_eq!(
            without_token.api,
            Outcome::failed("Brak tokenu: wpisz token albo zapisz integrację z tokenem.")
        );
    }

    #[tokio::test]
    async fn a_saved_token_is_not_sent_over_http() {
        let mut server = mockito::Server::new_async().await;
        let mock = server
            .mock("GET", "/api/v4/user")
            .expect(0)
            .create_async()
            .await;

        let result = run(
            &server.url(),
            Some(Token::Saved("glpat-saved".to_string())),
            &entries(&["grupa/repo"]),
        )
        .await;

        assert_eq!(
            result.api,
            Outcome::failed(
                "Zapisany token nie jest wysyłany po http: wpisz token w formularzu albo zmień adres na https://."
            )
        );
        assert_eq!(
            result.git,
            Outcome::failed(
                "Transport git wymaga adresu https://. Zmień adres GitLaba na https://."
            )
        );
        assert!(result.repos.is_empty());
        mock.assert_async().await;
    }

    #[tokio::test]
    async fn a_saved_token_is_sent_over_https() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        drop(listener);

        let result = run(
            &format!("https://127.0.0.1:{port}"),
            Some(Token::Saved("glpat-saved".to_string())),
            &[],
        )
        .await;

        let error = result.api.error.unwrap();
        assert!(
            error.starts_with(&format!(
                "Nie udało się połączyć z GitLabem pod https://127.0.0.1:{port}"
            )),
            "{error}"
        );
    }

    #[tokio::test]
    async fn a_token_typed_in_the_form_is_sent_over_http() {
        let mut server = mockito::Server::new_async().await;
        let mock = server
            .mock("GET", "/api/v4/user")
            .match_header("private-token", TOKEN)
            .with_status(200)
            .create_async()
            .await;

        let result = run(&server.url(), typed(), &[]).await;

        assert_eq!(result.api, Outcome::ok());
        mock.assert_async().await;
    }

    #[tokio::test]
    async fn an_http_address_without_a_token_reports_the_https_requirement_for_git() {
        let result = run("http://127.0.0.1:9", None, &[]).await;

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
        let result = run("https://127.0.0.1:9", None, &[]).await;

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
            &[],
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
            &[],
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
            &[],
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
            &[],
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
            &[],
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
            &[],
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
    async fn a_stored_entry_that_does_not_match_the_address_is_listed_as_failed() {
        let (git, repos) = git_outcome(
            &client(),
            "http://127.0.0.1:9",
            TOKEN,
            &[],
            &entries(&["https://other.example.com/grupa/repo"]),
        )
        .await;

        assert_eq!(git, Outcome::ok());
        assert_eq!(
            repos,
            vec![RepoOutcome {
                entry: "https://other.example.com/grupa/repo".to_string(),
                outcome: Outcome::failed(
                    "Wpis nie pasuje do testowanego adresu GitLaba i nie został sprawdzony."
                )
            }]
        );
    }

    #[tokio::test]
    async fn the_test_lists_stored_entries_of_another_host_after_the_tested_ones() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        drop(listener);
        let other = "https://other.example.com/grupa/stare";

        let result = run(
            &format!("https://127.0.0.1:{port}"),
            typed(),
            &entries(&[other, "grupa/repo"]),
        )
        .await;

        assert_eq!(result.git, Outcome::ok());
        let listed: Vec<&str> = result.repos.iter().map(|r| r.entry.as_str()).collect();
        assert_eq!(listed, ["grupa/repo", other]);
        assert!(result.repos[0]
            .outcome
            .error
            .as_ref()
            .unwrap()
            .starts_with("Nie udało się połączyć"));
        assert_eq!(
            result.repos[1].outcome,
            Outcome::failed(
                "Wpis nie pasuje do testowanego adresu GitLaba i nie został sprawdzony."
            )
        );
    }

    #[tokio::test]
    async fn an_empty_repository_list_is_a_git_error() {
        let (git, repos) = git_outcome(&client(), "http://127.0.0.1:9", TOKEN, &[], &[]).await;

        assert_eq!(
            git,
            Outcome::failed("Nie udało się przetestować git: brak repozytoriów na liście.")
        );
        assert!(repos.is_empty());
    }

    #[tokio::test]
    async fn an_address_without_a_scheme_is_reported_without_a_request() {
        let result = run("gitlab.example.com", typed(), &[]).await;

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
