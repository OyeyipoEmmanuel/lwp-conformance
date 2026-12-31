//! Runs the real client against an in-process server with switchable faults.
use lwp_conformance::{
    load_corpus, rpc,
    rpc::compact_tx_streamer_server::{CompactTxStreamer, CompactTxStreamerServer},
    run, Report, Verdict, CORPUS,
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
}

struct Server(Fault, Mutex<HashSet<Vec<u8>>>);
const SPENDABLE: [u8; 32] = [7; 32];
const TIP: u64 = 5000;
type R<T> = Result<Response<T>, Status>;

#[tonic::async_trait]
impl CompactTxStreamer for Server {
    async fn get_lightd_info(&self, _: Request<rpc::Empty>) -> R<rpc::LightdInfo> {
        Ok(Response::new(rpc::LightdInfo {
            vendor: "fake".into(),
            chain_name: "main".into(),
            consensus_branch_id: "42e13092".into(),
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
        _: Request<rpc::TransparentAddressBlockFilter>,
    ) -> R<BoxStream<rpc::RawTransaction>> {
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
        } else if self.0 == Fault::WrongSendCode {
            (-1, "refused")
        } else {
            (-22, "TX decode failed")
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
    let mut want = [
        "send.garbage",
        "send.old-version",
        "send.wrong-branch",
        "send.expired",
        "send.truncated",
        "send.trailing-byte",
    ]
    .map(|id| (id, Verdict::Differs))
    .to_vec();
    // This server refuses the first send too, so there is nothing to repeat.
    want.push(("send.twice", Verdict::Skipped));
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
