mod inspire;
mod prune_api_tokens;

use laravel::schedule::{self, Schedule};

#[schedule::tasks]
fn schedule(schedule: &mut Schedule) {
    schedule.command("inspire").hourly();
    // API-first phase, task 12: hard-delete api_tokens rows that
    // expired more than 24 hours ago (the Sanctum prune grace).
    schedule.command("api-tokens:prune-expired").daily();
}
