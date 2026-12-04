//! What more than one command area uses.

use super::*;

pub(crate) fn pick_seats<'a>(cfg: &'a Config, names: &[String]) -> Result<Vec<&'a Seat>> {
    if names.is_empty() {
        return Ok(cfg.seats.iter().collect());
    }
    names.iter().map(|s| cfg.seat_named(s)).collect()
}

/// The seat for a folder: its owner, else the session's seat, else default_seat.
pub(crate) fn seat_here<'a>(cfg: &'a Config, dir: &std::path::Path) -> Option<&'a Seat> {
    match folders::owner_of(cfg, dir) {
        Some(Owner::Seat(s)) => cfg.seat(s),
        _ => link::current_seat(cfg)
            .or_else(|| cfg.default_seat.as_deref().and_then(|d| cfg.seat(d))),
    }
}

pub(crate) fn ask(question: &str) -> Result<String> {
    err!("{question} ");
    let mut line = String::new();
    std::io::stdin().read_line(&mut line)?;
    Ok(line.trim().to_string())
}

pub(crate) fn here_or(path: Option<PathBuf>) -> Result<PathBuf> {
    let cwd = std::env::current_dir()?;
    Ok(folders::normalize(
        &path.unwrap_or_else(|| cwd.clone()),
        &cwd,
    ))
}

/// A yes from the person at the terminal. Without a terminal there is nobody to ask: refuse, saying how to go on.
pub(crate) fn confirmed(question: &str, otherwise: &str) -> Result<bool> {
    if !(std::io::stdin().is_terminal() && std::io::stdout().is_terminal()) {
        bail!(seatwise::error::UserError::new("nothing done").resolution(otherwise));
    }
    out!("\n{question} [y/N] ");
    std::io::Write::flush(&mut std::io::stdout())?;
    let mut line = String::new();
    std::io::stdin().read_line(&mut line)?;
    Ok(matches!(line.trim(), "y" | "Y" | "yes"))
}

/// Refuse what only a person may do from inside an agent session.
pub(crate) fn by_a_person(what: &str) -> Result<()> {
    if seatwise::privacy::agent() {
        bail!(
            seatwise::error::UserError::new(format!(
                "{what} is done by a person, not from a session"
            ))
            .resolution("Run it in your own terminal")
            .code(seatwise::error::Code::Refused)
        );
    }
    Ok(())
}

/// Change the config file and bring the seats in line with it (see `intent::transact`); what that changed on the
/// seats is said.
pub(crate) fn write_config<T>(change: impl FnOnce(&mut ConfigFile) -> Result<T>) -> Result<T> {
    let exe = std::env::current_exe()?;
    let (value, notes) = seatwise::intent::transact(
        &seatwise::intent::Ctx {
            exe: &exe,
            config: &seatwise::paths::config_file(),
        },
        change,
    )?;
    for line in notes {
        outln!("{line}");
    }
    Ok(value)
}

pub(crate) fn commit_intent(i: &seatwise::intent::Intent, exe: &std::path::Path) -> Result<()> {
    for line in seatwise::intent::commit(
        i,
        &seatwise::intent::Ctx {
            exe,
            config: &seatwise::paths::config_file(),
        },
    )? {
        outln!("{line}");
    }
    Ok(())
}

/// A list of strings as a config value.
pub(crate) fn string_array(list: &[String]) -> toml_edit::Value {
    toml_edit::Value::Array(list.iter().map(String::as_str).collect())
}
