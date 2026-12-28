//! Outbound HTTP client shared by Desktop and the runtime.

use crate::consts::{HTTP_MAX_RESPONSE_BODY_BYTES, HTTP_REQUEST_TIMEOUT};

/// Outbound HTTP client that follows no redirect and has a request timeout.
pub fn build_hardened_client(
    user_agent: &str,
    default_headers: Option<reqwest::header::HeaderMap>,
) -> Result<reqwest::Client, String> {
    let mut builder = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(HTTP_REQUEST_TIMEOUT)
        .user_agent(user_agent);
    if let Some(headers) = default_headers {
        builder = builder.default_headers(headers);
    }
    builder
        .build()
        .map_err(|e| format!("Failed to build HTTP client: {e}"))
}

/// Reads a response body and fails once it exceeds the response size limit.
pub async fn read_body_limited(resp: reqwest::Response, label: &str) -> Result<Vec<u8>, String> {
    let limit = HTTP_MAX_RESPONSE_BODY_BYTES;
    if let Some(len) = resp.content_length() {
        if len > limit as u64 {
            return Err(format!(
                "{label} response too large ({len} bytes, limit {limit})"
            ));
        }
    }

    let mut buf = Vec::with_capacity(
        resp.content_length()
            .map(|l| l as usize)
            .unwrap_or(4096)
            .min(limit),
    );

    let mut stream = resp;
    while let Some(chunk) = stream
        .chunk()
        .await
        .map_err(|e| format!("Failed to read {label} response chunk: {e}"))?
    {
        if buf.len().saturating_add(chunk.len()) > limit {
            return Err(format!(
                "{label} response too large (exceeded {limit} byte limit)"
            ));
        }
        buf.extend_from_slice(&chunk);
    }

    Ok(buf)
}

/// `err` and every `source()` under it, joined with `: `.
pub fn error_chain(err: &dyn std::error::Error) -> String {
    let mut chain = err.to_string();
    let mut source = err.source();
    while let Some(cause) = source {
        chain.push_str(": ");
        chain.push_str(&cause.to_string());
        source = cause.source();
    }
    chain
}

#[cfg(test)]
#[expect(clippy::unwrap_used, reason = "test code")]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_redirect_is_returned_as_a_response_and_not_followed() {
        let mut server = mockito::Server::new_async().await;
        let redirect = server
            .mock("GET", "/start")
            .with_status(302)
            .with_header("location", "/elsewhere")
            .create_async()
            .await;
        let target = server
            .mock("GET", "/elsewhere")
            .with_status(200)
            .expect(0)
            .create_async()
            .await;

        let response = build_hardened_client("test-agent", None)
            .unwrap()
            .get(format!("{}/start", server.url()))
            .send()
            .await
            .unwrap();

        assert_eq!(response.status(), reqwest::StatusCode::FOUND);
        redirect.assert_async().await;
        target.assert_async().await;
    }

    #[tokio::test]
    async fn the_client_sends_its_user_agent_and_default_headers() {
        let mut server = mockito::Server::new_async().await;
        let mock = server
            .mock("GET", "/")
            .match_header("user-agent", "test-agent")
            .match_header("x-probe", "1")
            .with_status(200)
            .create_async()
            .await;
        let mut headers = reqwest::header::HeaderMap::new();
        headers.insert("x-probe", "1".parse().unwrap());

        build_hardened_client("test-agent", Some(headers))
            .unwrap()
            .get(server.url())
            .send()
            .await
            .unwrap();

        mock.assert_async().await;
    }

    #[derive(Debug)]
    struct Layer {
        message: &'static str,
        source: Option<Box<Layer>>,
    }

    impl std::fmt::Display for Layer {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str(self.message)
        }
    }

    impl std::error::Error for Layer {
        fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
            self.source
                .as_deref()
                .map(|inner| inner as &(dyn std::error::Error + 'static))
        }
    }

    #[test]
    fn test_error_chain_joins_every_source() {
        let err = Layer {
            message: "error sending request",
            source: Some(Box::new(Layer {
                message: "client error (Connect)",
                source: Some(Box::new(Layer {
                    message: "Connection refused",
                    source: None,
                })),
            })),
        };
        assert_eq!(
            error_chain(&err),
            "error sending request: client error (Connect): Connection refused"
        );
    }

    #[test]
    fn test_error_chain_of_a_sourceless_error_is_its_message() {
        let err = std::io::Error::other("plain failure");
        assert_eq!(error_chain(&err), "plain failure");
    }

    #[tokio::test]
    async fn test_error_chain_names_the_cause_of_a_refused_connection() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        drop(listener);
        let err = build_hardened_client("test-agent", None)
            .unwrap()
            .get(format!("http://127.0.0.1:{port}/v1/models"))
            .send()
            .await
            .unwrap_err();
        let chain = error_chain(&err);
        assert!(chain.len() > err.to_string().len(), "{chain}");
        assert!(chain.contains("os error"), "{chain}");
    }
}
