//! Every error has the form `{"error": "<code>", …}` and never repeats what was sent.

use std::fmt::Display;

use axum::Json;
use axum::body::Bytes;
use axum::extract::{FromRequest, Request};
use axum::http::StatusCode;
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use clearito_wire::api::{ErrorBody, ErrorCode};
use serde::de::DeserializeOwned;

use crate::MAX_BODY;
use crate::db::DbError;

#[derive(Debug)]
pub(crate) struct ApiError(ErrorBody);

impl ApiError {
    pub fn with_left(code: ErrorCode, left: u32) -> ApiError {
        let mut error = ApiError::from(code);
        error.0.left = Some(left);
        error
    }

    /// `retry_after` in seconds.
    pub fn retry_after(code: ErrorCode, retry_after: i64) -> ApiError {
        let mut error = ApiError::from(code);
        error.0.retry_after = Some(retry_after);
        error
    }

    /// `cause` is only shown to the operator, so it must not contain anything about a person.
    pub fn internal(cause: impl Display) -> ApiError {
        eprintln!("internal error: {cause}");
        ErrorCode::Internal.into()
    }

    /// The PIN belongs to the account that is about to be deleted, not to the own one.
    pub fn about_existing(mut self) -> ApiError {
        self.0.error = match self.0.error {
            ErrorCode::PinRequired => ErrorCode::ExistingPinRequired,
            ErrorCode::PinWrong => ErrorCode::ExistingPinWrong,
            ErrorCode::PinLocked => ErrorCode::ExistingPinLocked,
            other => other,
        };
        self
    }
}

impl From<ErrorCode> for ApiError {
    fn from(error: ErrorCode) -> Self {
        ApiError(ErrorBody {
            error,
            left: None,
            retry_after: None,
        })
    }
}

impl From<rusqlite::Error> for ApiError {
    fn from(e: rusqlite::Error) -> Self {
        ApiError::internal(e)
    }
}

impl From<DbError> for ApiError {
    fn from(e: DbError) -> Self {
        ApiError::internal(e)
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        use ErrorCode as E;
        let status = match self.0.error {
            E::NumberNotSupported | E::PinFormat | E::TooLarge | E::BadRequest => {
                StatusCode::BAD_REQUEST
            }
            E::SessionInvalid => StatusCode::UNAUTHORIZED,
            E::CodeWrong | E::TicketInvalid | E::PinRequired | E::PinWrong | E::PinLocked => {
                StatusCode::FORBIDDEN
            }
            E::Replaced | E::SignatureWrong | E::DeliveryKeyInvalid => StatusCode::FORBIDDEN,
            E::ExistingPinRequired | E::ExistingPinWrong | E::ExistingPinLocked => {
                StatusCode::FORBIDDEN
            }
            E::Unknown | E::Unreachable | E::NotFound => StatusCode::NOT_FOUND,
            E::ModeMismatch | E::NoPin | E::NumberInUse | E::TooMany => StatusCode::CONFLICT,
            E::CodeExpired | E::Deleted => StatusCode::GONE,
            E::TooManyCodes | E::TooManyRequests | E::TooManyNumbers => {
                StatusCode::TOO_MANY_REQUESTS
            }
            E::Internal => StatusCode::INTERNAL_SERVER_ERROR,
        };
        (status, Json(self.0)).into_response()
    }
}

/// Reads a request completely before anything answers it. Otherwise the connection breaks off while
/// the phone is still sending, and it never gets the answer.
pub(crate) async fn read_first(request: Request, next: Next) -> Response {
    let (parts, body) = request.into_parts();
    let whole = Request::from_parts(parts.clone(), body);
    match read(whole, &(), usize::MAX).await {
        Ok(bytes) => next.run(Request::from_parts(parts, bytes.into())).await,
        Err(e) => e.into_response(),
    }
}

/// Reads up to `max` bytes. The router allows more than that, so that `TooLarge` still arrives.
async fn read<S: Send + Sync>(request: Request, state: &S, max: usize) -> Result<Bytes, ApiError> {
    match Bytes::from_request(request, state).await {
        Ok(bytes) if bytes.len() <= max => Ok(bytes),
        Err(e) if e.status() != StatusCode::PAYLOAD_TOO_LARGE => Err(ErrorCode::BadRequest.into()),
        _ => Err(ErrorCode::TooLarge.into()),
    }
}

/// A JSON body of at most `MAX` bytes.
pub(crate) struct Body<T, const MAX: usize = MAX_BODY>(pub T);

impl<T: DeserializeOwned, S: Send + Sync, const MAX: usize> FromRequest<S> for Body<T, MAX> {
    type Rejection = ApiError;

    async fn from_request(request: Request, state: &S) -> Result<Self, ApiError> {
        let bytes = read(request, state, MAX).await?;
        let body = serde_json::from_slice(&bytes).map_err(|_| ErrorCode::BadRequest)?;
        Ok(Body(body))
    }
}

/// A body without any form.
pub(crate) struct Raw(pub Bytes);

impl<S: Send + Sync> FromRequest<S> for Raw {
    type Rejection = ApiError;

    async fn from_request(request: Request, state: &S) -> Result<Self, ApiError> {
        Ok(Raw(read(request, state, MAX_BODY).await?))
    }
}
