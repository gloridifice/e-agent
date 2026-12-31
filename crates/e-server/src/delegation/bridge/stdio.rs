use std::{env, io, net::SocketAddrV4};

use serde_json::{json, Value};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::TcpStream,
    time::timeout,
};

use super::{BODY_LIMIT, HEADER_LIMIT, IO_LIMIT};

pub(crate) const ARG: &str = "--internal-mcp-stdio";
const URL_ENV: &str = "EAGENT_MCP_STDIO_URL";
const TOKEN_ENV: &str = "EAGENT_MCP_STDIO_TOKEN";

fn command() -> io::Result<String> {
    env::current_exe()?
        .into_os_string()
        .into_string()
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "MCP helper path must be UTF-8"))
}

pub(crate) fn helper(
    mcp: &e_runtime::HostMcpServer,
) -> io::Result<e_agent_adapter::mcp::StdioHelper> {
    Ok(e_agent_adapter::mcp::StdioHelper {
        command: command()?,
        args: vec![ARG.into()],
        env: vec![
            (URL_ENV.into(), mcp.url.clone()),
            (TOKEN_ENV.into(), mcp.bearer_token.clone()),
        ],
    })
}

fn endpoint() -> io::Result<(SocketAddrV4, String)> {
    let invalid = || io::Error::new(io::ErrorKind::InvalidInput, "Invalid local MCP endpoint");
    let url = env::var(URL_ENV).map_err(|_| invalid())?;
    let port = url
        .strip_prefix("http://127.0.0.1:")
        .and_then(|url| url.strip_suffix("/mcp"))
        .and_then(|port| port.parse::<u16>().ok())
        .filter(|port| *port != 0)
        .ok_or_else(invalid)?;
    let token = env::var(TOKEN_ENV).map_err(|_| invalid())?;
    if token.len() != 64 || !token.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(invalid());
    }
    Ok((
        SocketAddrV4::new(std::net::Ipv4Addr::LOCALHOST, port),
        token,
    ))
}

pub(crate) async fn run() -> io::Result<()> {
    let (address, token) = endpoint()?;
    let mut input = BufReader::new(tokio::io::stdin());
    let mut output = tokio::io::stdout();
    let mut line = Vec::new();
    loop {
        line.clear();
        if (&mut input)
            .take((BODY_LIMIT + 1) as u64)
            .read_until(b'\n', &mut line)
            .await?
            == 0
        {
            return Ok(());
        }
        if line.pop() != Some(b'\n') {
            loop {
                line.clear();
                let n = (&mut input).take(8192).read_until(b'\n', &mut line).await?;
                if n == 0 || line.last() == Some(&b'\n') {
                    break;
                }
            }
            output.write_all(b"{\"jsonrpc\":\"2.0\",\"id\":null,\"error\":{\"code\":-32600,\"message\":\"Invalid or oversized MCP frame\"}}\n").await?;
            output.flush().await?;
            continue;
        }
        let packet: Value = serde_json::from_slice(&line)?;
        let id = packet.get("id");
        let reply = if packet["method"] == "server/discover" && packet["jsonrpc"] == "2.0" {
            id.map(|id| json!({"jsonrpc":"2.0", "id":id, "result":{}}))
        } else {
            // A raw history page can wait for an independent controller review.
            let limit = match (packet["method"].as_str(), packet["params"]["name"].as_str()) {
                (Some("tools/call"), Some("e_history_read" | "e_session_read")) => {
                    std::time::Duration::from_secs(60)
                }
                (Some("tools/call"), Some("e_delegate_batch")) => {
                    std::time::Duration::from_secs(20)
                }
                _ => IO_LIMIT,
            };
            match timeout(limit, post(address, &token, &line)).await {
                Ok(Ok(reply)) => reply,
                _ => id.map(|id| {
                    json!({"jsonrpc":"2.0", "id":id,
                    "error":{"code":-32000,"message":"Application MCP endpoint unavailable"}})
                }),
            }
        };
        if let Some(reply) = reply {
            let mut bytes = serde_json::to_vec(&reply)?;
            bytes.push(b'\n');
            output.write_all(&bytes).await?;
            output.flush().await?;
        }
    }
}

async fn post(address: SocketAddrV4, token: &str, body: &[u8]) -> io::Result<Option<Value>> {
    let mut socket = TcpStream::connect(address).await?;
    let header = format!(
        "POST /mcp HTTP/1.1\r\nHost: {address}\r\nAuthorization: Bearer {token}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    socket.write_all(header.as_bytes()).await?;
    socket.write_all(body).await?;
    let mut response = Vec::new();
    socket
        .take((HEADER_LIMIT + BODY_LIMIT + 1) as u64)
        .read_to_end(&mut response)
        .await?;
    let invalid = || io::Error::new(io::ErrorKind::InvalidData, "Invalid local MCP response");
    let end = response
        .windows(4)
        .position(|bytes| bytes == b"\r\n\r\n")
        .ok_or_else(invalid)?;
    if end > HEADER_LIMIT || response.len() - end - 4 > BODY_LIMIT {
        return Err(invalid());
    }
    if response.starts_with(b"HTTP/1.1 202 ") {
        Ok(None)
    } else if response.starts_with(b"HTTP/1.1 200 ") {
        serde_json::from_slice(&response[end + 4..])
            .map(Some)
            .map_err(Into::into)
    } else {
        Err(invalid())
    }
}
