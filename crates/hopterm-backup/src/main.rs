//! Optional, self-hosted storage for encrypted backups.
fn main() -> Result<(), &'static str> {
    hopterm_backup::server::run()
}
