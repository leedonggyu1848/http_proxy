use std::env;
use std::fs::{self, File};
use std::io::{self, BufRead, BufReader, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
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

fn forward(proxy: &str, url: &str) -> io::Result<()> {
    let deadline = Instant::now() + Duration::from_secs(60);
    let expected = format!("{BODY}\n200");
    loop {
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

fn isolated_command(binary: &Path, temporary: &Path) -> Command {
    let mut command = Command::new(binary);
    command
        .current_dir(temporary)
        .env("HOME", temporary)
        .env("XDG_DATA_HOME", temporary.join("data"))
        .env("XDG_CONFIG_HOME", temporary.join("config"))
        .env("XDG_CACHE_HOME", temporary.join("cache"))
        .env("XDG_RUNTIME_DIR", temporary.join("runtime"));
    command
}

fn check_stopped(app: &mut Child, proxy: SocketAddr) -> io::Result<()> {
    for _ in 0..10 {
        if let Some(status) = app.try_wait()? {
            return Err(io::Error::other(format!("GUI exited: {status}")));
        }
        if TcpStream::connect_timeout(&proxy, Duration::from_millis(200)).is_ok() {
            return Err(io::Error::other("GUI opened the proxy port before Start"));
        }
        thread::sleep(Duration::from_millis(300));
    }
    Ok(())
}

fn run_cli(binary: &Path, temporary: &Path, args: &[&str]) -> io::Result<()> {
    let output = isolated_command(binary, temporary).args(args).output()?;
    if output.status.success() {
        Ok(())
    } else {
        Err(io::Error::other(format!(
            "CLI {} failed: {}{}",
            args.join(" "),
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        )))
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut arguments = env::args_os().skip(1);
    let binary = fs::canonicalize(arguments.next().ok_or("Missing GUI binary path")?)?;
    let temporary = PathBuf::from(arguments.next().ok_or("Missing temporary directory path")?);
    fs::create_dir(temporary.join("runtime"))?;
    let origin = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
    let url = format!("http://{}/artifact-smoke", origin.local_addr()?);
    let origin = thread::spawn(move || serve_request(origin));

    let reservation = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
    let proxy = reservation.local_addr()?;
    let app_log = temporary.join("app.log");
    let log = File::create(&app_log)?;
    let mut command = isolated_command(&binary, &temporary);
    command
        .args(["--port", &proxy.port().to_string()])
        .stdout(log.try_clone()?)
        .stderr(log);

    drop(reservation);
    let mut app = command.spawn()?;
    let gui_result = check_stopped(&mut app, proxy);
    let _ = app.kill();
    let finished = app.wait();
    if gui_result.is_err() {
        eprintln!("{}", fs::read_to_string(app_log).unwrap_or_default());
    }
    gui_result?;
    finished?;
    run_cli(
        &binary,
        &temporary,
        &["proxy", "start", "--port", &proxy.port().to_string()],
    )?;
    let forwarded = forward(&format!("http://{proxy}"), &url);
    let stopped = run_cli(&binary, &temporary, &["proxy", "stop"]);
    forwarded?;
    stopped?;
    origin.join().map_err(|_| "Test origin panicked")??;
    println!("PASS: GUI starts stopped and CLI forwards HTTP");
    Ok(())
}
