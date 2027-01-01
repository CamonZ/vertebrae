mod cancellation;
mod client;
mod http;
mod runtime;

use std::{sync::Mutex, time::Duration};

use tokio::{
    sync::oneshot,
    time::{Instant, timeout},
};
use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate, matchers};

use crate::test_support::{WATCHDOG, pass};
use crate::typesafe::{TypeSafeClient, TypeSafeClientConfig};

const CLIENT_TIMEOUT: Duration = Duration::from_secs(20);

/// A server that takes one request and never answers it.
struct SilentServer {
    _server: MockServer,
    client: TypeSafeClient,
    requested: oneshot::Receiver<()>,
}

struct NeverAnswer(Mutex<Option<oneshot::Sender<()>>>);

impl Respond for NeverAnswer {
    fn respond(&self, _: &Request) -> ResponseTemplate {
        if let Some(requested) = self.0.lock().unwrap().take() {
            requested.send(()).unwrap();
        }
        ResponseTemplate::new(200).set_delay(Duration::from_secs(3600))
    }
}

impl SilentServer {
    async fn start() -> Self {
        let (received, requested) = oneshot::channel();
        let server = MockServer::start().await;
        Mock::given(matchers::method("POST"))
            .and(matchers::path("/v1/systemone"))
            .respond_with(NeverAnswer(Mutex::new(Some(received))))
            .expect(1)
            .mount(&server)
            .await;

        let config = TypeSafeClientConfig::new("test-key")
            .with_base_url(server.uri())
            .with_timeout(CLIENT_TIMEOUT);
        Self {
            client: TypeSafeClient::from_config(config).unwrap(),
            _server: server,
            requested,
        }
    }

    /// Runs `work` up to its request, then lets the client's time run out.
    async fn time_out<T>(self, work: impl Future<Output = T>) -> T {
        let started = Instant::now();
        let expire = async {
            self.requested.await.unwrap();
            pass(CLIENT_TIMEOUT).await;
        };

        let (output, ()) = timeout(2 * WATCHDOG, async { tokio::join!(work, expire) })
            .await
            .expect("the client never gave up");
        assert!(started.elapsed() >= CLIENT_TIMEOUT);
        output
    }
}
