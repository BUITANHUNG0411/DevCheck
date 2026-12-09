use super::{AiProvider, Outcome, stream};
use anyhow::{Context, Result, ensure};
use std::{
    path::Path,
    process::{ExitStatus, Stdio},
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    process::{Child, ChildStderr, Command},
    sync::watch,
    time::timeout,
};

const PYTHON: &str = "/usr/bin/python3";
const SETUP_TIMEOUT: Duration = Duration::from_secs(8);
pub(super) const STOP_TIMEOUT: Duration = Duration::from_secs(2);
const RUN_TIMEOUT: Duration = Duration::from_secs(45 * 60);
/// Bounded wait for a successful provider's namespace, which includes the workspace export.
pub(super) const EXPORT_TIMEOUT: Duration = Duration::from_secs(30);
/// Hard cap for the bootstrap's workspace export (1 MiB content plus JSON overhead).
const EXPORT_LIMIT: usize = 2 * 1024 * 1024;
const NAMESPACE_RETRY_ROUNDS: usize = 30;
const NAMESPACE_RETRY_INTERVAL: Duration = Duration::from_secs(2);

pub(super) struct Provider {
    pub program: String,
    pub args: Vec<String>,
    pub upstreams: &'static [&'static str],
}

pub(super) fn prepare_root(root: &Path) -> Result<()> {
    for directory in [
        "audit",
        "usr",
        "dev",
        "etc",
        "broker",
        "provider",
        "source",
        "workspace",
    ] {
        std::fs::create_dir(root.join(directory))?;
    }
    std::fs::write(root.join("provider/audit.py"), include_str!("audit.py"))?;
    std::fs::write(root.join("provider/proxy.py"), include_str!("proxy.py"))?;
    for device in ["null", "random", "urandom"] {
        std::fs::File::create(root.join("dev").join(device))?;
    }
    std::os::unix::fs::symlink("workspace/tmp", root.join("tmp"))?;
    std::fs::write(
        root.join("etc/passwd"),
        "root:x:0:0:DevDeck sandbox:/workspace/home:/bin/sh\n",
    )?;
    for link in ["bin", "sbin", "lib", "lib64"] {
        std::os::unix::fs::symlink(format!("usr/{link}"), root.join(link))?;
    }
    if let Some(bundle) = [
        "/etc/pki/tls/certs/ca-bundle.crt",
        "/etc/ssl/certs/ca-certificates.crt",
    ]
    .into_iter()
    .find(|bundle| Path::new(bundle).is_file())
    {
        std::fs::copy(bundle, root.join("etc/ca-bundle.crt"))?;
    }
    Ok(())
}

fn command(executable: &str) -> Command {
    let mut command = Command::new(executable);
    command
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("LANG", "C.UTF-8")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    command
}

/// Waits for a natural exit without closing the bootstrap's control pipe.
/// `Child::wait` drops stdin, and the bootstrap treats EOF there as cancellation.
pub(super) async fn wait_natural_exit(child: &mut Child) -> std::io::Result<ExitStatus> {
    let control = child.stdin.take();
    let status = child.wait().await;
    drop(control);
    status
}

async fn stop(child: &mut Child, namespace: bool) -> Result<bool> {
    drop(child.stdin.take());
    let grace = if namespace {
        STOP_TIMEOUT
    } else {
        Duration::from_millis(500)
    };
    if let Ok(exit) = timeout(grace, child.wait()).await {
        return Ok(exit?.success());
    }
    if namespace {
        let pid = child.id().context("Missing headless wrapper PID")?;
        let forced = timeout(
            Duration::from_secs(1),
            command(PYTHON)
                .args(["-I", "-c", include_str!("force.py")])
                .args([pid.to_string(), std::process::id().to_string()])
                .status(),
        )
        .await;
        // Even if the helper raced a natural exit, waiting successfully on the
        // wrapper confirms that it reaped its namespace init.
        let exit = timeout(Duration::from_secs(1), child.wait())
            .await
            .context("Headless namespace exit could not be confirmed")??;
        ensure!(
            forced.is_ok_and(|result| result.is_ok_and(|status| status.success()))
                || exit.code().is_some(),
            "Headless namespace exit could not be confirmed"
        );
    } else {
        child.kill().await?;
    }
    Ok(false)
}

/// Keeps an unconfirmed namespace under DevDeck ownership. Dropping the wrapper
/// handle would only signal it and could leave its PID-namespace init running.
/// Each retry reruns the force helper, which also resumes a wrapper that a
/// helper killed at its deadline left stopped.
fn retain_namespace(mut child: Child) {
    tokio::spawn(async move {
        for _ in 0..NAMESPACE_RETRY_ROUNDS {
            tokio::time::sleep(NAMESPACE_RETRY_INTERVAL).await;
            if stop(&mut child, true).await.is_ok() {
                return;
            }
        }
        tracing::error!("Headless namespace teardown remains unconfirmed");
    });
}

fn proxy(root: &Path, provider: &Provider) -> Result<Option<Child>> {
    if provider.upstreams.is_empty() {
        return Ok(None);
    }
    Ok(Some(
        command(PYTHON)
            .args(["-I", "../provider/proxy.py"])
            .current_dir(root.join("broker"))
            .arg("proxy")
            .args(provider.upstreams)
            .spawn()?,
    ))
}

fn launch(root: &Path, provider: &Provider, host_net: &Path) -> Result<Child> {
    // Descriptor 2 of the bootstrap is a pipe the host owns. The bootstrap
    // dups it for the workspace export and gives the provider /dev/null.
    Ok(command("/usr/bin/unshare")
        .stderr(Stdio::piped())
        .env("DEVDECK_HOST_NET", host_net)
        .args([
            "--user",
            "--map-root-user",
            "--mount",
            "--propagation",
            "private",
            "--pid",
            "--net",
            "--ipc",
            "--fork",
            "--kill-child=SIGKILL",
            "--",
            PYTHON,
            "-I",
            "-c",
            include_str!("sandbox.py"),
        ])
        .arg(root)
        .arg(if provider.upstreams.is_empty() {
            "offline"
        } else {
            "proxy"
        })
        .arg(&provider.program)
        .args(&provider.args)
        .spawn()?)
}

async fn send_frame(input: &mut (impl AsyncWriteExt + Unpin), frame: &[u8]) -> Result<()> {
    input.write_u32(frame.len().try_into()?).await?;
    input.write_all(frame).await?;
    Ok(())
}

/// Result of one sandboxed run. `export` is non-empty only for a successful run,
/// and it is untrusted: the caller must validate it before use.
pub(super) struct Run {
    pub(super) outcome: Outcome,
    pub(super) export: Vec<u8>,
}

async fn collect_export(reader: Option<tokio::task::JoinHandle<Vec<u8>>>) -> Vec<u8> {
    match reader {
        Some(reader) => timeout(Duration::from_secs(1), reader)
            .await
            .ok()
            .and_then(Result::ok)
            .unwrap_or_default(),
        None => Vec::new(),
    }
}

/// Drains the export pipe to EOF, keeping at most `EXPORT_LIMIT + 1` bytes so an
/// oversized export is detected without blocking the bootstrap.
async fn read_export(mut pipe: ChildStderr) -> Vec<u8> {
    let mut kept = Vec::new();
    let mut chunk = [0u8; 8192];
    loop {
        match pipe.read(&mut chunk).await {
            Ok(0) | Err(_) => return kept,
            Ok(read) if kept.len() <= EXPORT_LIMIT => kept.extend_from_slice(&chunk[..read]),
            Ok(_) => {}
        }
    }
}

pub(super) async fn run(
    root: &Path,
    kind: AiProvider,
    provider: &Provider,
    secret: &str,
    prompt: &str,
    mut cancel: watch::Receiver<bool>,
) -> Result<Run> {
    let mut broker = None;
    let mut namespace = None;
    let mut export_reader = None;
    let setup = async {
        broker = proxy(root, provider)?;
        if let Some(child) = &mut broker {
            ensure!(
                stream::marker(child.stdout.as_mut().context("Proxy status pipe")?).await,
                "Provider proxy failed to start"
            );
        }
        let host_net = tokio::fs::read_link("/proc/self/ns/net").await?;
        namespace = Some(launch(root, provider, &host_net)?);
        let child = namespace.as_mut().context("Missing sandbox")?;
        // Start draining at once: the bootstrap blocks on writes larger than the pipe buffer.
        export_reader = child
            .stderr
            .take()
            .map(|pipe| tokio::spawn(read_export(pipe)));
        ensure!(
            stream::marker(child.stdout.as_mut().context("Sandbox status pipe")?).await,
            "Headless containment unavailable"
        );
        Ok::<_, anyhow::Error>(())
    };
    let setup = tokio::select! {
        biased;
        _ = cancel.wait_for(|cancelled| *cancelled) => Err(Outcome::Cancelled),
        result = timeout(SETUP_TIMEOUT, setup) => match result {
            Ok(Ok(())) => Ok(()),
            _ => Err(Outcome::Unavailable),
        },
    };
    let outcome = match setup {
        Ok(()) => {
            let child = namespace.as_mut().context("Missing sandbox")?;
            let output = child.stdout.as_mut().context("Provider output pipe")?;
            let input = child.stdin.as_mut().context("Provider input pipe")?;
            let read = async {
                if send_frame(input, secret.as_bytes()).await.is_err()
                    || send_frame(input, prompt.as_bytes()).await.is_err()
                {
                    return Outcome::Failed;
                }
                stream::read(output, kind).await
            };
            tokio::select! {
                biased;
                _ = cancel.wait_for(|cancelled| *cancelled) => Outcome::Cancelled,
                result = timeout(RUN_TIMEOUT, read) => result.unwrap_or(Outcome::TimedOut),
            }
        }
        Err(outcome) => outcome,
    };
    // Retain ownership through setup timeout/cancellation, stream EOF and
    // namespace shutdown. Inspect trusted policy marks only after both writers stop.
    // Ownership of the namespace moves into this block. An unconfirmed teardown
    // hands the handle to `retain_namespace` instead of dropping it.
    let exit = if let Some(mut child) = namespace.take() {
        let natural_exit = if outcome == Outcome::Succeeded {
            tokio::select! {
                biased;
                _ = cancel.wait_for(|cancelled| *cancelled) => None,
                exit = timeout(EXPORT_TIMEOUT, wait_natural_exit(&mut child)) => exit.ok(),
            }
        } else {
            None
        };
        match natural_exit {
            Some(result) => result.map(|status| status.success()).map_err(Into::into),
            None => match stop(&mut child, true).await {
                Ok(exit) => Ok(exit),
                Err(error) => {
                    retain_namespace(child);
                    Err(error)
                }
            },
        }
    } else {
        Ok(false)
    };
    let broker_exit = if let Some(child) = &mut broker {
        stop(child, false).await?
    } else {
        true
    };
    let exit = exit?;
    if *cancel.borrow() {
        return Ok(Run {
            outcome: Outcome::Cancelled,
            export: Vec::new(),
        });
    }
    for path in ["provider/denied", "broker/denied"] {
        match tokio::fs::read(root.join(path)).await {
            Ok(mark) if mark == b"1" => {
                return Ok(Run {
                    outcome: Outcome::Denied,
                    export: Vec::new(),
                });
            }
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error).context("Read sandbox policy outcome"),
        }
    }
    let outcome = if (!exit || !broker_exit) && outcome == Outcome::Succeeded {
        Outcome::Failed
    } else {
        outcome
    };
    let export = if outcome == Outcome::Succeeded {
        collect_export(export_reader.take()).await
    } else {
        Vec::new()
    };
    Ok(Run { outcome, export })
}
