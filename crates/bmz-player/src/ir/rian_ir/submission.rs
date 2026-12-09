use std::{fmt, time::SystemTime};

use anyhow::{Context, Result};
use reqwest::{RequestBuilder, Response, StatusCode};
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::ir::http_error::{http_response_error_without_body, retry_after_header};
use crate::storage::network_db::{IR_JOB_NO_AUTO_RETRY_AT, IrScoreJobRecord};

const MAX_RETRY_AFTER_SECONDS: u64 = 60 * 60;
const UNKNOWN_OUTCOME_MESSAGE: &str =
    "rianIR submission outcome is unknown; automatic retry stopped";

/// rianIR's legacy submission API does not provide BMZ-style idempotency.
/// Only explicit 429/503 responses carry the provider's no-save retry contract.
#[derive(Clone, Copy, Debug)]
pub(crate) enum RianSubmissionFailure {
    Retryable,
    Rejected,
    Unknown,
}

impl fmt::Display for RianSubmissionFailure {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Retryable => "rianIR temporarily rejected the submission",
            Self::Rejected => "rianIR rejected the submission; automatic retry stopped",
            Self::Unknown => UNKNOWN_OUTCOME_MESSAGE,
        })
    }
}

impl RianSubmissionFailure {
    pub(crate) fn from_error(error: &anyhow::Error) -> Option<Self> {
        error.downcast_ref::<Self>().copied()
    }
}

/// Jobs halted with an unknown rianIR outcome may already be saved on the server.
/// Require individual confirmation and explicit resend rather than bulk retry.
pub(crate) fn requires_explicit_resend(job: &IrScoreJobRecord) -> bool {
    job.status == "failed"
        && job.next_attempt_at == IR_JOB_NO_AUTO_RETRY_AT
        && job.last_error.contains(UNKNOWN_OUTCOME_MESSAGE)
}

pub(super) async fn send_submission(request: RequestBuilder, label: &str) -> Result<Response> {
    // Building the request or failing to establish a connection (offline, DNS, TCP/TLS
    // handshake failure) fails before the HTTP request is sent, so normal queue backoff
    // can safely retry it. Once sending begins, a missing response cannot tell us
    // whether the score was persisted.
    let (client, request) = request.build_split();
    let request = request.with_context(|| format!("failed to build {label} request"))?;
    match client.execute(request).await {
        Ok(response) => Ok(response),
        Err(error) => {
            let is_connect = error.is_connect();
            let error = Err::<Response, _>(error.without_url())
                .with_context(|| format!("failed to send {label} request"));
            if is_connect { error } else { error.context(RianSubmissionFailure::Unknown) }
        }
    }
}

pub(super) async fn decode_submission_response<T: DeserializeOwned>(
    response: Response,
    label: &str,
) -> Result<T> {
    let status = response.status();
    if !status.is_success() {
        let disposition = match status {
            StatusCode::TOO_MANY_REQUESTS | StatusCode::SERVICE_UNAVAILABLE => {
                RianSubmissionFailure::Retryable
            }
            status if status.is_client_error() && status != StatusCode::REQUEST_TIMEOUT => {
                RianSubmissionFailure::Rejected
            }
            _ => RianSubmissionFailure::Unknown,
        };
        let delay = match disposition {
            RianSubmissionFailure::Retryable => retry_after_header(&response)
                .and_then(|value| retry_after_seconds(&value, SystemTime::now()))
                .map(|seconds| seconds.to_string()),
            _ => None,
        };
        // Status and Retry-After suffice. Never record the provider's response body:
        // it can contain echoed request data, including the API token.
        return Err(
            http_response_error_without_body(label, status, delay.as_deref()).context(disposition)
        );
    }
    let response: Value = response
        .json()
        .await
        .map_err(|_| anyhow::anyhow!("{label}: could not read a valid JSON response"))
        .context(RianSubmissionFailure::Unknown)?;
    if response.get("status").and_then(Value::as_str) != Some("success") {
        return Err(
            anyhow::anyhow!("{label}: no success status").context(RianSubmissionFailure::Unknown)
        );
    }
    serde_json::from_value(response)
        .map_err(|_| anyhow::anyhow!("{label}: invalid success response"))
        .context(RianSubmissionFailure::Unknown)
}

fn retry_after_seconds(value: &str, now: SystemTime) -> Option<u64> {
    let value = value.trim();
    let delay = if !value.is_empty() && value.bytes().all(|byte| byte.is_ascii_digit()) {
        // Even an overflowing decimal is a valid huge delay, not a missing header.
        value.parse().unwrap_or(u64::MAX)
    } else {
        let resume = httpdate::parse_http_date(value).ok()?;
        let wait = resume.duration_since(now).unwrap_or_default();
        wait.as_secs().saturating_add(u64::from(wait.subsec_nanos() != 0))
    };
    Some(delay.min(MAX_RETRY_AFTER_SECONDS))
}

#[cfg(test)]
#[test]
fn rian_retry_after_accepts_dates_and_bounds_delays() {
    use std::time::{Duration, UNIX_EPOCH};

    let now = UNIX_EPOCH + Duration::from_millis(100_500);
    assert_eq!(retry_after_seconds(" 120 ", now), Some(120));
    assert_eq!(retry_after_seconds("Thu, 01 Jan 1970 00:03:10 GMT", now), Some(90));
    assert_eq!(retry_after_seconds("Thu, 01 Jan 1970 00:00:00 GMT", now), Some(0));
    assert_eq!(retry_after_seconds("99999999999999999999999999999", now), Some(3600));
    for invalid in ["", "+3", "-1", "invalid"] {
        assert_eq!(retry_after_seconds(invalid, now), None);
    }
}
