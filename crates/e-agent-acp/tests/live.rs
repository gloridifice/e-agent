use e_agent_acp::{Frame, Transport};
use serde_json::json;
use std::time::Duration;
use tokio::{io::AsyncWriteExt, process::Command};

#[test]
#[ignore = "requires Node.js for the isolated ACP stdio peer"]
fn live_handoff_preserves_buffered_calls_and_next_request_identity() {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            tokio::time::timeout(Duration::from_secs(10), handoff())
                .await
                .unwrap();
        });
}

async fn handoff() {
    let mut peer = Command::new("node");
    peer.arg("-e").arg(r#"
const lines = require('node:readline').createInterface({ input: process.stdin });
const frame = value => JSON.stringify({jsonrpc:'2.0', ...value}) + '\n';
lines.on('line', line => {
    const {id, method} = JSON.parse(line);
    if (method === 'initialize' && id === 1) {
        process.stdout.write('PRIVATE_INVALID\n' + frame({id:77,result:{}}) + frame({id,result:{}}) + frame({id:2,method:'reverse'}) + 'x'.repeat(1025));
        setImmediate(() => process.stdout.write(frame({id:2,result:'not a reply'}) + frame({method:'update'})));
    } else if (method === 'live' && id === 2) {
        process.stdout.write(frame({id,result:'live'}));
    } else process.exit(1);
});
"#);
    let mut transport = Transport::spawn(peer, "peer", 1024).ok().unwrap();
    assert!(
        matches!(transport.exchange("initialize", json!({}), Duration::from_secs(3), |_, _| Ok(()), |_,_,_| panic!("unexpected call")).await.unwrap(), Ok(result) if result == json!({}))
    );
    let mut live = transport.into_live();
    let request = json!({"jsonrpc":"2.0","id":live.next_id,"method":"live"});
    live.stdin
        .write_all(format!("{request}\n").as_bytes())
        .await
        .unwrap();
    assert!(matches!(
        live.stdout.recv().await.unwrap().unwrap(),
        Frame::Gap
    ));
    assert!(
        matches!(live.stdout.recv().await.unwrap().unwrap(), Frame::Call {id, method, ..} if id == 2 && method == "reverse")
    );
    assert!(matches!(
        live.stdout.recv().await.unwrap().unwrap(),
        Frame::Gap
    ));
    assert!(
        matches!(live.stdout.recv().await.unwrap().unwrap(), Frame::Notification {method, ..} if method == "update")
    );
    assert!(
        matches!(live.stdout.recv().await.unwrap().unwrap(), Frame::Reply {id: 2, result: Ok(result)} if result == "live")
    );
    live.cleanup.await.unwrap();
}
