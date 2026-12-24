//! What the app and the server have to agree on. Nothing in here can decrypt a message.

pub mod api;
mod invitation;
mod login;
mod month;
mod name;
mod phone;
mod reserved;

pub use invitation::{Invitation, InvitationError};
pub use login::login_message;
pub use month::{deletion_time, month_end, month_of};
pub use name::{NameError, clean_name};
pub use phone::german_mobile;
pub use reserved::is_reserved;

/// Random and without any relation to the phone number.
pub type AccountId = [u8; 16];
pub type DeviceId = [u8; 16];

/// The only sizes an envelope can have, in bytes.
pub const ENVELOPE_SIZES: [usize; 4] = [4096, 8192, 16384, 32768];
