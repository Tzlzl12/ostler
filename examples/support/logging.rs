// Subscriber policy belongs to the executable, never to the ostler library.
pub(crate) fn init() -> Result<(), Box<dyn std::error::Error>> {
    let directive = match std::env::var("RUST_LOG") {
        Ok(value) if value.is_empty() => "off".to_owned(),
        Ok(value) => value,
        Err(std::env::VarError::NotPresent) => "off".to_owned(),
        Err(std::env::VarError::NotUnicode(_)) => {
            return Err("RUST_LOG must be UTF-8".into());
        }
    };
    // The upstream parser slices untrimmed input using trimmed byte offsets.
    if directive.split(',').any(|part| part.trim() != part) {
        return Err("invalid RUST_LOG: directives must not have surrounding whitespace".into());
    }
    let filter = tracing_subscriber::EnvFilter::builder()
        .with_regex(false)
        .parse(directive)
        .map_err(|error| format!("invalid RUST_LOG: {error}"))?;
    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(std::io::stderr)
        .with_ansi(false)
        .try_init()
        .map_err(|error| format!("failed to initialize logging: {error}"))?;
    Ok(())
}
