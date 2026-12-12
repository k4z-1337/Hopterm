//! A single backup operation on the authenticated shell's SSH connection.
//! No listening socket, user-supplied destination or additional login.
use crate::{Command, Outcome, connection::Transport};
use std::{
    io::{self, Read, Write},
    sync::{Arc, Weak, mpsc},
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    runtime::{Builder, Handle, Runtime},
    time::{Instant, timeout, timeout_at},
};

const CLOSED: &str = "The selected SSH session is no longer available.";
const RUNTIME: &str = "Could not start the backup channel worker.";

pub(crate) struct Live {
    transport: Transport,
    handle: Handle,
}

impl Live {
    pub(crate) fn new(transport: Transport) -> Arc<Self> {
        Arc::new(Self {
            transport,
            handle: Handle::current(),
        })
    }
}

pub struct BackupRequest(mpsc::SyncSender<Weak<Live>>);

impl BackupRequest {
    pub(crate) fn grant(self, live: &Arc<Live>) {
        let _ = self.0.send(Arc::downgrade(live));
    }
}

pub struct BackupRoute {
    pending: Option<mpsc::Receiver<Weak<Live>>>,
    live: Weak<Live>,
    remaining: u8,
}

impl BackupRoute {
    /// Submit on the exact verified tab approved by the user.
    pub fn request(submit: impl FnOnce(Command)) -> Self {
        let (tx, rx) = mpsc::sync_channel(1);
        submit(Command::Backup(BackupRequest(tx)));
        Self {
            pending: Some(rx),
            live: Weak::new(),
            remaining: 2, // Upload plus verification, or a single restore.
        }
    }

    /// Blocking worker thread only. Never reconnect or fall back to another host.
    pub fn open(&mut self) -> Outcome<BackupStream> {
        self.remaining = self
            .remaining
            .checked_sub(1)
            .ok_or("Backup route expired.")?;
        if tokio::runtime::Handle::try_current().is_ok() {
            return Err(RUNTIME);
        }
        if let Some(rx) = self.pending.take() {
            self.live = rx
                .recv_timeout(Duration::from_secs(5))
                .map_err(|_| CLOSED)?;
        }
        let live = self.live.upgrade().ok_or(CLOSED)?;
        let clock = Builder::new_current_thread()
            .enable_time()
            .build()
            .map_err(|_| RUNTIME)?;
        let opening = live
            .transport
            .channel_open_direct_tcpip("127.0.0.1", 8741, "127.0.0.1", 0);
        let channel = clock.block_on(async { timeout(Duration::from_secs(8), opening).await })
            .map_err(|_| "Timed out opening the SSH backup channel.")?
            .map_err(|_| "Cannot reach the backup service. Check SSH forwarding and port 8741 on the server.")?;
        Ok(BackupStream {
            io: Some(channel.into_stream()),
            handle: live.handle.clone(),
            clock,
            deadline: Instant::now() + Duration::from_secs(30),
        })
    }
}

/// The SSH transport runs on the tab's runtime. This runtime only waits on the
/// bounded channel queues, leaving both the shell and UI free to make progress.
pub struct BackupStream {
    io: Option<russh::ChannelStream<russh::client::Msg>>,
    handle: Handle,
    clock: Runtime,
    deadline: Instant,
}

impl Drop for BackupStream {
    fn drop(&mut self) {
        // russh schedules ChannelMsg::Close on the current runtime during drop.
        // Use the tab runtime, since the temporary timer runtime is about to exit.
        let _guard = self.handle.enter();
        drop(self.io.take());
    }
}

fn wait<T>(
    clock: &Runtime,
    deadline: Instant,
    task: impl Future<Output = io::Result<T>>,
) -> io::Result<T> {
    if Instant::now() >= deadline {
        return Err(io::ErrorKind::TimedOut.into());
    }
    clock.block_on(async {
        timeout_at(deadline, task)
            .await
            .map_err(|_| io::ErrorKind::TimedOut)?
    })
}

impl Read for BackupStream {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        wait(
            &self.clock,
            self.deadline,
            self.io.as_mut().unwrap().read(bytes),
        )
    }
}

impl Write for BackupStream {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        wait(
            &self.clock,
            self.deadline,
            self.io.as_mut().unwrap().write(bytes),
        )
    }

    fn flush(&mut self) -> io::Result<()> {
        wait(
            &self.clock,
            self.deadline,
            self.io.as_mut().unwrap().flush(),
        )
    }
}
