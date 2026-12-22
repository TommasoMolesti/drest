use std::ops::Range;
use std::process::ExitCode;

use drest_sim::{Config, MAX_SEED, Protocol, Report, simulate};

const USAGE: &str = "\
Usage: drest-sim --seed <n> [--trace <file>] [options]
       drest-sim --seeds <from>..<to> [options]

Runs a replication protocol in the deterministic simulator. The same seed
always gives the same run.

  --seed <n>           run one seed and print what happened
  --trace <file>       with --seed, write the trace to <file> (JSON Lines)
  --seeds <a>..<b>     run seeds a to b - 1 and print those with a violation
  --protocol <name>    raft (the default) or naive, which is wrong on
                       purpose
  --nodes <n>          number of nodes (default 3)
  --duration <ms>      simulated milliseconds per run (default 10000)
  --membership         add nodes to the cluster and remove them during
                       the run (raft, 3 to 5 nodes)
  --no-faults          no crashes, partitions or lost messages

Exit status: 0 if no run found a violation, 1 if one did, 2 on bad usage.";

struct Options {
    seeds: Range<u64>,
    single: bool,
    trace: Option<String>,
    protocol: Protocol,
    nodes: u64,
    duration: Option<u64>,
    faults: bool,
    membership: bool,
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "--help" || a == "-h") {
        println!("{USAGE}");
        return ExitCode::SUCCESS;
    }
    let options = match parse(&args) {
        Ok(options) => options,
        Err(problem) => {
            eprintln!("drest-sim: {problem}\n\n{USAGE}");
            return ExitCode::from(2);
        }
    };

    let mut found = 0u64;
    for seed in options.seeds.clone() {
        let mut config = Config::new(seed);
        config.protocol = options.protocol;
        config.nodes = options.nodes;
        if let Some(duration) = options.duration {
            config.duration = duration;
        }
        if !options.faults {
            config = config.without_faults();
        }
        if options.membership {
            config = config.with_membership_changes();
        }
        config.trace = options.trace.is_some();
        if let Err(problem) = config.validate() {
            eprintln!("drest-sim: {problem}");
            return ExitCode::from(2);
        }

        let report = simulate(&config);
        if !report.violations.is_empty() {
            found += 1;
        }
        if options.single {
            print_report(&report);
        } else if let Some(first) = report.violations.first() {
            println!("seed {seed}: {} at {} ms", first.description, first.time);
        }
        if let (Some(path), Some(trace)) = (&options.trace, &report.trace)
            && let Err(error) = std::fs::write(path, trace)
        {
            eprintln!("drest-sim: cannot write {path}: {error}");
            return ExitCode::FAILURE;
        }
    }

    if !options.single {
        let total = options.seeds.end - options.seeds.start;
        println!("{found} of {total} seeds found a violation");
    }
    if found > 0 {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}

fn print_report(report: &Report) {
    let stats = &report.stats;
    println!(
        "seed {}: {} requests, {} operations answered, {} messages sent, {} lost",
        report.seed,
        stats.requests,
        stats.operations_completed,
        stats.messages_sent,
        stats.messages_dropped,
    );
    if stats.voters_added + stats.voters_removed > 0 {
        println!(
            "{} voters added, {} removed",
            stats.voters_added, stats.voters_removed
        );
    }
    if report.violations.is_empty() {
        println!("no violation");
    }
    for violation in &report.violations {
        println!(
            "violation at {} ms: {}",
            violation.time, violation.description
        );
    }
}

fn parse(args: &[String]) -> Result<Options, String> {
    let mut seed = None;
    let mut seeds = None;
    let mut options = Options {
        seeds: 0..0,
        single: false,
        trace: None,
        protocol: Protocol::Raft,
        nodes: 3,
        duration: None,
        faults: true,
        membership: false,
    };
    let mut args = args.iter();
    while let Some(flag) = args.next() {
        let mut value = || args.next().ok_or_else(|| format!("{flag} needs a value"));
        match flag.as_str() {
            "--seed" => seed = Some(number(value()?)?),
            "--seeds" => seeds = Some(range(value()?)?),
            "--trace" => options.trace = Some(value()?.clone()),
            "--protocol" => {
                let name = value()?;
                options.protocol =
                    Protocol::from_name(name).ok_or_else(|| format!("unknown protocol {name}"))?;
            }
            "--nodes" => options.nodes = number(value()?)?,
            "--duration" => options.duration = Some(number(value()?)?),
            "--membership" => options.membership = true,
            "--no-faults" => options.faults = false,
            other => return Err(format!("unknown argument {other}")),
        }
    }
    match (seed, seeds) {
        (Some(seed), None) => {
            if seed > MAX_SEED {
                return Err(format!("seeds go up to {MAX_SEED}"));
            }
            options.seeds = seed..seed + 1;
            options.single = true;
        }
        (None, Some(seeds)) if options.trace.is_none() => options.seeds = seeds,
        (None, Some(_)) => return Err("--trace works with --seed only".into()),
        _ => return Err("give either --seed or --seeds".into()),
    }
    if options.seeds.end > MAX_SEED + 1 {
        return Err(format!("seeds go up to {MAX_SEED}"));
    }
    Ok(options)
}

fn number(text: &str) -> Result<u64, String> {
    text.parse()
        .map_err(|_| format!("{text} is not a whole number"))
}

fn range(text: &str) -> Result<Range<u64>, String> {
    let (from, to) = text
        .split_once("..")
        .ok_or_else(|| format!("{text} is not a range like 0..1000"))?;
    let (from, to) = (number(from)?, number(to)?);
    if from >= to {
        return Err(format!("the range {text} is empty"));
    }
    Ok(from..to)
}
