//! What the app and the server have to agree on. Nothing in here can decrypt a message.

pub mod api;
mod login;
mod month;
mod name;
mod phone;

pub use login::login_message;
pub use month::{deletion_time, month_of};
pub use name::{NameError, clean_name};
pub use phone::german_mobile;

/// Random and without any relation to the phone number.
pub type AccountId = [u8; 16];
pub type DeviceId = [u8; 16];
