//! Entry point for `c989m-gui`, the native Linux configurator for Cloud Nine C989M.

#![forbid(unsafe_code)]
#![cfg_attr(
    not(test),
    deny(clippy::unwrap_used, clippy::expect_used, clippy::panic)
)]

mod app;
mod state;
mod theme;
mod views;
mod widgets;
mod worker;

#[cfg(feature = "screenshot-driver")]
use std::path::PathBuf;
use std::process::ExitCode;

use app::{AppLaunchConfig, C989mApp};
use eframe::egui;

enum CliOutcome {
    Launch(AppLaunchConfig),
    Help,
    Licenses,
    Version,
    Error(String),
}

fn parse_cli_args<I>(mut args: I) -> CliOutcome
where
    I: Iterator<Item = String>,
{
    let _program = args.next();
    let mut config = AppLaunchConfig::default();

    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--demo" => {
                config.demo_mode = true;
            }
            "--screenshot-dir" => {
                let Some(dir) = args.next() else {
                    return CliOutcome::Error(
                        "--screenshot-dir requires a directory path".to_owned(),
                    );
                };
                if dir.trim().is_empty() {
                    return CliOutcome::Error("--screenshot-dir path cannot be empty".to_owned());
                }
                #[cfg(feature = "screenshot-driver")]
                {
                    config.screenshot_dir = Some(PathBuf::from(dir));
                    config.demo_mode = true;
                }
                #[cfg(not(feature = "screenshot-driver"))]
                {
                    let _ = dir;
                    return CliOutcome::Error(
                        "--screenshot-dir is disabled in default builds (rebuild with `--features screenshot-driver`)"
                            .to_owned(),
                    );
                }
            }
            "--licenses" | "-L" => {
                return CliOutcome::Licenses;
            }
            "--version" | "-V" => {
                return CliOutcome::Version;
            }
            "--help" | "-h" => {
                return CliOutcome::Help;
            }
            other => {
                if let Some(dir) = other.strip_prefix("--screenshot-dir=") {
                    if dir.trim().is_empty() {
                        return CliOutcome::Error(
                            "--screenshot-dir path cannot be empty".to_owned(),
                        );
                    }
                    #[cfg(feature = "screenshot-driver")]
                    {
                        config.screenshot_dir = Some(PathBuf::from(dir));
                        config.demo_mode = true;
                    }
                    #[cfg(not(feature = "screenshot-driver"))]
                    {
                        return CliOutcome::Error(
                            "--screenshot-dir is disabled in default builds (rebuild with `--features screenshot-driver`)"
                                .to_owned(),
                        );
                    }
                }
                #[cfg(feature = "screenshot-driver")]
                if !other.starts_with("--screenshot-dir=") {
                    return CliOutcome::Error(format!("Unknown argument: {other}"));
                }
                #[cfg(not(feature = "screenshot-driver"))]
                {
                    return CliOutcome::Error(format!("Unknown argument: {other}"));
                }
            }
        }
    }

    CliOutcome::Launch(config)
}

fn usage_text() -> &'static str {
    "Cloud Nine C989M — Native Linux Configurator\n\n\
     Usage:\n  \
       c989m-gui [--demo] [--screenshot-dir <dir>]\n  \
       c989m-gui --licenses\n\n\
     Options:\n  \
       --demo                    Skip live USB probe and start in offline Demo Mode\n  \
       --screenshot-dir <dir>    Capture all 9 demo UI states to PNGs and exit\n  \
       -L, --licenses            Print embedded MIT and bundled font licenses and exit\n  \
       -V, --version             Print application version and exit\n  \
       -h, --help                Show this help message"
}

fn print_usage() {
    println!("{}", usage_text());
}

fn format_licenses() -> String {
    format!(
        "================================================================================\n\
         Cloud Nine C989M — Native Linux Configurator (c989m-gui v{})\n\
         Project License (MIT)\n\
         ================================================================================\n\
         {}\n\n\
         {}",
        env!("CARGO_PKG_VERSION"),
        state::EMBEDDED_MIT_LICENSE.trim_end(),
        state::EMBEDDED_FONT_LICENSES.trim_end(),
    )
}

fn print_licenses() {
    println!("{}", format_licenses());
}

fn main() -> ExitCode {
    let config = match parse_cli_args(std::env::args()) {
        CliOutcome::Launch(cfg) => cfg,
        CliOutcome::Help => {
            print_usage();
            return ExitCode::SUCCESS;
        }
        CliOutcome::Licenses => {
            print_licenses();
            return ExitCode::SUCCESS;
        }
        CliOutcome::Version => {
            println!("c989m-gui {}", env!("CARGO_PKG_VERSION"));
            return ExitCode::SUCCESS;
        }
        CliOutcome::Error(msg) => {
            eprintln!("error: {msg}\nRun `c989m-gui --help` for usage.");
            return ExitCode::FAILURE;
        }
    };

    let viewport = egui::ViewportBuilder::default()
        .with_title("Cloud Nine C989M")
        .with_app_id("c989m-gui")
        .with_inner_size([1280.0, 800.0])
        .with_min_inner_size([1024.0, 680.0]);
    #[cfg(feature = "screenshot-driver")]
    let viewport = if config.screenshot_dir.is_some() {
        viewport
            .with_max_inner_size([1280.0, 800.0])
            .with_resizable(false)
    } else {
        viewport
    };

    let options = eframe::NativeOptions {
        viewport,
        ..eframe::NativeOptions::default()
    };

    match eframe::run_native(
        "Cloud Nine C989M",
        options,
        Box::new(move |cc| Ok(Box::new(C989mApp::new(cc, &config)))),
    ) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("failed to launch Cloud Nine C989M GUI: {err}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args<'a>(items: &'a [&'a str]) -> impl Iterator<Item = String> + 'a {
        items.iter().map(|s| (*s).to_owned())
    }

    #[test]
    fn main_cli_parses_default_demo_and_screenshot_dir() {
        match parse_cli_args(args(&["c989m-gui"])) {
            CliOutcome::Launch(cfg) => {
                assert!(!cfg.demo_mode);
                #[cfg(feature = "screenshot-driver")]
                assert!(cfg.screenshot_dir.is_none());
            }
            _ => panic!("expected Launch"),
        }

        match parse_cli_args(args(&["c989m-gui", "--demo"])) {
            CliOutcome::Launch(cfg) => {
                assert!(cfg.demo_mode);
                #[cfg(feature = "screenshot-driver")]
                assert!(cfg.screenshot_dir.is_none());
            }
            _ => panic!("expected Launch"),
        }

        #[cfg(feature = "screenshot-driver")]
        {
            match parse_cli_args(args(&["c989m-gui", "--screenshot-dir", "/tmp/shots"])) {
                CliOutcome::Launch(cfg) => {
                    assert!(cfg.demo_mode);
                    assert_eq!(cfg.screenshot_dir, Some(PathBuf::from("/tmp/shots")));
                }
                _ => panic!("expected Launch"),
            }

            match parse_cli_args(args(&["c989m-gui", "--screenshot-dir=/tmp/shots2"])) {
                CliOutcome::Launch(cfg) => {
                    assert!(cfg.demo_mode);
                    assert_eq!(cfg.screenshot_dir, Some(PathBuf::from("/tmp/shots2")));
                }
                _ => panic!("expected Launch"),
            }
        }

        #[cfg(not(feature = "screenshot-driver"))]
        {
            assert!(matches!(
                parse_cli_args(args(&["c989m-gui", "--screenshot-dir", "/tmp/shots"])),
                CliOutcome::Error(_)
            ));
            assert!(matches!(
                parse_cli_args(args(&["c989m-gui", "--screenshot-dir=/tmp/shots2"])),
                CliOutcome::Error(_)
            ));
        }

        assert!(matches!(
            parse_cli_args(args(&["c989m-gui", "--screenshot-dir"])),
            CliOutcome::Error(_)
        ));
        assert!(matches!(
            parse_cli_args(args(&["c989m-gui", "--help"])),
            CliOutcome::Help
        ));
        assert!(matches!(
            parse_cli_args(args(&["c989m-gui", "--version"])),
            CliOutcome::Version
        ));
        assert!(matches!(
            parse_cli_args(args(&["c989m-gui", "-V"])),
            CliOutcome::Version
        ));
        assert!(matches!(
            parse_cli_args(args(&["c989m-gui", "-h"])),
            CliOutcome::Help
        ));
    }

    #[test]
    fn main_cli_parses_licenses_flags_and_formats_embedded_mit_and_font_notices() {
        assert!(matches!(
            parse_cli_args(args(&["c989m-gui", "--licenses"])),
            CliOutcome::Licenses
        ));
        assert!(matches!(
            parse_cli_args(args(&["c989m-gui", "-L"])),
            CliOutcome::Licenses
        ));
        assert!(matches!(
            parse_cli_args(args(&["c989m-gui", "--demo", "--licenses"])),
            CliOutcome::Licenses
        ));

        let help = usage_text();
        assert!(help.contains("-L, --licenses"));
        assert!(help.contains("9 demo UI states"));

        let licenses = format_licenses();
        assert!(licenses.contains("MIT License"));
        assert!(licenses.contains("Fira Sans"));
        assert!(licenses.contains("SIL OPEN FONT LICENSE Version 1.1"));
        assert!(licenses.contains("DejaVu Sans Mono"));
    }
}
