use e_client::LocalHost;
use e_runtime::usage_stats::{Query, Scope};
use tokio::sync::oneshot;

use crate::statistics::Data;

pub(super) async fn read(
    host: LocalHost,
    scope: Scope,
    mut reply: oneshot::Sender<Result<Data, String>>,
) {
    let result = tokio::select! {
        _ = reply.closed() => return,
        result = collect(host, scope) => result,
    };
    let _ = reply.send(result.map_err(|error| error.to_string()));
}

async fn collect(host: LocalHost, scope: Scope) -> std::io::Result<Data> {
    let mut data = Data::default();
    let mut cursor = None;
    loop {
        let page = host
            .usage_statistics(Query {
                scope: scope.clone(),
                cursor,
            })
            .await?;
        if data.session.is_none() {
            data.session = page.session;
        }
        data.entries.extend(page.entries);
        match page.next {
            Some(next)
                if cursor.is_none_or(|prior: e_runtime::usage_stats::Cursor| {
                    prior.after < next.after && prior.through == next.through
                }) =>
            {
                cursor = Some(next)
            }
            Some(_) => return Err(std::io::Error::other("Invalid usage statistics page order")),
            None => return Ok(data),
        }
    }
}
