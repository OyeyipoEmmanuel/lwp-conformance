//! Runs a data-only corpus of error cases against a Zcash light wallet server.
use serde::{Deserialize, Serialize};
use std::time::Duration;
use tonic::{
    transport::{Channel, ClientTlsConfig},
    Code, Status, Streaming,
};

pub mod rpc {
    tonic::include_proto!("cash.z.wallet.sdk.rpc");
}
use rpc::compact_tx_streamer_client::CompactTxStreamerClient;

pub const CORPUS: &str = include_str!("../corpus/cases.json");
/// Stop reading a stream after this many items, so a server that wrongly
/// answers a bad request cannot make us download without limit.
const MAX_ITEMS: usize = 20;

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Corpus {
    pub corpus_version: String,
    pub protocol: Source,
    pub reference: Source,
    pub wallet_rules: Vec<WalletRule>,
    pub cases: Vec<Case>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Source {
    pub repo: String,
    pub commit: String,
    pub file: Option<String>,
}

/// How a real wallet decides what an error means.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WalletRule {
    pub id: String,
    pub client: String,
    pub source: String,
    pub reads: String,
    #[serde(default)]
    pub message_contains_any: Vec<String>,
    /// The wallet needs at least `expect.min_items` stream items.
    #[serde(default)]
    pub needs_min_items: bool,
    pub if_not_met: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Case {
    pub id: String,
    pub title: String,
    pub request: Request,
    pub expect: Expect,
    #[serde(default)]
    pub wallet_rules: Vec<String>,
    /// True for SendTransaction cases, which only run when asked for.
    #[serde(default)]
    pub writes: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Expect {
    pub code: String,
    /// Exact number of stream items expected before the status.
    pub items: Option<usize>,
    /// Fewest stream items expected before the status, for cases where the
    /// chain can grow while we ask.
    pub min_items: Option<usize>,
    /// SendTransaction must answer with a non-zero `errorCode`.
    #[serde(default)]
    pub send_refused: bool,
}

/// A block height, fixed or relative to the server's own tip.
#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(untagged)]
pub enum Height {
    At(u64),
    Relative { tip: i64 },
}

impl Height {
    fn resolve(self, tip: u64) -> u64 {
        match self {
            Height::At(h) => h,
            Height::Relative { tip: d } => tip.saturating_add_signed(d),
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "method", deny_unknown_fields)]
pub enum Request {
    GetTransaction {
        hash: Option<String>,
    },
    GetBlock {
        height: Option<Height>,
    },
    GetBlockRange {
        start: Option<Height>,
        end: Option<Height>,
    },
    GetTreeState {
        height: Option<Height>,
        hash: Option<String>,
    },
    GetTaddressTransactions {
        address: String,
        start: Option<Height>,
        end: Option<Height>,
    },
    GetMempoolTx {
        exclude: Vec<String>,
    },
    SendTransaction {
        data: String,
    },
}

/// What the server actually answered.
#[derive(Debug, Clone, Serialize)]
pub struct Observed {
    pub code: String,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub items: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub send_error: Option<(i32, String)>,
    /// Height named by a successful block or tree state reply.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub height: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Verdict {
    /// Same behaviour as the reference, and no known wallet is affected.
    Match,
    /// The answer differs from the reference.
    Differs,
    /// The answer matches, but a known wallet would misread it.
    BreaksWallet,
    /// The server was too busy or slow to judge.
    Inconclusive,
    Skipped,
}

#[derive(Debug, Clone, Serialize)]
pub struct CaseResult {
    pub id: String,
    pub verdict: Verdict,
    pub reasons: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub observed: Option<Observed>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Report {
    pub server: String,
    pub vendor: String,
    pub version: String,
    pub chain: String,
    pub tip: u64,
    pub results: Vec<CaseResult>,
}

pub fn load_corpus(json: &str) -> Result<Corpus, String> {
    let c: Corpus = serde_json::from_str(json).map_err(|e| e.to_string())?;
    let mut seen = std::collections::HashSet::new();
    for case in &c.cases {
        if !seen.insert(&case.id) {
            return Err(format!("duplicate case id {}", case.id));
        }
        if code_from_name(&case.expect.code).is_none() {
            return Err(format!("{}: unknown code {}", case.id, case.expect.code));
        }
        if let Some(r) = case
            .wallet_rules
            .iter()
            .find(|r| !c.wallet_rules.iter().any(|w| &w.id == *r))
        {
            return Err(format!("{}: unknown wallet rule {r}", case.id));
        }
        if case.expect.min_items.is_some_and(|n| n > MAX_ITEMS) {
            return Err(format!("{}: min_items is above {MAX_ITEMS}", case.id));
        }
        if matches!(case.request, Request::SendTransaction { .. }) != case.writes {
            return Err(format!(
                "{}: `writes` must be set exactly for SendTransaction",
                case.id
            ));
        }
    }
    Ok(c)
}

fn code_from_name(name: &str) -> Option<Code> {
    (0..=16)
        .map(Code::from_i32)
        .find(|c| format!("{c:?}") == name)
}

/// Compare an answer with the corpus. Pure, so it can be tested without a server.
pub fn judge(case: &Case, rules: &[WalletRule], got: &Observed) -> (Verdict, Vec<String>) {
    if got.code != case.expect.code
        && [
            "Unavailable",
            "DeadlineExceeded",
            "ResourceExhausted",
            "Cancelled",
        ]
        .contains(&got.code.as_str())
    {
        return (
            Verdict::Inconclusive,
            vec![format!("server returned {}", got.code)],
        );
    }
    let mut diffs = Vec::new();
    if got.code != case.expect.code {
        diffs.push(format!("code {}, reference {}", got.code, case.expect.code));
    }
    if let (Some(h), true) = (got.height, got.code != case.expect.code) {
        diffs.push(format!("answered with block {h}"));
    }
    if let (Some(want), Some(n)) = (case.expect.items, got.items) {
        if n != want {
            diffs.push(format!("{n} stream items, reference {want}"));
        }
    }
    let too_few = matches!((case.expect.min_items, got.items), (Some(want), Some(n)) if n < want);
    if let (true, Some(want), Some(n)) = (too_few, case.expect.min_items, got.items) {
        diffs.push(format!("{n} stream items, reference at least {want}"));
    }
    if case.expect.send_refused && !matches!(got.send_error, Some((c, _)) if c != 0) {
        diffs.push("refusal was not reported in SendResponse.errorCode".into());
    }
    // A successful reply has no error text for a wallet to misread.
    let broken: Vec<String> = rules
        .iter()
        .filter(|r| got.code != "Ok" && case.wallet_rules.contains(&r.id))
        .filter(|r| {
            let texts = &r.message_contains_any;
            let unreadable =
                !texts.is_empty() && !texts.iter().any(|m| got.message.contains(m.as_str()));
            unreadable || (r.needs_min_items && too_few)
        })
        .map(|r| format!("{}: {}", r.client, r.if_not_met))
        .collect();
    let verdict = match (diffs.is_empty(), broken.is_empty()) {
        (_, false) => Verdict::BreaksWallet,
        (false, true) => Verdict::Differs,
        (true, true) => Verdict::Match,
    };
    diffs.extend(broken);
    (verdict, diffs)
}

fn bytes(h: &Option<String>) -> Result<Vec<u8>, Status> {
    hex::decode(h.as_deref().unwrap_or(""))
        .map_err(|e| Status::internal(format!("bad corpus hex: {e}")))
}

fn block_id(h: Option<Height>, tip: u64) -> Option<rpc::BlockId> {
    h.map(|h| rpc::BlockId {
        height: h.resolve(tip),
        hash: vec![],
    })
}

async fn drain<T>(r: Result<tonic::Response<Streaming<T>>, Status>) -> (usize, Result<(), Status>) {
    let mut stream = match r {
        Ok(r) => r.into_inner(),
        Err(e) => return (0, Err(e)),
    };
    let mut n = 0;
    while n < MAX_ITEMS {
        match stream.message().await {
            Ok(Some(_)) => n += 1,
            Ok(None) => break,
            Err(e) => return (n, Err(e)),
        }
    }
    (n, Ok(()))
}

async fn call(
    c: &mut CompactTxStreamerClient<Channel>,
    req: &Request,
    tip: u64,
) -> Result<Observed, Status> {
    let (mut items, mut send_error, mut height_seen) = (None, None, None);
    let mut streamed = |(n, r): (usize, Result<(), Status>)| {
        items = Some(n);
        r
    };
    let r: Result<(), Status> = match req {
        Request::GetTransaction { hash } => {
            let f = rpc::TxFilter {
                block: None,
                index: 0,
                hash: bytes(hash)?,
            };
            c.get_transaction(f).await.map(drop)
        }
        Request::GetBlock { height } => c
            .get_block(block_id(*height, tip).unwrap_or_default())
            .await
            .map(|r| height_seen = Some(r.into_inner().height)),
        Request::GetBlockRange { start, end } => {
            let r = rpc::BlockRange {
                start: block_id(*start, tip),
                end: block_id(*end, tip),
                pool_types: vec![],
            };
            streamed(drain(c.get_block_range(r).await).await)
        }
        Request::GetTreeState { height, hash } => {
            let height = height.map_or(0, |h| h.resolve(tip));
            let id = rpc::BlockId {
                height,
                hash: bytes(hash)?,
            };
            c.get_tree_state(id)
                .await
                .map(|r| height_seen = Some(r.into_inner().height))
        }
        Request::GetTaddressTransactions {
            address,
            start,
            end,
        } => {
            let range = (start.is_some() || end.is_some()).then(|| rpc::BlockRange {
                start: block_id(*start, tip),
                end: block_id(*end, tip),
                pool_types: vec![],
            });
            let f = rpc::TransparentAddressBlockFilter {
                address: address.clone(),
                range,
            };
            streamed(drain(c.get_taddress_transactions(f).await).await)
        }
        Request::GetMempoolTx { exclude } => {
            let ex = exclude
                .iter()
                .map(|h| bytes(&Some(h.clone())))
                .collect::<Result<_, _>>()?;
            let r = rpc::GetMempoolTxRequest {
                exclude_txid_suffixes: ex,
                ..Default::default()
            };
            streamed(drain(c.get_mempool_tx(r).await).await)
        }
        Request::SendTransaction { data } => {
            let tx = rpc::RawTransaction {
                data: bytes(&Some(data.clone()))?,
                height: 0,
            };
            c.send_transaction(tx).await.map(|r| {
                let r = r.into_inner();
                send_error = Some((r.error_code, r.error_message));
            })
        }
    };
    let (code, message) = match r {
        Ok(()) => (Code::Ok, String::new()),
        Err(s) => (s.code(), s.message().to_string()),
    };
    Ok(Observed {
        code: format!("{code:?}"),
        message,
        items,
        send_error,
        height: height_seen,
    })
}

pub async fn run(
    corpus: &Corpus,
    server: &str,
    plaintext: bool,
    allow_send: bool,
    timeout: Duration,
) -> Result<Report, String> {
    let scheme = if plaintext { "http" } else { "https" };
    let mut ep = Channel::from_shared(format!("{scheme}://{server}"))
        .map_err(|e| e.to_string())?
        .connect_timeout(timeout);
    if !plaintext {
        ep = ep
            .tls_config(ClientTlsConfig::new().with_webpki_roots())
            .map_err(|e| e.to_string())?;
    }
    let channel = ep
        .connect()
        .await
        .map_err(|e| format!("cannot connect: {e:?}"))?;
    let mut c = CompactTxStreamerClient::new(channel);
    let late = |_| "timed out".to_string();
    let info = tokio::time::timeout(timeout, c.get_lightd_info(rpc::Empty {}))
        .await
        .map_err(late)?;
    let info = info
        .map_err(|e| format!("GetLightdInfo: {e}"))?
        .into_inner();
    let tip = tokio::time::timeout(timeout, c.get_latest_block(rpc::ChainSpec {}))
        .await
        .map_err(late)?;
    let tip = tip
        .map_err(|e| format!("GetLatestBlock: {e}"))?
        .into_inner()
        .height;

    let mut results = Vec::new();
    for case in &corpus.cases {
        if case.writes && !allow_send {
            let reasons = vec!["needs --allow-send".into()];
            results.push(CaseResult {
                id: case.id.clone(),
                verdict: Verdict::Skipped,
                reasons,
                observed: None,
            });
            continue;
        }
        let got = match tokio::time::timeout(timeout, call(&mut c, &case.request, tip)).await {
            Ok(r) => r.map_err(|e| e.to_string())?,
            Err(_) => Observed {
                code: "DeadlineExceeded".into(),
                message: "client timeout".into(),
                items: None,
                send_error: None,
                height: None,
            },
        };
        let (verdict, reasons) = judge(case, &corpus.wallet_rules, &got);
        results.push(CaseResult {
            id: case.id.clone(),
            verdict,
            reasons,
            observed: Some(got),
        });
        tokio::time::sleep(Duration::from_millis(if plaintext { 0 } else { 200 })).await;
        // be gentle with public servers
    }
    Ok(Report {
        server: server.into(),
        vendor: info.vendor,
        version: info.version,
        chain: info.chain_name,
        tip,
        results,
    })
}
