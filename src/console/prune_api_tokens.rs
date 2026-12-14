use laravel::console::{Console, command};

use crate::support::api_tokens;

/// Prune API tokens that expired more than 24 hours ago
/// (API-first phase, task 12). Scheduled daily in
/// `src/console/mod.rs`; the work itself is
/// [`api_tokens::prune_expired`], which logs only the count.
#[command("api-tokens:prune-expired")]
async fn prune_api_tokens(console: &mut Console) -> laravel::Result<()> {
    let pruned = api_tokens::prune_expired().await?;
    console.line(format!("Pruned {pruned} expired API token(s)."));
    Ok(())
}
