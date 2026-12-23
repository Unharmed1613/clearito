//! Only with the feature `test-endpoints`: read SMS codes and let time pass.

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use clearito_wire::api::ErrorCode;
use serde::Deserialize;

use crate::App;
use crate::error::{ApiError, Body};

pub(crate) fn routes() -> Router<App> {
    Router::new()
        .route("/test/codes/{number}", get(code))
        .route("/test/advance", post(advance))
}

async fn code(
    State(app): State<App>,
    Path(number): Path<String>,
) -> Result<Json<String>, ApiError> {
    let (_, number) = app.number(&number)?;
    let memory = app.memory();
    let entry = memory.codes.get(&number).ok_or(ErrorCode::NotFound)?;
    Ok(Json(entry.code.clone()))
}

#[derive(Deserialize)]
struct Advance {
    seconds: i64,
}

async fn advance(
    State(app): State<App>,
    Body(body): Body<Advance>,
) -> Result<StatusCode, ApiError> {
    app.0.clock.advance(body.seconds);
    app.clean_up()?;
    Ok(StatusCode::NO_CONTENT)
}
