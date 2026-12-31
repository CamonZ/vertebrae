//! The part of Sacrum that enrolls daemons, with its rules for accounts,
//! one-time credentials and location bindings (`docs/daemon-lifecycle.md` there).

use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::sync::oneshot;
use uuid::Uuid;
use wiremock::matchers::method;
use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};

#[derive(Clone, Debug, PartialEq)]
pub struct FakeDaemon {
    pub id: Uuid,
    pub account: String,
    pub name: String,
    pub location: Option<Uuid>,
    /// The unused one-time credential.
    bootstrap: Option<String>,
    /// The access token issued last, until the owner rotates.
    pub access: Option<String>,
}

/// How the next credential exchange goes wrong.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Fault {
    Unavailable,
    ReplyLost,
}

/// The operations of a registration that wait for the backend.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Operation {
    List,
    Create,
    Rotate,
    Exchange,
    Unregister,
}

impl Operation {
    pub const ALL: [Self; 5] = [
        Self::List,
        Self::Create,
        Self::Rotate,
        Self::Exchange,
        Self::Unregister,
    ];

    fn of(request: &Request, body: &Value) -> Self {
        if request.url.path() == "/api/daemon/exchange" {
            return Self::Exchange;
        }

        let query = body["query"].as_str().unwrap();
        match query {
            _ if query.contains("mutation CreateDaemon") => Self::Create,
            _ if query.contains("mutation RotateDaemonCredentials") => Self::Rotate,
            _ if query.contains("mutation UnregisterDaemon") => Self::Unregister,
            _ => Self::List,
        }
    }
}

/// A request that gets no answer, whether or not it takes effect.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Stall {
    pub operation: Operation,
    pub applied: bool,
}

#[derive(Default)]
struct State {
    daemons: Vec<FakeDaemon>,
    fault: Option<Fault>,
    stall: Option<(Stall, oneshot::Sender<()>)>,
    without_locations: bool,
}

pub struct FakeSacrum {
    server: MockServer,
    state: Arc<Mutex<State>>,
}

impl FakeSacrum {
    pub async fn start() -> Self {
        let server = MockServer::start().await;
        let state = Arc::new(Mutex::new(State::default()));
        Mock::given(method("POST"))
            .respond_with(Responder(Arc::clone(&state)))
            .mount(&server)
            .await;
        Self { server, state }
    }

    pub fn url(&self) -> String {
        self.server.uri()
    }

    pub fn daemons(&self, account: &str) -> Vec<FakeDaemon> {
        let state = self.state.lock().unwrap();
        let owned = state
            .daemons
            .iter()
            .filter(|daemon| daemon.account == account);
        owned.cloned().collect()
    }

    /// Add a daemon that has a one-time credential to enroll with.
    pub fn issue(&self, account: &str, name: &str) -> (Uuid, String) {
        let mut state = self.state.lock().unwrap();
        let daemon = state.create(account, name);
        (daemon.id, daemon.bootstrap.clone().unwrap())
    }

    pub fn fail_next_exchange(&self, fault: Fault) {
        self.state.lock().unwrap().fault = Some(fault);
    }

    /// Withhold the next answer to an operation. The receiver resolves when the
    /// request arrives.
    pub fn stall_next(&self, stall: Stall) -> oneshot::Receiver<()> {
        let (arrived, arrival) = oneshot::channel();
        self.state.lock().unwrap().stall = Some((stall, arrived));
        arrival
    }

    pub fn support_locations(&self, supported: bool) {
        self.state.lock().unwrap().without_locations = !supported;
    }

    pub fn unregister_all(&self, account: &str) {
        let mut state = self.state.lock().unwrap();
        state.daemons.retain(|daemon| daemon.account != account);
    }
}

impl State {
    fn create(&mut self, account: &str, name: &str) -> &FakeDaemon {
        self.daemons.push(FakeDaemon {
            id: Uuid::new_v4(),
            account: account.to_string(),
            name: name.to_string(),
            location: None,
            bootstrap: Some(Uuid::new_v4().to_string()),
            access: None,
        });
        self.daemons.last().unwrap()
    }

    fn answer(
        &mut self,
        operation: Operation,
        request: &Request,
        body: &Value,
    ) -> ResponseTemplate {
        if operation == Operation::Exchange {
            return self.exchange(body);
        }

        let authorization = request.headers["authorization"].to_str().unwrap();
        let account = authorization.trim_start_matches("Bearer ");
        ResponseTemplate::new(200).set_body_json(self.graphql(account, body))
    }

    fn graphql(&mut self, account: &str, body: &Value) -> Value {
        let query = body["query"].as_str().unwrap();
        let id = body["variables"]["id"]
            .as_str()
            .and_then(|id| Uuid::parse_str(id).ok());

        if query.contains("location_id") && self.without_locations {
            return error("Cannot query field \"location_id\" on type \"Daemon\".");
        }
        if query.contains("query ListDaemonLocations") || query.contains("query ListDaemonNames") {
            let owned = self.daemons.iter().filter(|d| d.account == account);
            let rows: Vec<Value> = owned
                .map(|d| {
                    let mut row = json!({ "id": d.id, "display_name": d.name });
                    if query.contains("location_id") {
                        row["location_id"] = json!(d.location);
                    }
                    row
                })
                .collect();
            return json!({ "data": { "daemons": rows } });
        }
        if query.contains("mutation CreateDaemon") {
            let name = body["variables"]["name"].as_str().unwrap_or("unnamed");
            let taken = self
                .daemons
                .iter()
                .any(|d| d.account == account && d.name == name);
            if taken {
                return json!({ "errors": [{
                    "message": "name: has already been taken",
                    "path": ["createDaemon"],
                    "field": "name"
                }]});
            }
            let bootstrap = bootstrap(self.create(account, name));
            return json!({ "data": { "createDaemon": bootstrap } });
        }

        let position = self
            .daemons
            .iter()
            .position(|d| d.account == account && Some(d.id) == id);
        let Some(position) = position else {
            return error("daemon not found");
        };
        if query.contains("mutation RotateDaemonCredentials") {
            let daemon = &mut self.daemons[position];
            daemon.bootstrap = Some(Uuid::new_v4().to_string());
            daemon.access = None;
            return json!({ "data": { "rotateDaemonCredentials": bootstrap(daemon) } });
        }
        assert!(query.contains("mutation UnregisterDaemon"), "{query}");
        let removed = self.daemons.remove(position);
        json!({ "data": { "unregisterDaemon": summary(&removed) } })
    }

    fn exchange(&mut self, body: &Value) -> ResponseTemplate {
        let fault = self.fault.take();
        if fault == Some(Fault::Unavailable) {
            return ResponseTemplate::new(503);
        }

        let location = body
            .get("location_id")
            .map(|id| Uuid::parse_str(id.as_str().unwrap()).unwrap());
        if location.is_some() && self.without_locations {
            return ResponseTemplate::new(400).set_body_json(json!({ "error": "invalid_request" }));
        }

        let refused =
            ResponseTemplate::new(401).set_body_json(json!({ "error": "invalid_credentials" }));
        let position = self.daemons.iter().position(|daemon| {
            body["daemon_id"] == json!(daemon.id)
                && daemon.bootstrap.is_some()
                && body["bootstrap_token"] == json!(daemon.bootstrap)
        });
        let Some(position) = position else {
            return refused;
        };
        if let Some(location) = location {
            let account = self.daemons[position].account.clone();
            let bound_elsewhere = self.daemons.iter().enumerate().any(|(other, daemon)| {
                other != position && daemon.account == account && daemon.location == Some(location)
            });
            let daemon = &mut self.daemons[position];
            if bound_elsewhere || daemon.location.is_some_and(|bound| bound != location) {
                return refused;
            }
            daemon.location = Some(location);
        }

        let daemon = &mut self.daemons[position];
        let access = Uuid::new_v4().to_string();
        daemon.bootstrap = None;
        daemon.access = Some(access.clone());
        if fault == Some(Fault::ReplyLost) {
            return ResponseTemplate::new(502);
        }

        let mut reply = json!({
            "daemon_id": daemon.id,
            "access_token": access,
            "access_token_expires_at": "2099-01-01T00:00:00Z",
            "refresh_token": Uuid::new_v4(),
            "refresh_token_expires_at": "2099-01-01T00:00:00Z",
        });
        if let Some(location) = location {
            reply["location_id"] = json!(location);
        }
        ResponseTemplate::new(200).set_body_json(reply)
    }
}

fn error(message: &str) -> Value {
    json!({ "errors": [{ "message": message }] })
}

fn summary(daemon: &FakeDaemon) -> Value {
    json!({
        "id": daemon.id,
        "status": "active",
        "name": daemon.name,
        "display_name": daemon.name,
    })
}

fn bootstrap(daemon: &FakeDaemon) -> Value {
    json!({
        "daemon": summary(daemon),
        "enrollment_token": daemon.bootstrap,
        "expires_at": "2099-01-01T00:00:00Z",
    })
}

struct Responder(Arc<Mutex<State>>);

impl Respond for Responder {
    fn respond(&self, request: &Request) -> ResponseTemplate {
        let mut state = self.0.lock().unwrap();
        let body: Value = request.body_json().unwrap();
        let operation = Operation::of(request, &body);

        let Some((stall, arrived)) = state
            .stall
            .take_if(|(stall, _)| stall.operation == operation)
        else {
            return state.answer(operation, request, &body);
        };

        let withheld = if stall.applied {
            state.answer(operation, request, &body)
        } else {
            ResponseTemplate::new(200)
        };
        arrived.send(()).unwrap();
        withheld.set_delay(Duration::from_secs(3600))
    }
}
