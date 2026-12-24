//! Finds accounts by phone numbers. What somebody was looking for is never stored.

use std::collections::HashMap;

use axum::Json;
use axum::extract::State;
use clearito_wire::api::{ErrorCode, Match, MatchNumbers, Matches};
use clearito_wire::{AccountId, german_mobile, month_end, month_of};
use rusqlite::OptionalExtension;
use zeroize::Zeroizing;

use crate::accounts::Session;
use crate::error::{ApiError, Body};
use crate::limits::Limit;
use crate::{App, MAX_NUMBERS_BODY};

const MAX_NUMBERS: usize = 3000;

pub(crate) async fn find(
    State(app): State<App>,
    session: Session,
    Body(body): Body<MatchNumbers, MAX_NUMBERS_BODY>,
) -> Result<Json<Matches>, ApiError> {
    let sent: Vec<_> = body.numbers.into_iter().map(Zeroizing::new).collect();
    if sent.len() > MAX_NUMBERS {
        return Err(ErrorCode::TooLarge.into());
    }
    // Different spellings of one number have the same checksum and count once.
    let mut spellings: HashMap<[u8; 32], Vec<usize>> = HashMap::new();
    for (position, text) in sent.iter().enumerate() {
        if let Some(number) = german_mobile(text).map(Zeroizing::new) {
            let hash = app.0.secrets.number_hash(&number);
            let positions = spellings.entry(hash).or_default();
            if !positions.iter().any(|earlier| sent[*earlier] == *text) {
                positions.push(position);
            }
        }
    }
    let new = u32::try_from(spellings.len()).map_err(|_| ErrorCode::TooLarge)?;

    let db = app.accounts();
    let now = app.now();
    let month = month_of(now);
    let sql = "SELECT iif(matched_month = ?2, matched_numbers, 0) FROM accounts WHERE account = ?1";
    let used: Option<u32> = db
        .query_row(sql, (session.account, month), |r| r.get(0))
        .optional()?;
    let used = used.ok_or(ErrorCode::SessionInvalid)?.saturating_add(new);
    if used > app.settings().numbers_per_month {
        return Err(ApiError::retry_after(
            ErrorCode::TooManyNumbers,
            month_end(month) - now,
        ));
    }
    app.count(&session.account, Limit::Numbers, new)?;
    db.execute(
        "UPDATE accounts SET matched_month = ?2, matched_numbers = ?3 WHERE account = ?1",
        (session.account, month, used),
    )?;

    let sql =
        "SELECT account FROM accounts WHERE number_hash = ?1 AND findable = 1 AND account != ?2";
    let mut query = db.prepare(sql)?;
    let mut found: Vec<(usize, AccountId)> = Vec::new();
    for (hash, positions) in &spellings {
        let account = query.query_row((hash, session.account), |r| r.get(0));
        if let Some(account) = account.optional()? {
            found.extend(positions.iter().map(|position| (*position, account)));
        }
    }
    found.sort();
    let matches = found.into_iter().map(|(position, account)| Match {
        number: sent[position].to_string(),
        account,
    });
    Ok(Json(Matches {
        matches: matches.collect(),
    }))
}
