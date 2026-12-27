use crate::trace::{self, Case, Contract, Receipt};
use anyhow::{Context, Result, bail, ensure};
use clap::Args;
use serde_json::{Value, json};
use std::{
    fs::File,
    io::{Read, Write},
    net::{SocketAddr, TcpListener, TcpStream},
    path::PathBuf,
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};

#[derive(Args)]
pub struct Options {
    #[arg(long)]
    contract: PathBuf,
    #[arg(long)]
    trace: PathBuf,
    #[arg(long)]
    require_fix: Option<PathBuf>,
    #[arg(long)]
    expect_policy: Option<String>,
    #[arg(long, default_value = ".")]
    cwd: PathBuf,
    /// Use an available port by default. Refuse an existing listener.
    #[arg(long, default_value_t = 0)]
    port: u16,
    #[arg(long, required = true, num_args = 1.., allow_hyphen_values = true)]
    command: Vec<String>,
}
struct Server(Child);
impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn request(addr: SocketAddr, c: &Case) -> Result<u16> {
    let deadline = Instant::now() + Duration::from_secs(2);
    let mut stream = TcpStream::connect_timeout(&addr, Duration::from_secs(1))?;
    stream.set_write_timeout(Some(Duration::from_secs(1)))?;
    write!(
        stream,
        "{} {} HTTP/1.1\r\nHost: {}\r\nConnection: close\r\nContent-Length: 0\r\n\r\n",
        c.method, c.path, addr
    )?;
    let mut buf = [0; 16384];
    let mut end = 0;
    loop {
        let timeout = deadline
            .checked_duration_since(Instant::now())
            .context("Response timeout")?;
        stream.set_read_timeout(Some(timeout))?;
        let n = stream.read(&mut buf[end..])?;
        ensure!(n > 0, "No complete HTTP headers within 16 KiB");
        end += n;
        let mut headers = [httparse::EMPTY_HEADER; 64];
        let mut response = httparse::Response::new(&mut headers);
        if response.parse(&buf[..end])?.is_complete() {
            return response.code.context("Missing HTTP status");
        }
    }
}

pub fn run(o: Options) -> Result<Value> {
    let Contract { mut cases } = trace::load(&o.contract)?;
    for c in &mut cases {
        c.method.make_ascii_uppercase()
    }
    trace::validate(&cases)?;
    let root = o.cwd.canonicalize()?;
    let rules = crate::rules::Rules::load(&root)?;
    let policy = rules.reviewed_digest(o.expect_policy.as_deref())?;
    rules.enforce(&root, Some(&cases))?;
    let source = if let Some(path) = o.require_fix {
        let old = trace::read(&path)?;
        ensure!(!old.passed(), "Choose a failed trace");
        ensure!(old.cases == cases, "Restore every original case in order");
        Some(old.hash)
    } else {
        None
    };
    let addr = SocketAddr::from(([127, 0, 0, 1], o.port));
    if o.port != 0 {
        // A wildcard listener can accept loopback traffic even when a second bind succeeds.
        match TcpStream::connect_timeout(&addr, Duration::from_millis(200)) {
            Err(e) if e.kind() == std::io::ErrorKind::ConnectionRefused => {}
            _ => bail!("Choose a free --port. An existing listener may answer for the server"),
        }
    }
    let probe = TcpListener::bind(addr).context("Choose a free --port")?;
    let addr = probe.local_addr()?;
    let file = File::create_new(&o.trace).context("Choose a fresh --trace path")?;
    let mut cmd = Command::new(&o.command[0]);
    cmd.args(&o.command[1..])
        .current_dir(&root)
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("HOST", "127.0.0.1")
        .env("PORT", addr.port().to_string())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    drop(probe);
    let mut server = Server(cmd.spawn().context("Start the server command")?);
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        ensure!(
            server.0.try_wait()?.is_none(),
            "Server exited during startup"
        );
        if TcpStream::connect_timeout(&addr, Duration::from_millis(50)).is_ok() {
            break;
        }
        ensure!(Instant::now() < deadline, "Server startup timeout");
        thread::sleep(Duration::from_millis(10));
    }
    let mut observed = Vec::new();
    for case in &cases {
        observed.push(request(addr, case).with_context(|| format!("Check {}", case.name))?);
    }
    ensure!(
        server.0.try_wait()?.is_none(),
        "Server exited before verification"
    );
    drop(server);
    ensure!(
        crate::rules::Rules::load(&root)?.digest()? == policy,
        "Rules changed during execution. Restore the original rules"
    );
    rules.enforce(&root, Some(&cases))?;
    let r = Receipt {
        cases,
        observed,
        source,
        hash: String::new(),
    }
    .save(file, &o.trace)?;
    let checks: Vec<_> = r
        .cases
        .iter()
        .zip(&r.observed)
        .map(|(c, s)| json!({"name":c.name,"expected":c.status,"actual":s,"passed":c.status==*s}))
        .collect();
    Ok(
        json!({"state":if r.passed(){"completed"}else{"failed"},"policy_digest":policy,"checks":checks,"trace":o.trace,"hash":r.hash}),
    )
}

pub fn serve(healthy: bool) -> Result<Value> {
    let port = std::env::var("PORT")?.parse::<u16>()?;
    for client in TcpListener::bind(("127.0.0.1", port))?.incoming() {
        let mut client = client?;
        client.set_read_timeout(Some(Duration::from_secs(1)))?;
        let mut line = String::new();
        use std::io::BufRead;
        let mut input = std::io::BufReader::new((&client).take(8192));
        if input.read_line(&mut line)? == 0 {
            continue;
        }
        let status = match line.trim() {
            "GET /health HTTP/1.1" if healthy => "200 OK",
            "GET /health HTTP/1.1" => "503 Service Unavailable",
            "POST /health HTTP/1.1" => "405 Method Not Allowed",
            _ => "404 Not Found",
        };
        loop {
            line.clear();
            if input.read_line(&mut line)? == 0 || line == "\r\n" {
                break;
            }
        }
        write!(
            client,
            "HTTP/1.1 {status}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        )?;
    }
    bail!("Listener stopped")
}
