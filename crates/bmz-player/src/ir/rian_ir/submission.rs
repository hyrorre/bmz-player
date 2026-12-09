use std::{fmt, time::SystemTime};

use anyhow::{Context, Result};
use reqwest::{RequestBuilder, Response, StatusCode};
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::ir::http_error::{http_response_error_without_body, retry_after_header};
use crate::storage::network_db::{
    IR_JOB_NO_AUTO_RETRY_AT, IrScoreJobRecord, IrScoreJobSummary, RIAN_UNKNOWN_OUTCOME_MARKER,
};

const DEFAULT_RATE_LIMIT_RETRY_AFTER_SECONDS: u64 = 300;
const MAX_RETRY_AFTER_SECONDS: u64 = 60 * 60;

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
            Self::Unknown => RIAN_UNKNOWN_OUTCOME_MARKER,
        })
    }
}

impl RianSubmissionFailure {
    pub(crate) fn from_error(error: &anyhow::Error) -> Option<Self> {
        error.downcast_ref::<Self>().copied()
    }
}

fn is_unknown_outcome_hold(next_attempt_at: i64, last_error: &str) -> bool {
    next_attempt_at == IR_JOB_NO_AUTO_RETRY_AT && last_error.contains(RIAN_UNKNOWN_OUTCOME_MARKER)
}

/// Jobs halted with an unknown rianIR outcome may already be saved on the server.
/// Do not depend on `status == "failed"` so stale `sending` rows after a crash stay held.
pub(crate) fn requires_explicit_resend(job: &IrScoreJobRecord) -> bool {
    is_unknown_outcome_hold(job.next_attempt_at, &job.last_error)
}

pub(crate) fn requires_explicit_resend_summary(job: &IrScoreJobSummary) -> bool {
    is_unknown_outcome_hold(job.next_attempt_at, &job.last_error)
}

/// Keep the unknown-outcome hold marker when a pre-send or preparation error happens.
pub(crate) fn preserve_unknown_outcome_error(detail: &str) -> String {
    if detail.contains(RIAN_UNKNOWN_OUTCOME_MARKER) {
        detail.to_string()
    } else if detail.trim().is_empty() {
        RIAN_UNKNOWN_OUTCOME_MARKER.to_string()
    } else {
        format!("{RIAN_UNKNOWN_OUTCOME_MARKER}: {detail}")
    }
}

pub(super) async fn send_submission(
    request: RequestBuilder,
    label: &str,
    before_send: impl FnOnce() -> Result<bool>,
) -> Result<Option<Response>> {
    // Building the request, failing `before_send`, or failing to establish a connection
    // (offline, DNS, TCP/TLS handshake failure) fails before the HTTP request is sent, so
    // normal queue backoff can safely retry it. `before_send` persists the unknown-outcome
    // guard right before `client.execute` (and verifies lease ownership) so an abort/crash
    // mid-POST cannot be reclaimed automatically and a stale worker skips sending if another
    // worker has already taken over the job.
    let (client, request) = request.build_split();
    let request = request.with_context(|| format!("failed to build {label} request"))?;
    if !before_send()? {
        return Ok(None);
    }
    match client.execute(request).await {
        Ok(response) => Ok(Some(response)),
        Err(error) => {
            let is_connect = error.is_connect();
            let error = Err::<Option<Response>, _>(error.without_url())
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
            RianSubmissionFailure::Retryable => retry_after_delay_seconds(
                status,
                retry_after_header(&response).as_deref(),
                SystemTime::now(),
            )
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

fn retry_after_delay_seconds(
    status: StatusCode,
    header: Option<&str>,
    now: SystemTime,
) -> Option<u64> {
    match (status, header.and_then(|value| retry_after_seconds(value, now))) {
        (_, Some(seconds)) => Some(seconds),
        // Match rianIR's Java connector: a 429 without a valid Retry-After header
        // backs off for 300s, while explicit "0" / past HTTP-date stays 0 and 503
        // falls back to normal queue backoff.
        (StatusCode::TOO_MANY_REQUESTS, None) => Some(DEFAULT_RATE_LIMIT_RETRY_AFTER_SECONDS),
        _ => None,
    }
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
    assert_eq!(retry_after_seconds("0", now), Some(0));
    assert_eq!(retry_after_seconds("Thu, 01 Jan 1970 00:03:10 GMT", now), Some(90));
    assert_eq!(retry_after_seconds("Thu, 01 Jan 1970 00:00:00 GMT", now), Some(0));
    assert_eq!(retry_after_seconds("99999999999999999999999999999", now), Some(3600));
    for invalid in ["", "+3", "-1", "invalid"] {
        assert_eq!(retry_after_seconds(invalid, now), None);
        assert_eq!(
            retry_after_delay_seconds(StatusCode::TOO_MANY_REQUESTS, Some(invalid), now),
            Some(300)
        );
        assert_eq!(
            retry_after_delay_seconds(StatusCode::SERVICE_UNAVAILABLE, Some(invalid), now),
            None
        );
    }
    assert_eq!(retry_after_delay_seconds(StatusCode::TOO_MANY_REQUESTS, None, now), Some(300));
    assert_eq!(retry_after_delay_seconds(StatusCode::TOO_MANY_REQUESTS, Some("0"), now), Some(0));
    assert_eq!(
        retry_after_delay_seconds(
            StatusCode::TOO_MANY_REQUESTS,
            Some("Thu, 01 Jan 1970 00:00:00 GMT"),
            now,
        ),
        Some(0)
    );
    assert_eq!(
        retry_after_delay_seconds(StatusCode::TOO_MANY_REQUESTS, Some("120"), now),
        Some(120)
    );
    assert_eq!(retry_after_delay_seconds(StatusCode::SERVICE_UNAVAILABLE, None, now), None);
    assert_eq!(
        retry_after_delay_seconds(StatusCode::SERVICE_UNAVAILABLE, Some("30"), now),
        Some(30)
    );
}
