//! Runs the real client against an in-process server with switchable faults.
use lwp_conformance::{
    judge, load_corpus, rpc,
    rpc::compact_tx_streamer_server::{CompactTxStreamer, CompactTxStreamerServer},
    run, Observed, Report, Verdict, WalletRule, CORPUS,
};
use std::{collections::HashSet, sync::Mutex, time::Duration};
use tonic::{codegen::BoxStream, Request, Response, Status};

#[derive(Clone, Copy, PartialEq)]
enum Fault {
    None,
    LowercaseText,
    WrongCode,
    SendAsStatus,
    Busy,
    RefuseRangeAcrossTip,
    WrongSendCode,
    DuplicateWording,
    IgnoresTrailingByte,
    OtherReason,
    SendAsInternal,
    TestNetwork,
}

struct Server(Fault, Mutex<HashSet<Vec<u8>>>);
const SPENDABLE: [u8; 32] = [7; 32];
/// Not a real branch ID, so cases that hard-code one are caught.
const BRANCH: u32 = 0x1234_5678;

/// Refuse a transaction for the first problem a real node would find.
fn refuse(data: &[u8], ignore_trailing: bool) -> (i32, &'static str) {
    const LEN: usize = 100;
    let word = |at: usize| u32::from_le_bytes(data[at..at + 4].try_into().unwrap());
    if data.len() < 20 {
        (-22, "io error: failed to fill whole buffer")
    } else if word(0) == 0x8000_0004 {
        (
            -25,
            "transaction version 4 not supported by the network upgrade Nu8",
        )
    } else if data.len() < LEN {
        (-22, "io error: failed to fill whole buffer")
    } else if data.len() > LEN && !ignore_trailing {
        (-22, "parse error: trailing bytes after transaction")
    } else if word(8) != BRANCH {
        (-25, "transaction uses an incorrect consensus branch id")
    } else if word(16) != 0 && u64::from(word(16)) <= TIP {
        (
            -25,
            "transaction must not be mined at a block Height(5001) greater than its expiry Height(1)",
        )
    } else {
        (-25, "could not find transparent input UTXO")
    }
}
const TIP: u64 = 5000;
type R<T> = Result<Response<T>, Status>;

#[tonic::async_trait]
impl CompactTxStreamer for Server {
    async fn get_lightd_info(&self, _: Request<rpc::Empty>) -> R<rpc::LightdInfo> {
        Ok(Response::new(rpc::LightdInfo {
            vendor: "fake".into(),
            chain_name: if self.0 == Fault::TestNetwork {
                "test"
            } else {
                "main"
            }
            .into(),
            consensus_branch_id: format!("{BRANCH:08x}"),
            ..Default::default()
        }))
    }
    async fn get_latest_block(&self, _: Request<rpc::ChainSpec>) -> R<rpc::BlockId> {
        Ok(Response::new(rpc::BlockId {
            height: TIP,
            hash: vec![1; 32],
        }))
    }
    async fn get_transaction(&self, r: Request<rpc::TxFilter>) -> R<rpc::RawTransaction> {
        if r.get_ref().hash.len() != 32 {
            return Err(Status::invalid_argument("bad id"));
        }
        Err(match self.0 {
            Fault::LowercaseText => Status::not_found("transaction not found"),
            Fault::WrongCode => Status::internal("Transaction not found"),
            Fault::Busy => Status::unavailable("try later"),
            _ => Status::not_found("-5: Transaction not found"),
        })
    }
    async fn get_block(&self, r: Request<rpc::BlockId>) -> R<rpc::CompactBlock> {
        match r.get_ref().height {
            0 => Err(Status::invalid_argument("no id")),
            h if h > TIP => Err(Status::out_of_range("above tip")),
            h => Ok(Response::new(rpc::CompactBlock {
                height: h,
                ..Default::default()
            })),
        }
    }
    async fn get_block_range(
        &self,
        r: Request<rpc::BlockRange>,
    ) -> R<BoxStream<rpc::CompactBlock>> {
        let r = r.into_inner();
        let (Some(start), Some(end)) = (r.start, r.end) else {
            return Err(Status::invalid_argument("no end"));
        };
        if start.height > TIP || self.0 == Fault::RefuseRangeAcrossTip {
            return Err(Status::out_of_range("above tip"));
        }
        let blocks = (start.height..=end.height).map(|h| {
            if h > TIP {
                return Err(Status::out_of_range("above tip"));
            }
            Ok(rpc::CompactBlock {
                height: h,
                ..Default::default()
            })
        });
        Ok(Response::new(Box::pin(tokio_stream::iter(
            blocks.collect::<Vec<_>>(),
        ))))
    }
    async fn get_tree_state(&self, _: Request<rpc::BlockId>) -> R<rpc::TreeState> {
        Err(Status::invalid_argument("bad block"))
    }
    async fn get_taddress_transactions(
        &self,
        r: Request<rpc::TransparentAddressBlockFilter>,
    ) -> R<BoxStream<rpc::RawTransaction>> {
        let r = r.into_inner();
        let ours = if self.0 == Fault::TestNetwork {
            "t2"
        } else {
            "t1"
        };
        if r.range.is_none() && !r.address.starts_with(ours) {
            // Not the answer this case is about, so make it visible.
            return Err(Status::internal("address is for another network"));
        }
        Err(Status::invalid_argument("bad request"))
    }
    async fn get_mempool_tx(
        &self,
        _: Request<rpc::GetMempoolTxRequest>,
    ) -> R<BoxStream<rpc::CompactTx>> {
        Err(Status::invalid_argument("too long"))
    }
    async fn get_address_utxos(
        &self,
        _: Request<rpc::GetAddressUtxosArg>,
    ) -> R<rpc::GetAddressUtxosReplyList> {
        Ok(Response::new(rpc::GetAddressUtxosReplyList {
            address_utxos: vec![rpc::GetAddressUtxosReply {
                txid: SPENDABLE.to_vec(),
                script: vec![0x51],
                value_zat: 50_000,
                height: 10,
                ..Default::default()
            }],
        }))
    }
    async fn send_transaction(&self, r: Request<rpc::RawTransaction>) -> R<rpc::SendResponse> {
        if r.get_ref().data.is_empty() || self.0 == Fault::SendAsStatus {
            return Err(Status::invalid_argument("bad transaction data"));
        }
        let data = r.into_inner().data;
        let (code, message) = if data.windows(32).any(|w| w == SPENDABLE) {
            match (self.1.lock().unwrap().insert(data), self.0) {
                (true, _) => (0, "txid"),
                (false, Fault::DuplicateWording) => (-1, "duplicate"),
                (false, _) => (-1, "transaction already in mempool"),
            }
        } else {
            let (code, text) = refuse(&data, self.0 == Fault::IgnoresTrailingByte);
            match self.0 {
                Fault::WrongSendCode => (-1, text),
                Fault::OtherReason => (code, "mempool is full"),
                Fault::SendAsInternal => {
                    return Err(Status::internal(format!("RPC error: {text}")))
                }
                _ => (code, text),
            }
        };
        Ok(Response::new(rpc::SendResponse {
            error_code: code,
            error_message: message.into(),
        }))
    }
}

async fn check(fault: Fault, allow_send: bool) -> Report {
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap().to_string();
    let incoming = tokio_stream::wrappers::TcpListenerStream::new(l);
    tokio::spawn(
        tonic::transport::Server::builder()
            .add_service(CompactTxStreamerServer::new(Server(
                fault,
                Mutex::default(),
            )))
            .serve_with_incoming(incoming),
    );
    run(
        &load_corpus(CORPUS).unwrap(),
        &addr,
        true,
        allow_send,
        Duration::from_secs(5),
    )
    .await
    .unwrap()
}

fn not_matching(r: &Report) -> Vec<(&str, Verdict)> {
    r.results
        .iter()
        .filter(|x| x.verdict != Verdict::Match)
        .map(|x| (x.id.as_str(), x.verdict))
        .collect()
}

#[tokio::test]
async fn reference_behaviour_matches_every_case() {
    assert_eq!(not_matching(&check(Fault::None, true).await), vec![]);
}

#[tokio::test]
async fn test_networks_get_a_valid_address() {
    let r = check(Fault::TestNetwork, true).await;
    assert_eq!(not_matching(&r), vec![]);
}

#[tokio::test]
async fn send_cases_are_skipped_by_default() {
    let r = check(Fault::None, false).await;
    assert_eq!(
        not_matching(&r),
        vec![
            ("send.empty", Verdict::Skipped),
            ("send.garbage", Verdict::Skipped),
            ("send.old-version", Verdict::Skipped),
            ("send.wrong-branch", Verdict::Skipped),
            ("send.expired", Verdict::Skipped),
            ("send.truncated", Verdict::Skipped),
            ("send.trailing-byte", Verdict::Skipped),
            ("send.twice", Verdict::Skipped)
        ]
    );
}

#[tokio::test]
async fn right_code_with_unreadable_text_breaks_a_wallet() {
    let r = check(Fault::LowercaseText, true).await;
    assert_eq!(
        not_matching(&r),
        vec![
            ("tx.unknown", Verdict::BreaksWallet),
            ("tx.unknown-nonzero", Verdict::BreaksWallet)
        ]
    );
}

#[tokio::test]
async fn wrong_code_is_a_difference() {
    let r = check(Fault::WrongCode, true).await;
    assert_eq!(
        not_matching(&r),
        vec![
            ("tx.unknown", Verdict::Differs),
            ("tx.unknown-nonzero", Verdict::Differs)
        ]
    );
}

#[tokio::test]
async fn refusal_sent_as_grpc_status_is_a_difference() {
    // "bad transaction data" gives no reason, so a wallet rule that reads the
    // refusal cannot tell the user what went wrong.
    let want = vec![
        ("send.garbage", Verdict::Differs),
        ("send.old-version", Verdict::BreaksWallet),
        ("send.wrong-branch", Verdict::BreaksWallet),
        ("send.expired", Verdict::BreaksWallet),
        ("send.truncated", Verdict::Differs),
        ("send.trailing-byte", Verdict::Differs),
        // This server refuses the first send too, so there is nothing to repeat.
        ("send.twice", Verdict::Skipped),
    ];
    assert_eq!(not_matching(&check(Fault::SendAsStatus, true).await), want);
}

#[tokio::test]
async fn malformed_transaction_needs_the_decode_error_code() {
    assert_eq!(
        not_matching(&check(Fault::WrongSendCode, true).await),
        ["send.garbage", "send.truncated", "send.trailing-byte"]
            .map(|id| (id, Verdict::Differs))
            .to_vec()
    );
}

#[tokio::test]
async fn dropping_a_trailing_byte_is_a_difference() {
    let r = check(Fault::IgnoresTrailingByte, true).await;
    assert_eq!(
        not_matching(&r),
        vec![("send.trailing-byte", Verdict::Differs)]
    );
}

#[tokio::test]
async fn refusal_for_another_reason_does_not_count_as_a_match() {
    // Where a wallet rule reads the refusal, the missing reason also leaves
    // the user without advice.
    assert_eq!(
        not_matching(&check(Fault::OtherReason, true).await),
        vec![
            ("send.garbage", Verdict::Inconclusive),
            ("send.old-version", Verdict::BreaksWallet),
            ("send.wrong-branch", Verdict::BreaksWallet),
            ("send.expired", Verdict::BreaksWallet),
            ("send.truncated", Verdict::Inconclusive),
            ("send.trailing-byte", Verdict::Inconclusive)
        ]
    );
}

#[tokio::test]
async fn refusal_reason_is_read_from_a_failed_call_too() {
    let r = check(Fault::SendAsInternal, true).await;
    let expired = r.results.iter().find(|x| x.id == "send.expired").unwrap();
    assert_eq!(expired.verdict, Verdict::Differs);
    // The expected reason is there, so only the wrong status and field remain.
    assert_eq!(expired.reasons.len(), 2, "{:?}", expired.reasons);
}

/// A wallet that finds a phrase in the refusal, whichever field carries it.
#[test]
fn wallet_rule_reads_refusal_text_from_both_fields() {
    let mut case = load_corpus(CORPUS)
        .unwrap()
        .cases
        .into_iter()
        .find(|c| c.id == "send.expired")
        .unwrap();
    case.wallet_rules = vec!["test".into()];
    let rule = |ignore_case| WalletRule {
        id: "test".into(),
        client: "test wallet".into(),
        source: String::new(),
        reads: String::new(),
        message_contains_any: vec!["GREATER than its expiry".into()],
        ignore_case,
        needs_min_items: false,
        if_not_met: "no advice for the user".into(),
    };
    let refusal = |text: &str| Observed {
        code: "Ok".into(),
        message: String::new(),
        items: None,
        send_error: Some((-25, text.into())),
        height: None,
    };
    let failed_call = |text: &str| Observed {
        code: "Internal".into(),
        message: format!("backing node: {text}"),
        send_error: None,
        ..refusal("")
    };
    let verdict = |ignore_case, got: &Observed| judge(&case, &[rule(ignore_case)], got).0;
    let text = "greater than its expiry Height(1)";

    assert_eq!(verdict(true, &refusal(text)), Verdict::Match);
    assert_eq!(verdict(false, &refusal(text)), Verdict::BreaksWallet);
    assert_eq!(verdict(true, &refusal("too old")), Verdict::BreaksWallet);
    // The wallet can read this one, but the server used the wrong field.
    assert_eq!(verdict(true, &failed_call(text)), Verdict::Differs);
    assert_eq!(
        verdict(true, &failed_call("too old")),
        Verdict::BreaksWallet
    );
}

#[test]
fn server_branch_id_needs_a_v5_transaction() {
    let bad = CORPUS.replacen(
        "\"data\": \"050000800a27a7269230e142",
        "\"data\": \"04000080",
        1,
    );
    assert_ne!(bad, CORPUS);
    assert!(load_corpus(&bad).unwrap_err().contains("send.expired"));
}

#[tokio::test]
async fn second_send_must_say_already() {
    assert_eq!(
        not_matching(&check(Fault::DuplicateWording, true).await),
        vec![("send.twice", Verdict::Differs)]
    );
}

#[tokio::test]
async fn refusing_a_range_across_the_tip_breaks_a_wallet() {
    assert_eq!(
        not_matching(&check(Fault::RefuseRangeAcrossTip, true).await),
        vec![("range.across-tip", Verdict::BreaksWallet)]
    );
}

#[tokio::test]
async fn busy_server_is_inconclusive_not_failed() {
    let r = check(Fault::Busy, true).await;
    assert_eq!(
        not_matching(&r),
        vec![
            ("tx.unknown", Verdict::Inconclusive),
            ("tx.unknown-nonzero", Verdict::Inconclusive)
        ]
    );
}
