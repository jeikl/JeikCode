//! `jeikcode storage inspect <query>` — resolve a session ID or keyword to its SQLite shard as JSON.

use anyhow::Result;
use clap::Subcommand;

#[derive(Subcommand)]
pub enum StorageCli {
    /// Resolve a session ID, title/working_dir keyword, or message quote to its shard file (JSON output).
    Inspect {
        /// Session ID, ID prefix, title/working_dir keyword, or message quote.
        query: String,
    },
}

pub fn handle_storage(cmd: &StorageCli) -> Result<()> {
    match cmd {
        StorageCli::Inspect { query } => {
            let home = jeikcode_config::Config::config_dir();
            let report =
                jeikcode_capabilities::session::inspect::inspect_session_storage(&home, query)?;
            println!("{}", serde_json::to_string_pretty(&report)?);
            Ok(())
        }
    }
}
