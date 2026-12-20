#[path = "dsh_acp/service.rs"]
mod service;

fn main() -> std::process::ExitCode {
    service::main()
}
