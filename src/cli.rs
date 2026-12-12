//! Command-line parsing for the file server.
//!
//! Deliberately dependency-free: the flag surface is tiny, so a small
//! hand-written parser keeps the binary lean and the behavior explicit.
//!
//! Supported forms:
//!
//! ```text
//! --directory PATH   --directory=PATH   -d PATH   -dPATH
//! --port PORT        --port=PORT        -p PORT   -pPORT
//! --verbose          -v
//! --simple           -s
//! --help             -h
//! ```

use std::ffi::OsString;

pub const DEFAULT_PORT: u16 = 8989;
pub const DEFAULT_DIRECTORY: &str = ".";

/// Options given on the command line.
///
/// `None` means "not given", so the caller can fall back to an environment
/// variable and then to a default value.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Options {
    pub directory: Option<String>,
    pub port: Option<u16>,
    pub verbose: bool,
    pub simple: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    Run(Options),
    Help,
}

pub fn help() -> String {
    format!(
        "\
sfileserver {version}
Serve the contents of a directory over HTTP.

Usage: sfileserver [OPTIONS]

Options:
  -d, --directory <PATH>  Directory to serve [env: ROOT] [default: {directory}]
  -p, --port <PORT>       Port to listen on, 1-65535 [env: PORT] [default: {port}]
  -v, --verbose           Log every request with status, size and duration
  -s, --simple            Plain minimal listing instead of the styled interface
  -h, --help              Print this help and exit

Precedence: command line option > environment variable > default.
",
        version = env!("CARGO_PKG_VERSION"),
        directory = DEFAULT_DIRECTORY,
        port = DEFAULT_PORT,
    )
}

/// Parse command-line arguments (without the program name).
///
/// Returns [`Outcome::Help`] as soon as `--help`/`-h` is seen; otherwise
/// returns the collected options. Errors are user-facing messages without the
/// `error:` prefix.
pub fn parse<I>(args: I) -> Result<Outcome, String>
where
    I: IntoIterator<Item = OsString>,
{
    let mut options = Options::default();
    let mut args = args.into_iter();

    while let Some(raw) = args.next() {
        let arg = raw
            .to_str()
            .map(str::to_owned)
            .ok_or_else(|| format!("argument is not valid UTF-8: {raw:?}"))?;

        if arg == "--" {
            if let Some(extra) = args.next() {
                return Err(format!(
                    "unexpected argument {:?} (this program takes no positional arguments)",
                    extra.to_string_lossy()
                ));
            }
            continue;
        }

        if let Some(body) = arg.strip_prefix("--") {
            let (name, inline) = match body.split_once('=') {
                Some((name, value)) => (name, Some(value)),
                None => (body, None),
            };
            match name {
                "help" => return Ok(Outcome::Help),
                "verbose" => {
                    reject_inline(inline, "--verbose")?;
                    options.verbose = true;
                }
                "simple" => {
                    reject_inline(inline, "--simple")?;
                    options.simple = true;
                }
                "directory" => {
                    options.directory = Some(flag_value(inline, &mut args, "--directory")?);
                }
                "port" => {
                    let value = flag_value(inline, &mut args, "--port")?;
                    options.port = Some(port_value(&value)?);
                }
                _ => return Err(format!("unknown option '--{name}'")),
            }
            continue;
        }

        if arg.starts_with('-') && arg.len() > 1 {
            let mut flags = arg[1..].chars();
            while let Some(flag) = flags.next() {
                match flag {
                    'h' => return Ok(Outcome::Help),
                    'v' => options.verbose = true,
                    's' => options.simple = true,
                    'd' | 'p' => {
                        // The rest of the cluster is the value (`-d/srv`), or
                        // the value is the next argument (`-d /srv`).
                        let rest: String = flags.by_ref().collect();
                        let label = if flag == 'd' { "-d" } else { "-p" };
                        let value = if rest.is_empty() {
                            flag_value(None, &mut args, label)?
                        } else {
                            rest
                        };
                        if flag == 'd' {
                            options.directory = Some(value);
                        } else {
                            options.port = Some(port_value(&value)?);
                        }
                        break;
                    }
                    _ => return Err(format!("unknown option '-{flag}'")),
                }
            }
            continue;
        }

        return Err(format!(
            "unexpected argument {arg:?} (this program takes no positional arguments)"
        ));
    }

    Ok(Outcome::Run(options))
}

/// Parse a TCP port, rejecting 0 and everything that does not fit in a `u16`.
pub fn parse_port(raw: &str) -> Result<u16, &'static str> {
    match raw.parse::<u16>() {
        Ok(port) if port > 0 => Ok(port),
        _ => Err("expected a number between 1 and 65535"),
    }
}

fn port_value(value: &str) -> Result<u16, String> {
    parse_port(value).map_err(|reason| format!("invalid port {value:?}: {reason}"))
}

fn reject_inline(inline: Option<&str>, flag: &str) -> Result<(), String> {
    match inline {
        Some(_) => Err(format!("option '{flag}' does not take a value")),
        None => Ok(()),
    }
}

fn flag_value(
    inline: Option<&str>,
    args: &mut impl Iterator<Item = OsString>,
    flag: &str,
) -> Result<String, String> {
    let value = match inline {
        Some(value) => value.to_owned(),
        None => match args.next() {
            Some(value) => value
                .into_string()
                .map_err(|bad| format!("value for '{flag}' is not valid UTF-8: {bad:?}"))?,
            None => return Err(format!("option '{flag}' requires a value")),
        },
    };
    if value.is_empty() {
        return Err(format!("option '{flag}' requires a non-empty value"));
    }
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_args(args: &[&str]) -> Result<Outcome, String> {
        parse(args.iter().map(OsString::from))
    }

    fn run(args: &[&str]) -> Options {
        match parse_args(args).expect("arguments should parse") {
            Outcome::Run(options) => options,
            Outcome::Help => panic!("expected options, got help"),
        }
    }

    #[test]
    fn help_is_recognised_in_every_form() {
        for args in [
            &["--help"][..],
            &["-h"][..],
            &["-d", "/srv", "--help"][..],
            &["-vh"][..],
        ] {
            assert_eq!(parse_args(args).unwrap(), Outcome::Help, "{args:?}");
        }
    }

    #[test]
    fn no_arguments_leaves_everything_unset() {
        assert_eq!(run(&[]), Options::default());
    }

    #[test]
    fn directory_accepts_all_documented_forms() {
        for args in [
            &["--directory", "/srv"][..],
            &["--directory=/srv"][..],
            &["-d", "/srv"][..],
            &["-d/srv"][..],
        ] {
            assert_eq!(run(args).directory.as_deref(), Some("/srv"), "{args:?}");
        }
    }

    #[test]
    fn port_accepts_all_documented_forms() {
        for args in [
            &["--port", "8080"][..],
            &["--port=8080"][..],
            &["-p", "8080"][..],
            &["-p8080"][..],
        ] {
            assert_eq!(run(args).port, Some(8080), "{args:?}");
        }
        assert_eq!(run(&["-p65535"]).port, Some(65535));
    }

    #[test]
    fn verbose_and_simple_flags_with_clustering() {
        assert!(run(&["--verbose"]).verbose);
        assert!(run(&["-v"]).verbose);
        assert!(run(&["--simple"]).simple);
        assert!(run(&["-s"]).simple);

        let options = run(&["-vsd", "/srv", "-p9000"]);
        assert!(options.verbose);
        assert!(options.simple);
        assert_eq!(options.directory.as_deref(), Some("/srv"));
        assert_eq!(options.port, Some(9000));
    }

    #[test]
    fn repeated_options_keep_the_last_value() {
        let options = run(&["-d", "/one", "--directory", "/two", "-p", "80", "--port=90"]);
        assert_eq!(options.directory.as_deref(), Some("/two"));
        assert_eq!(options.port, Some(90));
    }

    #[test]
    fn invalid_ports_are_rejected() {
        for raw in ["0", "65536", "abc", "-1"] {
            let err = parse_args(&["--port", raw]).unwrap_err();
            assert!(err.contains("invalid port"), "{raw:?}: {err}");
        }
    }

    #[test]
    fn missing_values_are_rejected() {
        for args in [
            &["--directory"][..],
            &["-d"][..],
            &["--port"][..],
            &["-p"][..],
        ] {
            let err = parse_args(args).unwrap_err();
            assert!(err.contains("requires a value"), "{args:?}: {err}");
        }
        assert!(parse_args(&["--directory="])
            .unwrap_err()
            .contains("non-empty"));
        assert!(parse_args(&["--port="]).unwrap_err().contains("non-empty"));
    }

    #[test]
    fn unknown_and_unexpected_arguments_are_rejected() {
        assert!(parse_args(&["--bogus"])
            .unwrap_err()
            .contains("unknown option '--bogus'"));
        assert!(parse_args(&["-x"])
            .unwrap_err()
            .contains("unknown option '-x'"));
        assert!(parse_args(&["some/path"])
            .unwrap_err()
            .contains("unexpected argument"));
    }

    #[test]
    fn boolean_flags_do_not_take_a_value() {
        for args in [&["--verbose=yes"][..], &["--simple=yes"][..]] {
            let err = parse_args(args).unwrap_err();
            assert!(err.contains("does not take a value"), "{args:?}: {err}");
        }
    }

    #[test]
    fn options_after_terminator_are_rejected() {
        let err = parse_args(&["--", "stray"]).unwrap_err();
        assert!(err.contains("unexpected argument"), "{err}");
        assert_eq!(run(&["--"]), Options::default());
    }

    #[test]
    fn help_text_documents_every_option() {
        let text = help();
        for needle in [
            "Usage: sfileserver",
            "--directory",
            "-d",
            "--port",
            "-p",
            "--verbose",
            "-v",
            "--simple",
            "-s",
            "--help",
            "-h",
            "ROOT",
            "PORT",
        ] {
            assert!(text.contains(needle), "help is missing {needle:?}:\n{text}");
        }
    }
}
