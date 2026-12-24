#![cfg_attr(windows, windows_subsystem = "windows")]
use std::{
    io::{self, Write},
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::Duration,
};
use vice_city_save_vault::{
    app::App,
    config,
    native::{self, NativeOutcome},
    server::{Backend, LocalServer},
};

struct Args {
    no_browser: bool,
    browser: bool,
    smoke: bool,
    synthetic_smoke: bool,
    config: Option<PathBuf>,
    idle: u64,
}
fn help() {
    println!(
        "Vice City Save Vault — portable local dashboard\n\nUsage: vice-city-save-vault [--browser | --no-browser]\n\
    --browser      Open the system browser instead of Microsoft WebView2\n\
    --no-browser   Print a private loopback session link for local testing\n\
    --licenses     Print the bundled notices without opening the app\n\
    Close the native window or use Quit to stop the local server and watcher."
    );
}
fn parse() -> Result<Option<Args>, String> {
    let mut args = Args {
        no_browser: false,
        browser: false,
        smoke: false,
        synthetic_smoke: false,
        config: None,
        idle: 1800,
    };
    let mut values = std::env::args_os().skip(1);
    while let Some(v) = values.next() {
        match v.to_str() {
            Some("--help" | "-h") => {
                help();
                return Ok(None);
            }
            Some("--browser") => args.browser = true,
            Some("--no-browser") => args.no_browser = true,
            Some("--native-smoke") => args.smoke = true,
            Some("--synthetic-smoke") => args.synthetic_smoke = true,
            Some("--config-path") => {
                args.config = Some(PathBuf::from(
                    values.next().ok_or("Missing configuration path.")?,
                ))
            }
            Some("--idle-timeout") => {
                args.idle = values
                    .next()
                    .and_then(|v| v.to_str().and_then(|x| x.parse::<u64>().ok()))
                    .filter(|&v| v > 0 && v <= 86400)
                    .ok_or("Invalid idle timeout.")?
            }
            _ => return Err("Unknown option. Run --help.".into()),
        }
    }
    if [args.no_browser, args.browser, args.smoke]
        .iter()
        .filter(|&&b| b)
        .count()
        > 1
        || args.smoke && args.config.is_some()
    {
        return Err(
            "Select one presentation mode; native smoke always uses disposable test data.".into(),
        );
    }
    if args.synthetic_smoke && (!args.no_browser || args.config.is_none()) {
        return Err(
            "Synthetic smoke requires --no-browser and an isolated temporary --config-path.".into(),
        );
    }
    Ok(Some(args))
}
fn run(args: Args) -> Result<(), String> {
    let scratch = if args.smoke {
        Some(tempfile::tempdir().map_err(|_| "Could not create synthetic test folder.")?)
    } else {
        None
    };
    let path = if let Some(tmp) = scratch.as_ref() {
        let save = tmp.path().join("save");
        let cloud = tmp.path().join("archive");
        std::fs::create_dir(&save).map_err(|_| "Could not prepare synthetic test folder.")?;
        std::fs::create_dir(&cloud).map_err(|_| "Could not prepare synthetic archive folder.")?;
        std::fs::write(save.join("synthetic.sav"), b"disposable-native-smoke")
            .map_err(|_| "Could not prepare synthetic save.")?;
        let path = tmp.path().join("config.json");
        let cfg = config::Config {
            save_dir: save.to_string_lossy().into_owned(),
            vault_dir: cloud.to_string_lossy().into_owned(),
            provider: "local".into(),
            setup_complete: true,
            ..config::Config::default()
        };
        config::save(&path, &cfg).map_err(|e| e.message)?;
        path
    } else {
        args.config.unwrap_or_else(config::config_location)
    };
    config::clean_path(path.to_str().ok_or("Invalid configuration path.")?, true)
        .map_err(|e| e.message)?;
    if args.synthetic_smoke {
        let parent = path
            .parent()
            .ok_or("Missing synthetic config parent.")?
            .canonicalize()
            .map_err(|_| "Synthetic configuration parent must already exist.")?;
        let temp = std::env::temp_dir()
            .canonicalize()
            .map_err(|_| "Temporary test root unavailable.")?;
        if parent == temp || !parent.starts_with(&temp) {
            return Err("Synthetic smoke config must be in a separate temporary subfolder.".into());
        }
    }
    let _instance = config::acquire_lock(&path).map_err(|e| e.message)?;
    let stop = Arc::new(AtomicBool::new(false));
    let signal = stop.clone();
    ctrlc::set_handler(move || signal.store(true, Ordering::Release))
        .map_err(|_| "Could not install shutdown handler.")?;
    let app = Arc::new(
        App::new(
            path.clone(),
            stop.clone(),
            args.smoke || args.synthetic_smoke,
        )
        .map_err(|e| e.message)?,
    );
    let server = LocalServer::start(app.clone() as Arc<dyn Backend>, stop.clone())?;
    let watcher = app.spawn_watcher();
    let mut report: Option<serde_json::Value> = None;
    let mut failure = None;
    let mut fallback = args.browser || args.no_browser;
    if !fallback {
        let app_ref = app.clone();
        let smoke_count = if args.smoke {
            Some(Arc::new(move || app_ref.stats_calls()) as Arc<dyn Fn() -> usize + Send + Sync>)
        } else {
            None
        };
        let profile_parent = path.parent().expect("validated configuration parent");
        match native::run(server.session.clone(), profile_parent, smoke_count) {
            NativeOutcome::Closed => {}
            NativeOutcome::Smoke(value) => report = Some(value),
            NativeOutcome::Unavailable(reason) => {
                if args.smoke {
                    failure = Some(reason);
                } else {
                    eprintln!("Native WebView2: {reason}");
                    fallback = native::choose_browser_fallback(reason);
                    // Declining the already-visible native error prompt ends normally.
                }
            }
        }
    }
    if fallback && !stop.load(Ordering::Acquire) {
        if !args.no_browser {
            let _ = open::that(&server.session.url);
        }
        // Capability is visible only in this explicitly selected
        // console; never written to logs or settings.
        if writeln!(io::stdout(), "{}", server.session.url)
            .and_then(|_| io::stdout().flush())
            .is_err()
        {
            failure = Some("Could not display private session link.");
            stop.store(true, Ordering::Release);
        }
        if !args.no_browser {
            println!("Private local link: do not share. Ctrl+C or Quit stops the app.");
        }
        while !stop.load(Ordering::Acquire) {
            if !app.watch_enabled() && server.session.idle(Duration::from_secs(args.idle)) {
                stop.store(true, Ordering::Release);
                break;
            }
            thread::sleep(Duration::from_millis(100));
        }
    }
    app.shutdown();
    // shutdown waits for any in-flight mutation under one app lock, then closes
    // pending OAuth; watcher observes stop and joins. Server workers stop next.
    let _ = watcher.join();
    drop(server);
    if let Some(value) = report {
        println!(
            "{}",
            serde_json::to_string(&value).map_err(|_| "Invalid native test report.")?
        );
    }
    if let Some(reason) = failure {
        return Err(reason.into());
    }
    Ok(())
}
fn explicit_cli() -> bool {
    std::env::args_os().skip(1).any(|a| {
        matches!(
            a.to_str(),
            Some("--no-browser" | "--browser" | "--native-smoke" | "--licenses" | "--help" | "-h")
        )
    })
}
#[cfg(windows)]
fn attach_cli_console() {
    use windows_sys::Win32::{
        Foundation::INVALID_HANDLE_VALUE,
        System::Console::{
            ATTACH_PARENT_PROCESS, AttachConsole, GetStdHandle, STD_ERROR_HANDLE, STD_OUTPUT_HANDLE,
        },
    };
    // SAFETY: AttachConsole only attaches an existing invoking shell. A
    // redirected pipe/file is retained untouched; never allocate a console.
    unsafe {
        let out = GetStdHandle(STD_OUTPUT_HANDLE);
        let err = GetStdHandle(STD_ERROR_HANDLE);
        if (out.is_null() || out == INVALID_HANDLE_VALUE)
            && (err.is_null() || err == INVALID_HANDLE_VALUE)
        {
            let _ = AttachConsole(ATTACH_PARENT_PROCESS);
        }
    }
}
#[cfg(not(windows))]
fn attach_cli_console() {}
fn main() {
    let cli = explicit_cli();
    if cli {
        attach_cli_console();
    }
    if std::env::args_os()
        .skip(1)
        .eq(["--licenses"].into_iter().map(std::ffi::OsString::from))
    {
        #[cfg(not(debug_assertions))]
        let notices =
            include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/build-notices.txt")).as_slice();
        #[cfg(debug_assertions)]
        let notices =
            b"Development build. See upstream licenses and generated release notices.\n".as_slice();
        if io::stdout().write_all(notices).is_err() {
            std::process::exit(1)
        }
        return;
    }
    let result = parse().and_then(|a| match a {
        Some(v) => run(v),
        None => Ok(()),
    });
    if let Err(e) = result {
        if cli {
            eprintln!("{e}");
        } else {
            native::show_startup_error(&e);
        }
        std::process::exit(1)
    }
}
