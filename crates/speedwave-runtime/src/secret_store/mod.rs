//! Adapter between the built-in service catalog and the secret store (`speedwave-secret-store`).

mod fields;

pub use fields::{builtin_secret_fields, is_builtin_secret_field};
