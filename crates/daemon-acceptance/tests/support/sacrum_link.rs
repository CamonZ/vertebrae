//! A TCP relay between a daemon and Sacrum that a scenario can cut.

use std::net::SocketAddr;

use tokio::io::copy_bidirectional;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::watch;
use tokio::task::JoinHandle;

/// Relays connections to Sacrum while up. Cutting it ends the open ones and
/// turns new ones away. Dropping it ends the relay.
pub struct SacrumLink {
    address: SocketAddr,
    up: watch::Sender<bool>,
    relay: JoinHandle<()>,
}

impl SacrumLink {
    /// Relay to the host and port of `sacrum_url`.
    pub async fn open(sacrum_url: &str) -> Self {
        let target = sacrum_url
            .strip_prefix("http://")
            .expect("the acceptance backend is served over plain HTTP")
            .trim_end_matches('/')
            .to_string();
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind the Sacrum relay");
        let address = listener.local_addr().expect("relay address");
        let (up, state) = watch::channel(true);
        let relay = tokio::spawn(async move {
            while let Ok((daemon, _)) = listener.accept().await {
                if *state.borrow() {
                    tokio::spawn(relay(daemon, target.clone(), state.clone()));
                }
            }
        });
        Self { address, up, relay }
    }

    pub fn url(&self) -> String {
        format!("http://{}", self.address)
    }

    pub fn cut(&self) {
        self.up.send_replace(false);
    }

    pub fn restore(&self) {
        self.up.send_replace(true);
    }
}

impl Drop for SacrumLink {
    fn drop(&mut self) {
        // Open connections end too: their `state` loses its sender.
        self.relay.abort();
    }
}

async fn relay(mut daemon: TcpStream, target: String, mut state: watch::Receiver<bool>) {
    let forward = async {
        let mut sacrum = TcpStream::connect(target).await?;
        copy_bidirectional(&mut daemon, &mut sacrum).await
    };
    tokio::select! {
        _ = forward => {}
        _ = state.wait_for(|up| !up) => {}
    }
}
