//! Signs in to Apple natively, then lists the account's teams and, for the
//! first team, its devices, certificates and App IDs (read only).
//!
//! ```sh
//! SIW_APPLE_ID=you@example.com SIW_APPLE_PASSWORD=… cargo run -p siw-apple --example signin
//! ```
//!
//! Optional: `SIW_ANISETTE` (an anisette v3 server; empty tries the built-in
//! list), `SIW_STATE` (a file to keep `AppleState` in between runs, so the
//! anisette identity and session are reused; it holds secrets),
//! `SIW_LOG=1` for the sign-in log. Two-factor prompts are answered on
//! stdin: the code, or `sms <id>`, `call <id>`, `devices`, `again`, `cancel`.

use std::io::{BufRead, Write};
use std::rc::Rc;

use siw_apple::{AppleState, Developer, Prompter, SecondFactorAnswer, SecondFactorPrompt, TrustedNumber};
use siw_http::{BoxStream, Client, Connector, LocalFuture};

/// Plain TCP from tokio (Wisp or tailscale-web in the browser).
struct Tcp;

impl Connector for Tcp {
    fn connect<'a>(&'a self, host: &'a str, port: u16) -> LocalFuture<'a, std::io::Result<BoxStream>> {
        Box::pin(async move {
            let s = tokio::net::TcpStream::connect((host, port)).await?;
            s.set_nodelay(true)?;
            Ok(Box::new(s) as BoxStream)
        })
    }
}

struct Stdin;

fn numbers(list: &[TrustedNumber]) {
    for n in list {
        let how = if n.calls_only { "call" } else { "sms/call" };
        println!("  {} {} ({how})", n.id, n.display);
    }
}

impl Prompter for Stdin {
    fn second_factor<'a>(&'a self, prompt: SecondFactorPrompt) -> LocalFuture<'a, SecondFactorAnswer> {
        Box::pin(async move {
            match prompt {
                SecondFactorPrompt::TrustedDevice { numbers: list } => {
                    println!("Enter the code Apple sent to your devices. Trusted numbers:");
                    numbers(&list);
                }
                SecondFactorPrompt::Sms { number } => println!("Enter the code Apple texted to {}.", number.display),
                SecondFactorPrompt::Voice { number } => println!("Apple is calling {}: enter the code it reads out.", number.display),
                SecondFactorPrompt::WrongCode => println!("That code was wrong. Try again."),
                SecondFactorPrompt::NotSent { message, numbers: list, devices } => {
                    println!("{message}");
                    numbers(&list);
                    if devices {
                        println!("  or: devices");
                    }
                }
            }
            print!("code (or sms <id> / call <id> / devices / again / cancel): ");
            let _ = std::io::stdout().flush();
            let mut line = String::new();
            let _ = std::io::stdin().lock().read_line(&mut line);
            let line = line.trim();
            let id = |rest: &str| rest.trim().parse::<u64>().ok();
            match line.split_once(' ') {
                Some(("sms", rest)) if id(rest).is_some() => SecondFactorAnswer::UseSms { number_id: id(rest).unwrap() },
                Some(("call", rest)) if id(rest).is_some() => SecondFactorAnswer::UseVoice { number_id: id(rest).unwrap() },
                _ => match line {
                    "" | "cancel" => SecondFactorAnswer::Cancel,
                    "devices" => SecondFactorAnswer::UseDevices,
                    "again" => SecondFactorAnswer::Resend,
                    code => SecondFactorAnswer::Code { code: code.to_string() },
                },
            }
        })
    }
}

fn load(path: &Option<String>) -> AppleState {
    path.as_ref()
        .and_then(|p| std::fs::read(p).ok())
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

fn save(path: &Option<String>, state: &AppleState) {
    if let Some(p) = path
        && let Err(e) = std::fs::write(p, serde_json::to_vec_pretty(state).unwrap())
    {
        eprintln!("cannot save {p}: {e}");
    }
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    if std::env::var_os("SIW_LOG").is_some() {
        tracing_subscriber::fmt().with_max_level(tracing::Level::INFO).init();
    }
    let email = std::env::var("SIW_APPLE_ID").map_err(|_| "set SIW_APPLE_ID")?;
    let password = std::env::var("SIW_APPLE_PASSWORD").map_err(|_| "set SIW_APPLE_PASSWORD")?;
    let anisette = std::env::var("SIW_ANISETTE").unwrap_or_else(|_| "https://new.ani.sidestore.io".into());
    let state_file = std::env::var("SIW_STATE").ok();

    let http = Client::new(Rc::new(Tcp));
    let mut state = load(&state_file);
    match siw_apple::account(&state) {
        Some(a) if a.email.eq_ignore_ascii_case(email.trim()) => println!("Reusing the saved session of {}.", a.email),
        _ => {
            let result = siw_apple::sign_in(&http, &mut state, &email, &password, &anisette, &Stdin).await;
            save(&state_file, &state);
            let account = result?;
            println!("Signed in as {} {} <{}>", account.first_name, account.last_name, account.email);
        }
    }

    let teams = Developer::teams(&http, &mut state).await;
    save(&state_file, &state);
    let teams = teams?;
    for t in &teams {
        println!("team {} {} ({}{})", t.id, t.name, t.kind, if t.free { ", free" } else { "" });
    }
    if let Some(team) = teams.first() {
        let mut dev = Developer::new(&http, &mut state, &team.id);
        for d in dev.devices().await? {
            println!("device {} {} ({})", d.udid, d.name, d.id);
        }
        for c in dev.certificates().await? {
            println!("certificate {} {} expires {}", c.serial, c.name, c.expires.unwrap_or_default());
        }
        for a in dev.app_ids().await? {
            println!("app id {} {} expires {}", a.identifier, a.name, a.expires.unwrap_or_default());
        }
        save(&state_file, &state);
    }
    Ok(())
}
