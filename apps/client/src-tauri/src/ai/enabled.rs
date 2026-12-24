use super::{Request, Result};
use std::{path::Path, sync::LazyLock};
use tokio::sync::watch;

const ERROR: &str = "Could not access the AI switch on this device.";
const OFF: &str = "AI is turned off in Settings → AI.";
static STOP: LazyLock<watch::Sender<()>> = LazyLock::new(|| watch::channel(()).0);

fn enabled(dir: &Path) -> Result<bool> {
    dir.join("ai-disabled")
        .try_exists()
        .map(|off| !off)
        .map_err(|_| ERROR)
}

fn change(dir: &Path, on: bool) -> Result<bool> {
    let path = dir.join("ai-disabled");
    if on {
        if let Err(e) = std::fs::remove_file(path) {
            if e.kind() != std::io::ErrorKind::NotFound {
                return Err(ERROR);
            }
        }
    } else {
        std::fs::create_dir_all(dir).map_err(|_| ERROR)?;
        std::fs::write(path, []).map_err(|_| ERROR)?;
        STOP.send_replace(());
        super::oauth::cancel();
    }
    enabled(dir)
}

pub async fn guard<F>(
    dir: &Path,
    request: Request,
    run: impl FnOnce(Request) -> F,
) -> Result<serde_json::Value>
where
    F: std::future::Future<Output = Result<serde_json::Value>>,
{
    // Switching off must work even when a generation holds ai.lock.
    let mut stop = STOP.subscribe();
    match request {
        Request::Enabled => return enabled(dir).map(Into::into),
        Request::SetEnabled { enabled } => return change(dir, enabled).map(Into::into),
        _ if !enabled(dir)? => return Err(OFF),
        _ => {}
    }
    tokio::select! {
        biased;
        _ = stop.changed() => Err(OFF),
        result = run(request) => result,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn switch_stops_inflight_and_blocks_all_providers_without_forgetting_them() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        let saved = dir.join("apple-ai");
        std::fs::write(&saved, "saved").unwrap();
        assert_eq!(enabled(dir), Ok(true));
        let pending = guard(dir, Request::Status, |_| async {
            change(dir, false)?;
            std::future::pending().await
        });
        assert_eq!(
            tokio::time::timeout(std::time::Duration::from_secs(1), pending)
                .await
                .unwrap(),
            Err(OFF)
        );
        for request in [
            Request::AppleStatus,
            Request::Models,
            Request::Ask {
                id: "test".into(),
                instruction: "test".into(),
                context: String::new(),
                session_id: String::new(),
            },
        ] {
            assert_eq!(
                guard(dir, request, |_| async { panic!("provider reached") }).await,
                Err(OFF)
            );
        }
        assert_eq!(enabled(dir), Ok(false));
        assert_eq!(change(dir, true), Ok(true));
        assert_eq!(std::fs::read_to_string(saved).unwrap(), "saved");
    }
}
