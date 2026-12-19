//! Claim the desktop endpoint before opening any windows or loading the engine.
use cpui_desktop::{Acquired, Activation, SingleInstance};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, TryLockError},
    path::Path,
};

pub struct Instance {
    // Release the profile lock before giving up the activation endpoint.
    _profile: File,
    desktop: SingleInstance,
}

impl Instance {
    pub fn acquire(dir: &Path) -> Result<Option<Self>, Box<dyn std::error::Error>> {
        fs::create_dir_all(dir)?;
        // Different copies of the executable share a profile. Isolated test
        // profiles must never activate or read the user's real window.
        let path = dir.canonicalize()?;
        let digest = Sha256::digest(path.as_os_str().as_encoded_bytes());
        let id = format!("io.github.lisniuse.PilotDeck.{digest:x}");
        // A repeated launch only raises the window. Do not change an open
        // workspace, start a new conversation or transfer command-line text.
        let desktop = match SingleInstance::acquire_with(&id, [] as [&str; 0])? {
            Acquired::Held(instance) => instance,
            Acquired::Forwarded => return Ok(None),
        };
        // Also respect pre-activation versions which only held instance.lock.
        let profile = File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(dir.join("instance.lock"))?;
        match profile.try_lock() {
            Ok(()) => Ok(Some(Self {
                _profile: profile,
                desktop,
            })),
            Err(TryLockError::WouldBlock) => Ok(None),
            Err(TryLockError::Error(error)) => Err(error.into()),
        }
    }
    pub fn activation(&self, wake: cpui::Waker) -> Option<Activation> {
        self.desktop.wake_with(wake);
        self.desktop.activations().last()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{process::Command, sync::mpsc, time::Duration};

    #[test]
    fn launch_handoff() {
        const KEY: &str = "PILOTDECK_TEST_HANDOFF";
        if let Some(path) = std::env::var_os(KEY) {
            let instance = Instance::acquire(Path::new(&path)).unwrap();
            if std::env::var_os("PILOTDECK_TEST_ABRUPT").is_some() {
                assert!(instance.is_some());
                // Leave without running destructors, as in an unexpected exit.
                std::process::exit(0);
            }
            assert!(instance.is_none());
            return;
        }
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let launch = |abrupt: bool| {
            let mut child = Command::new(std::env::current_exe().unwrap());
            child
                .args(["--exact", "instance::tests::launch_handoff"])
                .env(KEY, dir);
            if abrupt {
                child.env("PILOTDECK_TEST_ABRUPT", "1");
            }
            assert!(child.status().unwrap().success());
        };
        let owner = Instance::acquire(dir).unwrap().unwrap();
        launch(false);
        let (tx, rx) = mpsc::channel();
        let wake = cpui::Waker::new(move || {
            let _ = tx.send(());
        });
        assert!(owner.activation(wake.clone()).is_some());
        while rx.try_recv().is_ok() {}
        launch(false);
        rx.recv_timeout(Duration::from_secs(3)).unwrap();
        assert!(owner.activation(wake).is_some());
        drop(owner);
        launch(true);
        assert!(Instance::acquire(dir).unwrap().is_some());
    }
    #[test]
    fn respects_legacy_lock() {
        let tmp = tempfile::tempdir().unwrap();
        let file = File::create(tmp.path().join("instance.lock")).unwrap();
        file.try_lock().unwrap();
        assert!(Instance::acquire(tmp.path()).unwrap().is_none());
    }
}
