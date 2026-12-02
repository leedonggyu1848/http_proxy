use std::env;
use std::fs::{self, File};
use std::io::{self, BufRead, BufReader, Write};
use std::net::{Ipv4Addr, TcpListener};
use std::path::PathBuf;
use std::process::{Child, Command};
use std::thread;
use std::time::{Duration, Instant};

const BODY: &str = "artifact-smoke-ok";
const REQUEST_TIMEOUT: Duration = Duration::from_secs(2);

fn serve_request(origin: TcpListener) -> io::Result<()> {
    let (mut request, _) = origin.accept()?;
    request.set_read_timeout(Some(REQUEST_TIMEOUT))?;
    request.set_write_timeout(Some(REQUEST_TIMEOUT))?;

    let mut reader = BufReader::new(&mut request);
    let mut line = String::new();
    reader.read_line(&mut line)?;
    if !line.starts_with("GET /artifact-smoke ") {
        return Err(io::Error::other(
            "Wrong request received by the test origin",
        ));
    }
    loop {
        line.clear();
        if reader.read_line(&mut line)? == 0 {
            return Err(io::Error::other("Incomplete request at the test origin"));
        }
        if line == "\r\n" {
            break;
        }
    }
    write!(
        request,
        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{BODY}",
        BODY.len()
    )
}

fn forward(app: &mut Child, proxy: &str, url: &str) -> io::Result<()> {
    let deadline = Instant::now() + Duration::from_secs(60);
    let expected = format!("{BODY}\n200");
    loop {
        if let Some(status) = app.try_wait()? {
            return Err(io::Error::other(format!("GUI exited: {status}")));
        }
        let reply = Command::new("curl")
            .args([
                "-q",
                "--silent",
                "--show-error",
                "--max-time",
                "2",
                "--noproxy",
                "",
                "--proxy",
                proxy,
                "--write-out",
                "\n%{http_code}",
                url,
            ])
            .output()?;
        if reply.status.success() {
            if reply.stdout != expected.as_bytes() {
                return Err(io::Error::other(format!(
                    "Wrong response from the proxy: {:?}",
                    String::from_utf8_lossy(&reply.stdout)
                )));
            }
            if let Some(status) = app.try_wait()? {
                return Err(io::Error::other(format!("GUI exited: {status}")));
            }
            return Ok(());
        }
        if Instant::now() >= deadline {
            return Err(io::Error::other(format!(
                "Proxy did not answer before the deadline: {}",
                String::from_utf8_lossy(&reply.stderr)
            )));
        }
        thread::sleep(Duration::from_millis(500));
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut arguments = env::args_os().skip(1);
    let binary = fs::canonicalize(arguments.next().ok_or("Missing GUI binary path")?)?;
    let temporary = PathBuf::from(arguments.next().ok_or("Missing temporary directory path")?);
    let origin = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
    let url = format!("http://{}/artifact-smoke", origin.local_addr()?);
    let origin = thread::spawn(move || serve_request(origin));

    let reservation = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
    let proxy = reservation.local_addr()?;
    let app_log = temporary.join("app.log");
    let log = File::create(&app_log)?;
    let mut command = Command::new(binary);
    command
        .args(["--port", &proxy.port().to_string()])
        .current_dir(&temporary)
        .env("HOME", &temporary)
        .env("XDG_DATA_HOME", temporary.join("data"))
        .env("XDG_CONFIG_HOME", temporary.join("config"))
        .env("XDG_CACHE_HOME", temporary.join("cache"))
        .stdout(log.try_clone()?)
        .stderr(log);

    drop(reservation);
    let mut app = command.spawn()?;
    let forwarded = forward(&mut app, &format!("http://{proxy}"), &url);
    let _ = app.kill();
    let finished = app.wait();
    if forwarded.is_err() {
        eprintln!("{}", fs::read_to_string(app_log).unwrap_or_default());
    }
    forwarded?;
    finished?;
    origin.join().map_err(|_| "Test origin panicked")??;
    println!("PASS: GUI alive and HTTP forwarded");
    Ok(())
}
