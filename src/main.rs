use clap::Parser;
use lwp_conformance::{load_corpus, run, Verdict, CORPUS};
use std::{process::ExitCode, time::Duration};

/// Check how a Zcash light wallet server answers bad or unusual requests.
#[derive(Parser)]
#[command(version)]
struct Args {
    /// Servers to check, as host:port
    #[arg(required = true)]
    servers: Vec<String>,
    /// Connect without TLS (local servers)
    #[arg(long)]
    plaintext: bool,
    /// Also run the SendTransaction cases. Use only on a server you run.
    #[arg(long)]
    allow_send: bool,
    /// Print results as JSON
    #[arg(long)]
    json: bool,
    /// Seconds to wait for each call
    #[arg(long, default_value_t = 15)]
    timeout: u64,
}

#[tokio::main]
async fn main() -> ExitCode {
    let args = Args::parse();
    let corpus = load_corpus(CORPUS).expect("built-in corpus is valid");
    let (mut problems, mut errors, mut reports) = (false, false, Vec::new());
    for server in &args.servers {
        let r = match run(
            &corpus,
            server,
            args.plaintext,
            args.allow_send,
            Duration::from_secs(args.timeout),
        )
        .await
        {
            Ok(r) => r,
            Err(e) => {
                eprintln!("{server}: {e}");
                errors = true;
                continue;
            }
        };
        problems |= r
            .results
            .iter()
            .any(|x| matches!(x.verdict, Verdict::Differs | Verdict::BreaksWallet));
        errors |= r.results.iter().any(|x| x.verdict == Verdict::Inconclusive);
        if !args.json {
            println!(
                "\n{} ({} {}, {} chain, tip {})",
                r.server, r.vendor, r.version, r.chain, r.tip
            );
            for x in &r.results {
                println!(
                    "  {:<14}{:<22}{}",
                    format!("{:?}", x.verdict),
                    x.id,
                    x.reasons.join("; ")
                );
            }
        }
        reports.push(r);
    }
    if args.json {
        println!(
            "{}",
            serde_json::to_string_pretty(&reports).expect("reports serialize")
        );
    }
    // 1: a server behaved differently. 2: some checks could not be completed.
    ExitCode::from(if problems {
        1
    } else if errors {
        2
    } else {
        0
    })
}
