//! Command-line replay of one coin through the built-in strategy or a strategy module.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fmt::Display;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::str::FromStr;
use std::time::{Duration, Instant};

use hl_codec::hyperliquid::{Network, instrument_id};
use hl_rules::RuleBook;
use hl_run::pnl::AccountInterval;
use hl_run::session::{Session, SessionStart, SessionStrategy};
use hl_run::{replay, select_fixed_spread, select_rules, validate_quote_prices};
use hl_sim::{
    JumpShare, MODEL_NAME, QUEUE_MODEL_NAME, QueueSettings, SimConfig, SimGateway,
    config_from_session,
};
use hl_strategy::{
    BuiltStrategy, FixedSpreadFactory, FixedSpreadQuoter, Strategy, StrategyFactory, StrategyHost,
};
use hl_types::{InstrumentId, Px};
use hl_wasm_host::{ModuleArtifact, ModuleStrategy};
use serde_json::json;

use crate::recording::{Recording, decoded, read_recordings, read_recordings_decoded};
use crate::session::{CheckSummary, ReplayComponents, SessionError, check_session};
use crate::summary::{self, JsonObject};
use crate::{analyze, build_identity, market, output, pnl, replay_into_session};

fn usage(command: Option<&str>) {
    const RUN: &str = "\
usage: hl-backtest run --coin <coin> [--strategy-module <module.wasm>] [--strategy <name>] [--param.KEY <value>]...
           --order-latency-ms <n> --report-latency-ms <n> --maker-fee-bps <rate>
           [--network mainnet|testnet] [--min-notional <usd>]
           [--fill-model strict_trade_through|l2_queue] [--jump-share <0..1>]
           [--rules-file <path>] [--session-out <path>] [--decoded <directory>]
           [--account-out <path> [--account-interval-ms <n>]] [--] <file>...
       hl-backtest run --check-session <session.jsonl> [--strategy-module <module.wasm>]
fixed_spread requires --half-spread <price> and --qty <size>, or their --param.KEY spellings";
    const DECODE: &str = "usage: hl-backtest decode --coin <coin> [--coin <coin>]... \
        --out <directory> [--jobs <n>] [--network mainnet|testnet] [--] <file>...";
    const MARKET: &str = "usage: hl-backtest market --coin <coin> --out <directory> \
        [--network mainnet|testnet] [--chunk-ms <n>] [--] <file>...";
    const ANALYZE: &str = "usage: hl-backtest analyze --session <path> --out <directory> \
        [--horizons-ms <list>] [--] [<file>...]";
    match command {
        Some("run") => eprintln!("{RUN}"),
        Some("decode") => eprintln!("{DECODE}"),
        Some("market") => eprintln!("{MARKET}"),
        Some("analyze") => eprintln!("{ANALYZE}"),
        _ => eprintln!("{RUN}\n{DECODE}\n{MARKET}\n{ANALYZE}"),
    }
}

const STRATEGY_TAG: u8 = 1;

struct Options<'a> {
    coin: &'a str,
    network: Network,
    files: Vec<PathBuf>,
    decoded: Option<PathBuf>,
    session_out: Option<PathBuf>,
    account_out: Option<output::AccountOutput>,
    rules_file: Option<PathBuf>,
    module: Option<PathBuf>,
    instrument: InstrumentId,
    name: Option<&'a str>,
    parameters: Vec<(String, String)>,
    sim: SimConfig,
    queue: Option<QueueSettings>,
    order_ms: u64,
    report_ms: u64,
    maker_fee_bps: &'a str,
    min_notional: &'a str,
    fill_model: &'a str,
}

fn number<T: FromStr>(flag: &str, text: &str) -> Result<T, String>
where
    T::Err: Display,
{
    text.parse().map_err(|error| format!("{flag}: {error}"))
}

fn network(name: Option<&str>) -> Result<Network, String> {
    Network::from_short_name(name.unwrap_or("mainnet"))
        .ok_or_else(|| "--network must be mainnet or testnet".into())
}

struct DecodeOptions<'a> {
    coins: Vec<&'a str>,
    network: Network,
    jobs: usize,
    out: &'a Path,
    files: Vec<PathBuf>,
}

fn parse_decode(args: &[OsString]) -> Result<DecodeOptions<'_>, String> {
    let mut args = args.iter();
    let mut flags = BTreeMap::new();
    let mut coins = Vec::new();
    let mut files = Vec::new();
    while let Some(arg) = args.next() {
        let Some(flag) = arg.to_str().filter(|word| word.starts_with('-')) else {
            files.push(PathBuf::from(arg));
            continue;
        };
        match flag {
            "--" => {
                files.extend(args.map(PathBuf::from));
                break;
            }
            "--coin" | "--out" | "--network" | "--jobs" => {}
            _ => return Err(format!("unknown option {flag}")),
        }
        let value = args
            .next()
            .filter(|arg| !arg.is_empty() && !arg.as_encoded_bytes().starts_with(b"--"))
            .ok_or_else(|| format!("missing value for {flag}"))?;
        if flag == "--coin" {
            let coin = value.to_str().ok_or("--coin must be UTF-8")?;
            if !coins.contains(&coin) {
                coins.push(coin);
            }
        } else if flags.insert(flag, value).is_some() {
            return Err(format!("duplicate option {flag}"));
        }
    }
    if files.is_empty() {
        return Err("no recording files given".into());
    }
    if coins.is_empty() {
        return Err("missing --coin".into());
    }
    let text = |flag: &str| {
        flags
            .get(flag)
            .map(|value| {
                value
                    .to_str()
                    .ok_or_else(|| format!("{flag} must be UTF-8"))
            })
            .transpose()
    };
    let jobs = number("--jobs", text("--jobs")?.unwrap_or("1"))?;
    if jobs == 0 {
        return Err("--jobs must be positive".into());
    }
    Ok(DecodeOptions {
        coins,
        files,
        network: network(text("--network")?)?,
        jobs,
        out: Path::new(flags.remove("--out").ok_or("missing --out")?),
    })
}

fn parse_market(args: &[OsString]) -> Result<market::Options<'_>, String> {
    let mut args = args.iter();
    let mut files = Vec::new();
    let mut flags = BTreeMap::new();
    while let Some(arg) = args.next() {
        let Some(flag) = arg.to_str().filter(|word| word.starts_with('-')) else {
            files.push(PathBuf::from(arg));
            continue;
        };
        match flag {
            "--" => {
                files.extend(args.map(PathBuf::from));
                break;
            }
            "--coin" | "--out" | "--network" | "--chunk-ms" => {}
            _ => return Err(format!("unknown option {flag}")),
        }
        let value = args
            .next()
            .filter(|arg| !arg.is_empty() && !arg.as_encoded_bytes().starts_with(b"--"))
            .ok_or_else(|| format!("missing value for {flag}"))?;
        if flags.insert(flag, value).is_some() {
            return Err(format!("duplicate option {flag}"));
        }
    }
    if files.is_empty() {
        return Err("no recording files given".into());
    }
    let text = |flag: &str| {
        flags
            .get(flag)
            .map(|value| {
                value
                    .to_str()
                    .ok_or_else(|| format!("{flag} must be UTF-8"))
            })
            .transpose()
    };
    let chunk_ms: i64 = number("--chunk-ms", text("--chunk-ms")?.unwrap_or("300000"))?;
    if chunk_ms <= 0 || 86_400_000 % chunk_ms != 0 {
        return Err("--chunk-ms: expected a positive divisor of 86400000".into());
    }
    Ok(market::Options {
        files,
        out: Path::new(flags.get("--out").ok_or("missing --out")?)
            .components()
            .collect(),
        network: network(text("--network")?)?,
        coin: text("--coin")?.ok_or("missing --coin")?,
        chunk_ms,
    })
}

fn parse(args: &[OsString]) -> Result<Options<'_>, String> {
    let mut args = args.iter();
    if args.next().and_then(|arg| arg.to_str()) != Some("run") {
        return Err("expected the run, decode, market or analyze subcommand".into());
    }
    let mut flags = BTreeMap::new();
    let mut parameters = BTreeMap::new();
    let mut files = Vec::new();
    let mut session_out = None;
    let mut decoded = None;
    let mut account_out = None;
    let mut rules_file = None;
    let mut module = None;
    let mut alias = None;
    while let Some(arg) = args.next() {
        if arg.as_encoded_bytes().starts_with(b"--param.") && arg.to_str().is_none() {
            return Err("strategy parameter key must be UTF-8".into());
        }
        let Some(flag) = arg.to_str().filter(|word| word.starts_with('-')) else {
            files.push(PathBuf::from(arg));
            continue;
        };
        if matches!(flag, "--half-spread" | "--qty") {
            alias = Some(flag);
        }
        let key = match flag {
            "--half-spread" => Some("half_spread_quote_per_base"),
            "--qty" => Some("qty_base"),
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
            flag @ ("--session-out" | "--account-out" | "--rules-file" | "--strategy-module"
            | "--decoded") => {
                let path = args
                    .next()
                    .filter(|p| !p.is_empty() && !p.as_encoded_bytes().starts_with(b"--"))
                    .ok_or_else(|| format!("missing value for {flag}"))?;
                let option = match flag {
                    "--decoded" => &mut decoded,
                    "--account-out" => &mut account_out,
                    "--rules-file" => &mut rules_file,
                    "--strategy-module" => &mut module,
                    _ => &mut session_out,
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
            | "--account-interval-ms"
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
    if module.is_some()
        && let Some(flag) = alias
    {
        return Err(format!(
            "{flag} is available only for the built-in strategy"
        ));
    }
    if files.is_empty() {
        return Err("no recording files given".into());
    }
    let account_out = match account_out {
        Some(path) => {
            if let Some(session) = &session_out {
                output::check_paths(session, &path)?;
            }
            let flag = "--account-interval-ms";
            let ms = number(flag, flags.get(flag).copied().unwrap_or("60000"))?;
            let interval =
                AccountInterval::from_millis(ms).map_err(|error| format!("{flag}: {error}"))?;
            Some(output::AccountOutput { path, interval })
        }
        None if flags.contains_key("--account-interval-ms") => {
            return Err("--account-interval-ms requires --account-out".into());
        }
        None => None,
    };
    let required = |key: &str| {
        flags
            .get(key)
            .copied()
            .ok_or_else(|| format!("missing {key}"))
    };
    let coin = required("--coin")?;
    let network = network(flags.get("--network").copied())?;
    let instrument = instrument_id(network, coin);
    let name = flags.get("--strategy").copied();
    let parameters = parameters
        .into_iter()
        .map(|(key, value)| (key.to_owned(), value.to_owned()))
        .collect();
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
    Ok(Options {
        coin,
        network,
        files,
        decoded,
        session_out,
        account_out,
        rules_file,
        module,
        instrument,
        name,
        parameters,
        sim,
        queue,
        order_ms,
        report_ms,
        maker_fee_bps,
        min_notional,
        fill_model,
    })
}

impl Options<'_> {
    fn summary(&self, name: &str, canonical: &[(String, String)]) -> JsonObject {
        let mut summary = JsonObject::new([
            ("coin", json!(self.coin)),
            ("network", json!(self.network.short_name())),
            ("files", json!(self.files.len())),
        ]);
        if self.module.is_some() {
            summary.append_strategy(name, canonical);
        } else {
            // The built-in factory checked these keys. Preserve the user's decimal spellings.
            let supplied = |key| {
                &self
                    .parameters
                    .iter()
                    .find(|(k, _)| k == key)
                    .expect("validated parameter")
                    .1
            };
            summary.extend([
                ("half_spread", json!(supplied("half_spread_quote_per_base"))),
                ("qty", json!(supplied("qty_base"))),
            ]);
        }
        summary.extend([
            ("order_latency_ms", json!(self.order_ms)),
            ("report_latency_ms", json!(self.report_ms)),
            ("maker_fee_bps", json!(self.maker_fee_bps)),
            ("min_notional", json!(self.min_notional)),
            ("fill_model", json!(self.fill_model)),
        ]);
        if let Some(settings) = &self.queue {
            summary.append_queue_settings(settings);
        }
        summary
    }

    fn build_fixed_spread(&self) -> Result<BuiltStrategy<FixedSpreadQuoter>, String> {
        let name = self.name.unwrap_or(FixedSpreadFactory::NAME);
        select_fixed_spread(name)?
            .build(self.instrument, &self.parameters)
            .map_err(|error| format!("strategy {name:?}: {error}"))
    }
}

fn validate_ranges(
    recording: &Recording,
    half_spread: Option<Px>,
    sim: SimConfig,
) -> Result<(), String> {
    if let Some(spread) = half_spread {
        for event in &recording.events {
            validate_quote_prices(event, spread)?;
        }
    }
    let latency_ns = (sim.order_latency + sim.report_latency).as_nanos();
    // A module can request a timer up to the inclusive stop, even after the final market input.
    let last = if half_spread.is_none() {
        recording.stop_time
    } else {
        recording.events.last().map(|event| event.ts_local)
    };
    if let Some(last) = last
        && i128::from(last.as_nanos().max(0)) + latency_ns as i128 > i128::from(i64::MAX)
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

fn fixed_spread_components(
    start: &SessionStart,
    recording: &Recording,
) -> Result<ReplayComponents<FixedSpreadQuoter>, String> {
    let factory = select_fixed_spread(&start.strategy_name)?;
    let (config, queue) = config_from_session(&start.sim_model, &start.sim)?;
    let built = factory.build(start.instrument, &start.strategy)?;
    validate_ranges(recording, Some(built.strategy.half_spread()), config)?;
    replay_components(start, built, config, queue)
}

fn module_components(
    artifact: ModuleArtifact,
    start: &SessionStart,
    recording: &Recording,
) -> Result<ReplayComponents<ModuleStrategy>, SessionError> {
    let (config, queue) = config_from_session(&start.sim_model, &start.sim)?;
    validate_ranges(recording, None, config)?;
    let built = artifact.build(
        Some(&start.strategy_name),
        start.strategy_tag,
        start.instrument,
        &start.strategy,
    )?;
    Ok(replay_components(start, built, config, queue)?)
}

fn replay_components<S: Strategy>(
    start: &SessionStart,
    built: BuiltStrategy<S>,
    config: SimConfig,
    queue: Option<QueueSettings>,
) -> Result<ReplayComponents<S>, String> {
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

fn run<S: Strategy>(
    command: Options<'_>,
    built: BuiltStrategy<S>,
    name: &str,
    half_spread: Option<Px>,
    strategy: SessionStrategy<'_>,
) -> Result<(), Box<dyn std::error::Error>> {
    let mut summary = command.summary(name, &built.parameters);
    let start = Instant::now();
    if let Some(path) = &command.session_out {
        output::require_unused(path)?;
    }
    let account = command.account_out.as_ref();
    if let Some(output) = account {
        output::require_unused(&output.path)?;
    }
    let (book, rules) = match &command.rules_file {
        Some(path) => {
            let text = fs::read_to_string(path);
            let selected = select_rules(path, text, command.network, command.coin)?;
            summary.append_rules(&selected.versions);
            (Some(selected.book), selected.versions)
        }
        None => {
            eprintln!("hl-backtest: no grid check applied");
            (None, Vec::new())
        }
    };
    let recording = match &command.decoded {
        Some(directory) => {
            read_recordings_decoded(&command.files, command.network, command.coin, directory)?
        }
        None => read_recordings(&command.files, command.network, command.coin)?,
    };
    let read_decode_ms = start.elapsed().as_millis();
    if recording.stats.bbo == 0 {
        return Err(format!("no bbo event for coin {}", command.coin).into());
    }
    validate_ranges(&recording, half_spread, command.sim)?;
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
            strategy_name: name.into(),
            strategy_tag: STRATEGY_TAG,
            strategy: built.parameters,
            sim_model: sim.model_name().into(),
            sim: sim.parameters(),
            rules,
        };
        let session = Session::with_strategy(&start, strategy);
        let manifest = output::manifest(&recording, path)?;
        let (session, trace, pnl) = replay_into_session(
            &recording, &start, session, manifest, &mut host, &mut sim, account,
        )?;
        (trace, pnl, Some((path, session)))
    } else {
        let trace = replay(&mut host, &mut sim, &recording.events, stop).map_err(
            |error| -> Box<dyn std::error::Error> {
                if matches!(error, hl_run::ReplayError::Strategy(_)) {
                    return Box::new(error);
                }
                error.for_pair(command.network, command.coin).into()
            },
        )?;
        let pnl = pnl::summarize(command.instrument, &recording, &trace, account)?;
        (trace, pnl, None)
    };
    let replay_ms = start.elapsed().as_millis();

    summary::add_results(
        &mut summary,
        &recording,
        &trace,
        host.orders().len(),
        command.sim.report_latency,
    )?;
    summary.append_object("pnl", pnl::json(&pnl));
    if let Some((path, session)) = session {
        output::write_session(path, &session)?;
    }
    output::publish(
        command.session_out.as_deref(),
        account.map(|out| out.path.as_path()),
        summary,
    )?;
    let mut timing = format!("read_decode_ms={read_decode_ms} replay_ms={replay_ms}");
    if command.module.is_some() {
        timing.push_str(&format!(" callbacks={}", trace.callbacks));
    }
    if command.decoded.is_some() {
        timing.push_str(&format!(
            " decoded_files={}/{}",
            recording.decoded_files,
            recording.files.len()
        ));
    }
    eprintln!("{timing}");
    Ok(())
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

/// Runs a backtest, checks or analyzes a session, or exports a market.
/// Pass arguments after the executable name.
pub fn run_cli(args: &[OsString]) -> ExitCode {
    let command = args.first().and_then(|arg| arg.to_str());
    let invalid = |error: String| {
        eprintln!("hl-backtest: {error}");
        usage(command);
        ExitCode::from(2)
    };
    if command == Some("decode") {
        return match parse_decode(&args[1..]) {
            Ok(options) => run_result(decoded::decode(
                &options.files,
                options.network,
                &options.coins,
                options.out,
                options.jobs,
            )),
            Err(error) => invalid(error),
        };
    }
    if command == Some("market") {
        return match parse_market(&args[1..]) {
            Ok(options) => run_result(market::export(options)),
            Err(error) => invalid(error),
        };
    }
    if command == Some("analyze") {
        return match analyze::parse(&args[1..]) {
            Ok(options) => run_result(options.run()),
            Err(error) => invalid(error),
        };
    }
    if let Some((path, module)) = check_paths(args) {
        if let Some(module) = module {
            return module_thread(|| {
                check_result(crate::session::check_module_session(
                    path,
                    &build_identity(),
                    module,
                    module_components,
                ))
            });
        }
        return check_result(check_session(
            path,
            &build_identity(),
            fixed_spread_components,
        ));
    }
    let command = match parse(args) {
        Ok(command) => command,
        Err(error) => return invalid(error),
    };
    if command.module.is_some() {
        return module_thread(move || run_module(command));
    }
    let built = match command.build_fixed_spread() {
        Ok(built) => built,
        Err(error) => return invalid(error),
    };
    let half_spread = built.strategy.half_spread();
    run_result(run(
        command,
        built,
        FixedSpreadFactory::NAME,
        Some(half_spread),
        SessionStrategy::BuiltIn,
    ))
}

// Recognize only the check forms here. Mixed run/check settings go through
// the ordinary parser, which rejects --check-session as a run setting.
fn check_paths(args: &[OsString]) -> Option<(&Path, Option<&Path>)> {
    let (run, flags) = args.split_first()?;
    let (session, module) = match flags {
        [check, path] if check == "--check-session" => (path, None),
        [check, path, select, module]
            if check == "--check-session" && select == "--strategy-module" =>
        {
            (path, Some(module))
        }
        [select, module, check, path]
            if check == "--check-session" && select == "--strategy-module" =>
        {
            (path, Some(module))
        }
        _ => return None,
    };
    let valid_path =
        |path: &OsString| !path.is_empty() && !path.as_encoded_bytes().starts_with(b"--");
    if run != "run" || !valid_path(session) || module.is_some_and(|path| !valid_path(path)) {
        return None;
    }
    Some((Path::new(session), module.map(Path::new)))
}

fn check_result(result: Result<CheckSummary, SessionError>) -> ExitCode {
    match result {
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
        Err(error) if error.is_strategy_failure() => {
            eprintln!("{error}");
            ExitCode::from(3)
        }
        Err(error) => {
            eprintln!("hl-backtest: {error}");
            ExitCode::FAILURE
        }
    }
}

fn module_thread(f: impl FnOnce() -> ExitCode + Send) -> ExitCode {
    std::thread::scope(|scope| {
        match std::thread::Builder::new()
            .name("strategy-replay".into())
            .stack_size(8 * 1024 * 1024)
            .spawn_scoped(scope, f)
        {
            Ok(thread) => thread
                .join()
                .unwrap_or_else(|panic| std::panic::resume_unwind(panic)),
            Err(error) => {
                eprintln!("hl-backtest: {error}");
                ExitCode::FAILURE
            }
        }
    })
}

fn run_module(command: Options<'_>) -> ExitCode {
    let module = command.module.as_deref().expect("module run");
    let built = match ModuleStrategy::load(
        module,
        command.name,
        STRATEGY_TAG,
        command.instrument,
        &command.parameters,
    ) {
        Ok(built) => built,
        Err(error) => {
            eprintln!("{error}");
            return ExitCode::from(error.exit_code());
        }
    };
    let name = built.strategy.name().to_owned();
    let identity = built.strategy.identity().clone();
    run_result(run(
        command,
        built,
        &name,
        None,
        SessionStrategy::Module(&identity),
    ))
}

fn run_result(result: Result<(), Box<dyn std::error::Error>>) -> ExitCode {
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error)
            if matches!(
                error.downcast_ref::<hl_run::ReplayError>(),
                Some(hl_run::ReplayError::Strategy(_))
            ) || error
                .downcast_ref::<SessionError>()
                .is_some_and(SessionError::is_strategy_failure) =>
        {
            eprintln!("{error}");
            ExitCode::from(3)
        }
        Err(error) => {
            eprintln!("hl-backtest: {error}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Parsed<'a> {
        options: Options<'a>,
        summary: JsonObject,
        built: BuiltStrategy<FixedSpreadQuoter>,
    }

    fn parse_fixed(args: &[OsString]) -> Result<Parsed<'_>, String> {
        let command = parse(args)?;
        let built = command.build_fixed_spread()?;
        let summary = command.summary("fixed_spread", &built.parameters);
        Ok(Parsed {
            options: command,
            summary,
            built,
        })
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
        Ok(parse_fixed(&args)?.options.sim.maker_fee.as_e8())
    }

    fn args() -> Vec<OsString> {
        "run --coin BTC --half-spread 2.00 --qty 0.020 --order-latency-ms 400 --report-latency-ms 250 --maker-fee-bps -0.1"
            .split_whitespace().map(OsString::from).collect()
    }

    #[test]
    fn decode_requires_positive_jobs_and_accepts_literal_paths() {
        let args = ["--coin", "SYNTH", "--out", "decoded", "--", "--raw"].map(OsString::from);
        let options = parse_decode(&args).unwrap();
        assert_eq!(options.network, Network::Mainnet);
        assert_eq!(options.jobs, 1);
        assert_eq!(options.files, [PathBuf::from("--raw")]);
        for flags in [
            ["--jobs", "0"],
            ["--jobs", "-1"],
            ["--out", "duplicate"],
            ["--network", "unknown"],
            ["--decoded", "wrong"],
        ] {
            let mut invalid = flags.map(OsString::from).to_vec();
            invalid.extend_from_slice(&args);
            assert!(parse_decode(&invalid).is_err());
        }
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
        assert_eq!(command.options.network, Network::Testnet);
        assert_eq!(command.options.files, [PathBuf::from("--one.zst")]);
        assert_eq!(
            command.options.sim.min_order_notional,
            "20".parse().unwrap()
        );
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
                format!("unknown strategy_name {name:?}, built-in strategy is \"fixed_spread\"")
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
        assert_eq!(
            parse_fixed(&input).unwrap().options.files,
            [PathBuf::from(flag)]
        );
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
