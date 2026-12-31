//! LLM configurations, their kinds, the default pair and the compatibility rule with harnesses.

mod compatibility;
mod configuration;
mod credential;
mod kind;
mod migration;
mod model;
mod pin;
mod selection;
mod validation;

pub use compatibility::{EnabledHarnesses, HarnessDescription};
pub use configuration::{Configuration, ConversationPair, DefaultPair};
pub use credential::Credential;
pub use kind::{AccessClass, Kind, KindGroup, WireFormat, CLAUDE_CODE_HARNESS};
pub use migration::{migrate_providers, LegacyActive, LegacyProvider, Migrated};
pub use model::{canonical_anthropic_model_id, DEFAULT_MODEL_ALIAS, ONE_MILLION_SUFFIX};
pub use pin::{PinDeparture, PinnedDefault, PinnedFields};
pub use selection::{
    HarnessChoice, ModelChoice, ModelUnavailable, Pair, Pairs, ResolveError, Unavailable,
};
pub use validation::{
    is_valid_model, validate, validate_complete, validate_default, ValidationError,
};
