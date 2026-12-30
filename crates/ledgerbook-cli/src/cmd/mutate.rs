//! `tag` and `rm` mutation command handlers.

use crate::cmd::QueryContext;
use crate::error::CliError;
use crate::mutation::{Action, Scope};
use crate::render::Answer;

pub fn tag(
    ctx: &QueryContext,
    tag: String,
    remove: bool,
    scope: Scope,
) -> Result<Answer, CliError> {
    ledgerbook::domain::check_name(&tag)
        .map_err(|_| CliError::Usage(format!("'{tag}' is not a tag name")))?;
    scope.execute(
        ctx.db.as_deref(),
        Action::Tag(tag, remove),
        ctx.machine_output,
    )
}

pub fn rm(ctx: &QueryContext, scope: Scope, yes: bool) -> Result<Answer, CliError> {
    scope.execute(
        ctx.db.as_deref(),
        Action::Remove {
            yes,
            unattended: ctx.non_interactive,
        },
        ctx.machine_output,
    )
}
