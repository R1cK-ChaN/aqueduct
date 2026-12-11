//! Command-line replay of one coin through the linked strategy.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fmt::Display;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::str::FromStr;
use std::time::{Duration, Instant};

use hl_codec::hyperliquid::{Network, instrument_id};
use hl_rules::RuleBook;
use hl_run::session::{Session, SessionStart};
use hl_run::{QuotePriceRange, replay, select_rules};
use hl_sim::{
    JumpShare, MODEL_NAME, QUEUE_MODEL_NAME, QueueSettings, SimConfig, SimGateway,
    config_from_session,
};
use hl_strategy::{BuiltStrategy, Strategy, StrategyFactory, StrategyHost};
use hl_types::InstrumentId;
use serde_json::json;

use crate::recording::{Recording, read_recordings};
use crate::session::{
    CheckSummary, ReplayComponents, SessionError, check_external_session, check_session,
};
use crate::summary::{self, JsonObject};
use crate::{LinkedStrategy, build_identity, executable_sha256, output, pnl, replay_into_session};

fn usage(external: bool) {
    let program = if external {
        "<your-program>"
    } else {
        "hl-backtest"
    };
    eprintln!(
        "\
usage: {program} run --coin <coin> [--strategy <name>] [--param.KEY <value>]...
           --order-latency-ms <n> --report-latency-ms <n> --maker-fee-bps <rate>
           [--network mainnet|testnet] [--min-notional <usd>]
           [--fill-model strict_trade_through|l2_queue] [--jump-share <0..1>]
           [--rules-file <path>] [--session-out <path>] [--] <file>...
       {program} run --check-session <session.jsonl>"
    );
    if !external {
        eprintln!(
            "fixed_spread requires --half-spread <price> and --qty <size>, or their --param.KEY spellings"
        );
    }
}

const STRATEGY_TAG: u8 = 1;

struct Command<'a, S> {
    coin: &'a str,
    network: Network,
    files: Vec<PathBuf>,
    session_out: Option<PathBuf>,
    rules_file: Option<PathBuf>,
    instrument: InstrumentId,
    built: BuiltStrategy<S>,
    sim: SimConfig,
    queue: Option<QueueSettings>,
    // Preserve the supplied decimal spellings in the JSON summary.
    summary: JsonObject,
}

fn number<T: FromStr>(flag: &str, text: &str) -> Result<T, String>
where
    T::Err: Display,
{
    text.parse().map_err(|error| format!("{flag}: {error}"))
}

fn parse<'a, F: StrategyFactory>(
    args: &'a [OsString],
    program: &LinkedStrategy<F>,
) -> Result<Command<'a, F::Strategy>, String> {
    let mut args = args.iter();
    if args.next().and_then(|arg| arg.to_str()) != Some("run") {
        return Err("expected the run subcommand".into());
    }
    let mut flags = BTreeMap::new();
    let mut parameters = BTreeMap::new();
    let mut files = Vec::new();
    let mut session_out = None;
    let mut rules_file = None;
    while let Some(arg) = args.next() {
        if arg.as_encoded_bytes().starts_with(b"--param.") && arg.to_str().is_none() {
            return Err("strategy parameter key must be UTF-8".into());
        }
        let Some(flag) = arg.to_str().filter(|word| word.starts_with('-')) else {
            files.push(PathBuf::from(arg));
            continue;
        };
        let key = match flag {
            "--half-spread" if !program.is_external() => Some("half_spread_quote_per_base"),
            "--qty" if !program.is_external() => Some("qty_base"),
            _ => flag.strip_prefix("--param."),
        };
        if let Some(key) = key {
            if key.is_empty() {
                return Err("empty parameter key in --param.; use --param.KEY VALUE".into());
            }
            let value = args
                .next()
                .ok_or_else(|| format!("missing value for {flag}"))?;
            let value = value
                .to_str()
                .ok_or_else(|| format!("{flag} value must be UTF-8"))?;
            if parameters.insert(key, value).is_some() {
                return Err(format!("duplicate strategy parameter {key} (at {flag})"));
            }
            continue;
        }
        match flag {
            "--session-out" | "--rules-file" => {
                let path = args
                    .next()
                    .filter(|p| !p.is_empty() && !p.as_encoded_bytes().starts_with(b"--"))
                    .ok_or_else(|| format!("missing value for {flag}"))?;
                let option = if flag == "--rules-file" {
                    &mut rules_file
                } else {
                    &mut session_out
                };
                if option.replace(PathBuf::from(path)).is_some() {
                    return Err(format!("duplicate option {flag}"));
                }
                continue;
            }
            "--" => {
                files.extend(args.map(PathBuf::from));
                break;
            }
            "--coin"
            | "--strategy"
            | "--order-latency-ms"
            | "--report-latency-ms"
            | "--maker-fee-bps"
            | "--network"
            | "--min-notional"
            | "--fill-model"
            | "--jump-share" => {}
            _ => return Err(format!("unknown option {flag}")),
        }
        let value = args
            .next()
            .ok_or_else(|| format!("missing value for {flag}"))?;
        let value = if flag == "--strategy" {
            value.to_str().ok_or("--strategy name must be UTF-8")?
        } else {
            value
                .to_str()
                .filter(|text| !text.is_empty() && !text.starts_with("--"))
                .ok_or_else(|| format!("missing value for {flag}"))?
        };
        if flags.insert(flag, value).is_some() {
            return Err(format!("duplicate option {flag}"));
        }
    }
    if files.is_empty() {
        return Err("no recording files given".into());
    }
    let required = |key: &str| {
        flags
            .get(key)
            .copied()
            .ok_or_else(|| format!("missing {key}"))
    };
    let coin = required("--coin")?;
    let network = match flags.get("--network") {
        Some(name) => {
            Network::from_short_name(name).ok_or("--network must be mainnet or testnet")?
        }
        None => Network::Mainnet,
    };
    let instrument = instrument_id(network, coin);
    let name = flags.get("--strategy").copied().unwrap_or(F::NAME);
    let factory = program.select(name)?;
    let pairs = parameters
        .iter()
        .map(|(&key, &value)| (key.to_owned(), value.to_owned()))
        .collect::<Vec<_>>();
    let built = factory
        .build(instrument, &pairs)
        .map_err(|error| format!("strategy {name:?}: {error}"))?;
    let maker_fee_bps = required("--maker-fee-bps")?;
    // Simulation default from HL-27 in docs/venues/hyperliquid.md.
    let min_notional = flags.get("--min-notional").copied().unwrap_or("10");
    let order_ms = number("--order-latency-ms", required("--order-latency-ms")?)?;
    let report_ms = number("--report-latency-ms", required("--report-latency-ms")?)?;
    let sim = SimConfig::from_parameters(&[
        (
            "order_latency_ns".into(),
            Duration::from_millis(order_ms).as_nanos().to_string(),
        ),
        (
            "report_latency_ns".into(),
            Duration::from_millis(report_ms).as_nanos().to_string(),
        ),
        ("maker_fee_bps".into(), maker_fee_bps.to_owned()),
        ("min_order_notional_usd".into(), min_notional.to_owned()),
    ])?;
    let fill_model = flags.get("--fill-model").copied().unwrap_or(MODEL_NAME);
    let queue = match fill_model {
        MODEL_NAME => {
            if flags.contains_key("--jump-share") {
                return Err(format!(
                    "--jump-share requires --fill-model {QUEUE_MODEL_NAME}"
                ));
            }
            None
        }
        QUEUE_MODEL_NAME => Some(QueueSettings {
            jump_share: match flags.get("--jump-share") {
                Some(text) => JumpShare::parse(text).map_err(|error| format!("--{error}"))?,
                None => JumpShare::ONE,
            },
            ..QueueSettings::F0
        }),
        other => {
            return Err(format!(
                "--fill-model must be {MODEL_NAME} or {QUEUE_MODEL_NAME}, not {other}"
            ));
        }
    };
    let mut summary = JsonObject::new([
        ("coin", json!(coin)),
        ("network", json!(network.short_name())),
        ("files", json!(files.len())),
    ]);
    if program.is_external() {
        summary.append_strategy(name, &built.parameters);
    } else {
        // The fixed-spread factory validated both keys. Keep the supplied decimal spellings.
        summary.extend([
            (
                "half_spread",
                json!(parameters["half_spread_quote_per_base"]),
            ),
            ("qty", json!(parameters["qty_base"])),
        ]);
    }
    summary.extend([
        ("order_latency_ms", json!(order_ms)),
        ("report_latency_ms", json!(report_ms)),
        ("maker_fee_bps", json!(maker_fee_bps)),
        ("min_notional", json!(min_notional)),
        ("fill_model", json!(fill_model)),
    ]);
    if let Some(settings) = &queue {
        summary.append_queue_settings(settings);
    }
    Ok(Command {
        coin,
        network,
        files,
        session_out,
        rules_file,
        instrument,
        built,
        sim,
        queue,
        summary,
    })
}

fn validate_ranges(
    recording: &Recording,
    price_range: QuotePriceRange,
    sim: SimConfig,
) -> Result<(), String> {
    for event in &recording.events {
        price_range.validate(event)?;
    }
    let latency_ns = (sim.order_latency + sim.report_latency).as_nanos();
    if let Some(last) = recording.events.last()
        && i128::from(last.ts_local.as_nanos()) + latency_ns as i128 > i128::from(i64::MAX)
    {
        return Err("report time with these latencies exceeds the timestamp range".into());
    }

    Ok(())
}

fn host_and_sim<S: Strategy>(
    strategy: S,
    tag: u8,
    config: SimConfig,
    queue: Option<QueueSettings>,
    rules: Option<RuleBook>,
) -> (StrategyHost<S>, SimGateway) {
    let (host, sim) = match rules {
        Some(book) => (
            StrategyHost::with_rules(strategy, tag, book.clone()),
            SimGateway::with_rules(config, book),
        ),
        None => (StrategyHost::new(strategy, tag), SimGateway::new(config)),
    };
    match queue {
        Some(settings) => (host, sim.with_queue(settings)),
        None => (host, sim),
    }
}

fn components<F: StrategyFactory>(
    program: &LinkedStrategy<F>,
    start: &SessionStart,
    recording: &Recording,
) -> Result<ReplayComponents<F::Strategy>, String> {
    let factory = program.select(&start.strategy_name)?;
    let (config, queue) = config_from_session(&start.sim_model, &start.sim)?;
    let built = factory.build(start.instrument, &start.strategy)?;
    validate_ranges(recording, program.price_range(&built.strategy), config)?;
    let book = start.rule_book().map_err(|error| error.to_string())?;
    let (host, sim) = host_and_sim(built.strategy, start.strategy_tag, config, queue, book);
    let sim_parameters = sim.parameters();
    Ok(ReplayComponents {
        host,
        sim,
        strategy_parameters: built.parameters,
        sim_parameters,
        rules: start.rules.clone(),
    })
}

fn run<F: StrategyFactory>(
    mut command: Command<'_, F::Strategy>,
    program: &LinkedStrategy<F>,
) -> Result<(), Box<dyn std::error::Error>> {
    let start = Instant::now();
    if let Some(path) = &command.session_out {
        output::require_unused(path)?;
    }
    let (book, rules) = match &command.rules_file {
        Some(path) => {
            let text = fs::read_to_string(path);
            let selected = select_rules(path, text, command.network, command.coin)?;
            command.summary.append_rules(&selected.versions);
            (Some(selected.book), selected.versions)
        }
        None => {
            eprintln!("hl-backtest: no grid check applied");
            (None, Vec::new())
        }
    };
    let recording = read_recordings(&command.files, command.network, command.coin)?;
    let read_decode_ms = start.elapsed().as_millis();
    if recording.stats.bbo == 0 {
        return Err(format!("no bbo event for coin {}", command.coin).into());
    }
    let built = command.built;
    validate_ranges(
        &recording,
        program.price_range(&built.strategy),
        command.sim,
    )?;
    let (mut host, mut sim) = host_and_sim(
        built.strategy,
        STRATEGY_TAG,
        command.sim,
        command.queue,
        book,
    );
    let start = Instant::now();
    let stop = recording
        .stop_time
        .expect("a recording with a BBO has a complete record");
    let (trace, pnl, session) = if let Some(path) = &command.session_out {
        let build = build_identity();
        let start = SessionStart {
            commit: build.commit,
            dirty: build.dirty,
            driver: "backtest".into(),
            network: command.network,
            source: None,
            coin: command.coin.into(),
            instrument: command.instrument,
            process_start_wall_ns: None,
            strategy_name: F::NAME.into(),
            strategy_tag: STRATEGY_TAG,
            strategy: built.parameters,
            sim_model: sim.model_name().into(),
            sim: sim.parameters(),
            rules,
        };
        let digest = program.is_external().then(executable_sha256).transpose()?;
        let session = Session::with_binary_sha256(&start, digest.as_ref());
        let manifest = output::manifest(&recording, path)?;
        let (session, trace, pnl) =
            replay_into_session(&recording, &start, session, manifest, &mut host, &mut sim)?;
        (trace, pnl, Some((path, session)))
    } else {
        let trace = replay(&mut host, &mut sim, &recording.events, stop)
            .map_err(|error| error.for_pair(command.network, command.coin))?;
        let pnl =
            hl_run::pnl::summarize(command.instrument, &recording.events, &trace.order_events)?;
        (trace, pnl, None)
    };
    let replay_ms = start.elapsed().as_millis();

    summary::add_results(
        &mut command.summary,
        &recording,
        &trace,
        host.orders().len(),
        command.sim.report_latency,
    )?;
    command.summary.append_object("pnl", pnl::json(&pnl));
    if let Some((path, session)) = session {
        output::seal(path, &session)?;
    }
    writeln!(io::stdout().lock(), "{}", command.summary)?;
    eprintln!("read_decode_ms={read_decode_ms} replay_ms={replay_ms}");
    Ok(())
}

fn check<F: StrategyFactory>(
    path: &Path,
    program: &LinkedStrategy<F>,
) -> Result<CheckSummary, SessionError> {
    let factory =
        |start: &SessionStart, recording: &Recording| components(program, start, recording);
    let build = build_identity();
    if program.is_external() {
        check_external_session(path, &build, &executable_sha256()?, factory)
    } else {
        check_session(path, &build, factory)
    }
}

// Gregorian civil date of a UTC midnight, using the same March-based
// 400-year cycle as the recorder's UTC file labels.
fn utc_midnight(cutoff: hl_types::Timestamp) -> String {
    let days = cutoff.as_nanos().div_euclid(86_400_000_000_000);
    let shifted = days + 719_468;
    let era = shifted.div_euclid(146_097);
    let day_of_era = shifted.rem_euclid(146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_index = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_index + 2) / 5 + 1;
    let month = if month_index < 10 {
        month_index + 3
    } else {
        month_index - 9
    };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}T00:00:00Z")
}

/// Runs a recording backtest or verifies a saved session with the linked strategy.
/// Pass arguments after the executable name, including the `run` subcommand.
/// A new run selects the factory by name (`--strategy`, defaulting to `F::NAME`)
/// and passes its UTF-8 `--param.KEY VALUE` pairs to `build`. On Linux the same
/// external executable can verify a saved session with `run --check-session PATH`.
pub fn run_cli<F: StrategyFactory>(args: &[OsString], program: LinkedStrategy<F>) -> ExitCode {
    if let [run, flag, path] = args
        && run == "run"
        && flag == "--check-session"
        && !path.is_empty()
        && !path.as_encoded_bytes().starts_with(b"--")
    {
        return match check(path.as_ref(), &program) {
            Ok(summary) => {
                if let Some(cutoff) = summary.checkpoint {
                    println!(
                        "checkpoint {} matches ({} rows)",
                        utc_midnight(cutoff),
                        summary.rows
                    );
                } else {
                    println!("session matches ({} rows)", summary.rows);
                }
                ExitCode::SUCCESS
            }
            Err(error) => {
                eprintln!("hl-backtest: {error}");
                ExitCode::FAILURE
            }
        };
    }
    let command = match parse(args, &program) {
        Ok(command) => command,
        Err(error) => {
            eprintln!("hl-backtest: {error}");
            usage(program.is_external());
            return ExitCode::from(2);
        }
    };
    match run(command, &program) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("hl-backtest: {error}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hl_strategy::FixedSpreadQuoter;

    fn parse_fixed(args: &[OsString]) -> Result<Command<'_, FixedSpreadQuoter>, String> {
        parse(args, &LinkedStrategy::fixed_spread())
    }

    #[test]
    fn basis_points_are_exact_in_simulator_units() {
        for (input, raw) in [
            ("1.50000", 15_000),
            ("-0.1", -1_000),
            ("0.0001", 1),
            ("10000", 100_000_000),
            ("-10000.0000", -100_000_000),
        ] {
            assert_eq!(fee_from_args(input).unwrap(), raw);
        }
        for invalid in [
            "0.00001",
            "1e-3",
            "1.",
            "",
            ".1",
            "0..1",
            "-10000.001",
            "10001",
        ] {
            assert!(fee_from_args(invalid).is_err(), "{invalid}");
        }
    }

    fn fee_from_args(value: &str) -> Result<i64, String> {
        let mut args = args();
        *args.last_mut().unwrap() = value.into();
        args.push("one.zst".into());
        Ok(parse_fixed(&args)?.sim.maker_fee.as_e8())
    }

    fn args() -> Vec<OsString> {
        "run --coin BTC --half-spread 2.00 --qty 0.020 --order-latency-ms 400 --report-latency-ms 250 --maker-fee-bps -0.1"
            .split_whitespace().map(OsString::from).collect()
    }

    #[test]
    fn accepts_explicit_network_minimum_and_literal_paths() {
        let mut input = args();
        input.extend(
            [
                "--network",
                "testnet",
                "--min-notional",
                "20.00",
                "--",
                "--one.zst",
            ]
            .map(OsString::from),
        );
        let command = parse_fixed(&input).unwrap();
        assert_eq!(command.network, Network::Testnet);
        assert_eq!(command.files, [PathBuf::from("--one.zst")]);
        assert_eq!(command.sim.min_order_notional, "20".parse().unwrap());
        let summary: serde_json::Value =
            serde_json::from_str(&command.summary.to_string()).unwrap();
        assert_eq!(summary["half_spread"], "2.00");
        assert_eq!(summary["min_notional"], "20.00");
    }

    #[test]
    fn fixed_spread_aliases_and_named_parameters_preserve_summary_and_session_settings() {
        let mut aliases = args();
        aliases.push("one.zst".into());
        let expected = parse_fixed(&aliases).unwrap();
        let mut named = aliases.clone();
        for (alias, parameter) in [
            ("--half-spread", "--param.half_spread_quote_per_base"),
            ("--qty", "--param.qty_base"),
        ] {
            let index = named.iter().position(|arg| arg == alias).unwrap();
            named[index] = parameter.into();
            for (mut input, duplicate) in [(aliases.clone(), parameter), (named.clone(), alias)] {
                input.extend([duplicate, "7"].map(OsString::from));
                let error = parse_fixed(&input)
                    .err()
                    .expect("duplicate parameter rejected");
                assert!(error.contains("duplicate strategy parameter"), "{error}");
            }
        }
        named.extend(["--strategy", "fixed_spread"].map(OsString::from));
        let command = parse_fixed(&named).unwrap();
        assert_eq!(command.summary.to_string(), expected.summary.to_string());
        assert_eq!(command.built.parameters, expected.built.parameters);
        for value in ["0", "-0.0001"] {
            for parameter in ["--param.half_spread_quote_per_base", "--param.qty_base"] {
                let mut input = named.clone();
                let index = input.iter().position(|arg| arg == parameter).unwrap();
                input[index + 1] = value.into();
                assert!(parse_fixed(&input).is_err());
            }
        }
    }

    #[test]
    fn strategy_name_consumes_the_next_utf8_argument_verbatim() {
        for name in ["--leading-dash", "", "--"] {
            let mut input = args();
            input.extend(["one.zst", "--strategy", name].map(OsString::from));
            let message = parse_fixed(&input).err().expect("unknown factory name");
            assert_eq!(
                message,
                format!("unknown strategy_name {name:?}, linked strategy is \"fixed_spread\"")
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn parameter_keys_and_values_require_utf8_and_literal_paths_accept_bytes() {
        use std::os::unix::ffi::OsStringExt;

        let flag = OsString::from_vec(b"--param.\xff".to_vec());
        let mut input = args();
        input.push(flag.clone());
        assert!(
            parse_fixed(&input)
                .err()
                .unwrap()
                .contains("key must be UTF-8")
        );
        input.pop();
        input.extend(["--param.key".into(), OsString::from_vec(vec![0xff])]);
        assert!(
            parse_fixed(&input)
                .err()
                .unwrap()
                .contains("value must be UTF-8")
        );
        let mut input = args();
        input.extend(["--".into(), flag.clone()]);
        assert_eq!(parse_fixed(&input).unwrap().files, [PathBuf::from(flag)]);
    }

    #[test]
    fn rejects_incomplete_and_invalid_options_before_opening_files() {
        assert!(parse_fixed(&args()).is_err());
        for flag in [
            "--coin",
            "--half-spread",
            "--qty",
            "--order-latency-ms",
            "--report-latency-ms",
            "--maker-fee-bps",
        ] {
            let mut input = args();
            let index = input.iter().position(|arg| arg == flag).unwrap();
            input.drain(index..=index + 1);
            input.push("one.zst".into());
            assert!(parse_fixed(&input).is_err(), "{flag}");
        }
        for (key, value) in [
            ("--network", "unknown"),
            ("--min-notional", "-1"),
            ("--bogus", "1"),
            ("--qty", "1"),
        ] {
            let mut input = args();
            input.extend(["one.zst", key, value].map(OsString::from));
            assert!(parse_fixed(&input).is_err(), "{key}");
        }
    }
}
