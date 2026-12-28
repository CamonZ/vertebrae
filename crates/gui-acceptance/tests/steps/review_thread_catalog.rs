use crate::GuiWorld;
use cucumber::{then, when};
use fantoccini::{Client, ClientBuilder, Locator};
use serde_json::{Value, json};
use std::{fs, path::Path, time::Duration};
use tokio::{net::TcpListener, process::Command, time::sleep};
use uuid::Uuid;

const TIMEOUT: Duration = Duration::from_secs(15);

async fn ipc(client: &Client, command: &str, args: Value) -> Value {
    let reply = ipc_reply(client, command, args).await;
    assert!(reply.get("error").is_none(), "{command} failed: {reply}");
    reply["data"].clone()
}

async fn ipc_reply(client: &Client, command: &str, args: Value) -> Value {
    client
        .execute_async(
            r#"
            const [command, args, done] = arguments;
            const localOps = {
              get_websocket_status: () =>
                import("/src/localServerClient.ts").then(({ localServerRpc }) =>
                  localServerRpc("realtime_status").then(r =>
                    typeof r?.status === "string" ? r.status : (r?.connected ? "connected" : "disconnected")
                  )
                ),
              select_peer_project: async () => {
                const { localServerRpc } = await import("/src/localServerClient.ts");
                const projects = await localServerRpc("list_projects");
                const project = projects.find(p => p.slug === args.slug);
                return localServerRpc("set_current_project", { project_id: project.project_id });
              },
              load_local_chat_session_index: () =>
                import("/src/localServerClient.ts").then(({ localServerRpc }) =>
                  localServerRpc("load_local_chat_session_index")
                ),
              save_local_chat_session_index: () =>
                import("/src/localServerClient.ts").then(({ localServerRpc }) =>
                  localServerRpc("save_local_chat_session_index", args)
                ),
              list_review_threads: () =>
                import("/src/localServerClient.ts").then(({ localServerRpc }) =>
                  localServerRpc("list_review_threads", { project_id: args.projectId })
                ),
              tombstone_review_thread: () =>
                import("/src/localServerClient.ts").then(({ localServerRpc }) =>
                  localServerRpc("tombstone_review_thread", {
                    project_id: args.projectId,
                    thread_id: args.threadId,
                  })
                ),
              capture_review_anchor: () =>
                import("/src/localServerClient.ts").then(({ localServerRpc }) =>
                  localServerRpc("capture_review_anchor", { request: args.request })
                ),
              map_review_threads: () =>
                import("/src/localServerClient.ts").then(({ localServerRpc }) =>
                  localServerRpc("map_review_threads", {
                    worktree: args.worktree,
                    threads: args.threads,
                  })
                ),
              read_review_anchor: () =>
                import("/src/localServerClient.ts").then(({ localServerRpc }) =>
                  localServerRpc("read_review_anchor", {
                    worktree: args.worktree,
                    thread_id: args.threadId,
                    range: args.range,
                  })
                ),
              load_local_chat_annotations: () =>
                import("/src/localServerClient.ts").then(({ localServerRpc }) =>
                  localServerRpc("load_local_chat_annotations", { session_id: args.sessionId })
                ),
            };
            const call = localOps[command]
              ? localOps[command]()
              : window.__TAURI_INTERNALS__.invoke(command, args);
            call
              .then(data => done({data}))
              .catch(error => {
                const message = error instanceof Error ? error.message : String(error);
                if (command === "capture_review_anchor" || command === "read_review_anchor") {
                  done({ error: message });
                } else {
                  done({ error: { message } });
                }
              });
            "#,
            vec![json!(command), args],
        )
        .await
        .unwrap()
}

async fn save_chat(client: &Client, id: &str, project_path: &Path) {
    ipc(
        client,
        "save_local_chat_session_index",
        json!({"input": {"changedIds": [id], "sessions": [{
            "id": id, "label": id, "harness": "claude", "projectPath": project_path,
            "titleUserMessageCount": 0, "messageCount": 1, "lifecycle": "idle", "status": "open",
            "createdAt": "2026-11-01T00:00:00Z", "updatedAt": "2026-11-01T00:00:00Z"
        }]}}),
    )
    .await;
}

async fn delete_chat(client: &Client, id: &str) {
    ipc(
        client,
        "save_local_chat_session_index",
        json!({"input": {"sessions": [], "deletedIds": [id]}}),
    )
    .await;
}

async fn threads(client: &Client, project: &str) -> Value {
    ipc(client, "list_review_threads", json!({"projectId": project})).await
}

fn data_dir(home: &Path) -> std::path::PathBuf {
    home.join(".local/share/vertebrae")
}

fn peer_home() -> tempfile::TempDir {
    let home = tempfile::tempdir().unwrap();
    let original = std::path::PathBuf::from(std::env::var_os("HOME").unwrap());
    let config = vertebrae_sacrum_client::config_path().unwrap();
    let isolated_config = home.path().join(".config/vertebrae");
    fs::create_dir_all(&isolated_config).unwrap();
    fs::copy(&config, isolated_config.join("config.toml")).unwrap();
    let enrollment = std::env::var_os("GUI_ACCEPTANCE_DESKTOP_CONFIG")
        .map(std::path::PathBuf::from)
        .map_or_else(
            || config.with_file_name("daemon.toml"),
            |dir| dir.join("daemon.toml"),
        );
    if enrollment.is_file() {
        fs::copy(enrollment, isolated_config.join("daemon.toml")).unwrap();
    }

    let bin = home.path().join(".local/bin");
    fs::create_dir_all(&bin).unwrap();
    for name in ["vtb", "vtb-daemon", "vtb-gate"] {
        std::os::unix::fs::symlink(original.join(".local/bin").join(name), bin.join(name)).unwrap();
    }
    let data = data_dir(home.path());
    fs::create_dir_all(&data).unwrap();
    // Scope both GUI processes to the same installation while retaining separate caches.
    fs::copy(
        data_dir(&original).join("chat-installation-id"),
        data.join("chat-installation-id"),
    )
    .unwrap();
    home
}

async fn peer_client(address: &str, slug: &str) -> Client {
    let options = json!({
        "tauri:options": {
            "application": std::env::var("GUI_BINARY").unwrap_or_else(|_| gui_acceptance::GUI_BINARY.into())
        }
    });
    let client = ClientBuilder::native()
        .capabilities(options.as_object().unwrap().clone())
        .connect(address)
        .await
        .expect("launch isolated review catalog GUI");
    gui_acceptance::wait_for_js(
        &client,
        "peer shell ready",
        "return !!window.__TAURI_INTERNALS__ && document.readyState === 'complete';",
        vec![],
        TIMEOUT,
    )
    .await;
    ipc(&client, "select_peer_project", json!({"slug":slug})).await;
    client
        .goto(&gui_acceptance::tauri_base_url())
        .await
        .unwrap();
    gui_acceptance::open_tasks_from_landing(&client, Some(slug)).await;
    client
}

async fn peer_driver(home: &Path, backend: &str) -> (tokio::process::Child, String) {
    let port = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let native = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = port.local_addr().unwrap();
    let native_port = native.local_addr().unwrap().port();
    drop((port, native));

    let driver = Command::new("tauri-driver")
        .args([
            "--port",
            &address.port().to_string(),
            "--native-port",
            &native_port.to_string(),
        ])
        .env("HOME", home)
        .env("XDG_CONFIG_HOME", home.join(".config"))
        .env("XDG_DATA_HOME", home.join(".local/share"))
        .env("XDG_CACHE_HOME", home.join(".cache"))
        .env("VTB_URL", backend)
        .kill_on_drop(true)
        .spawn()
        .expect("start a second tauri-driver");

    tokio::time::timeout(TIMEOUT, async {
        while tokio::net::TcpStream::connect(address).await.is_err() {
            sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("second tauri-driver became reachable");
    (driver, format!("http://{address}"))
}

async fn listen_to_threads(client: &Client) {
    let ready = client
        .execute_async(
            r#"
            const done = arguments[0];
            window.reviewCatalogEvents = [];
            import("/src/bindings.ts")
              .then(({ events }) =>
                events.reviewThreadChanged.listen(message => window.reviewCatalogEvents.push(message.payload)))
              .then(() => done(true), () => done(false));
            "#,
            vec![],
        )
        .await
        .unwrap();
    assert_eq!(ready, json!(true));

    gui_acceptance::wait_until("peer WebSocket", TIMEOUT, || async {
        Ok(ipc(client, "get_websocket_status", json!({})).await == "connected")
    })
    .await
    .unwrap();
}

async fn expect_thread_deleted(client: &Client, project: &str, id: Uuid) {
    gui_acceptance::wait_for_js(
        client,
        &format!("deletion event for review thread {id}"),
        r#"return window.reviewCatalogEvents.some(event => event.projectId === arguments[0]
            && event.threadId === arguments[1] && event.thread === null);"#,
        vec![json!(project), json!(id)],
        TIMEOUT,
    )
    .await;
}

#[then("deleting the main chat removes the discussion in both GUI processes")]
async fn cascade_updates_open_changes(world: &mut GuiWorld) {
    let primary = world.webdriver.as_ref().unwrap().lock().await;
    let project = world.project_id.as_deref().unwrap();
    let slug = world.project_slug.as_deref().unwrap();
    let rows = threads(&primary, project).await;
    let row = &rows.as_array().unwrap()[0];
    let parent = row["payload"]["parentChatId"].as_str().unwrap();
    let thread = Uuid::parse_str(row["threadId"].as_str().unwrap()).unwrap();

    // Give the peer the same machine-local checkout and conversation bindings,
    // while keeping its catalog and runtime separate from the primary process.
    let home = peer_home();
    let source = std::path::PathBuf::from(std::env::var_os("HOME").unwrap());
    let (scope, snapshot) = account_catalog(&source);
    let peer_store = vertebrae_chat_runtime::store::LocalChatStore::open(
        data_dir(home.path()).join("local-chat.db"),
    )
    .unwrap();
    peer_store.save_catalog_document(&scope, &snapshot).unwrap();
    drop(peer_store);
    let (_driver, address) = peer_driver(home.path(), &world.env["VTB_URL"]).await;
    let peer = peer_client(&address, slug).await;
    listen_to_threads(&peer).await;
    ipc(&peer, "load_local_chat_session_index", json!({})).await;
    let peer_rows = threads(&peer, project).await;
    assert_eq!(
        peer_rows, rows,
        "the peer has the captured anchor and checkout"
    );
    gui_acceptance::click_when_ready(
        &peer,
        Locator::Css("[data-testid='local-chat-launcher']"),
        "open the peer conversation pane",
    )
    .await;
    if peer
        .find(Locator::Css("[data-testid='local-chat-history-drawer']"))
        .await
        .is_err()
    {
        gui_acceptance::click_pane_action(
            &peer,
            gui_acceptance::CHAT_HISTORY_ACTION,
            "open the peer chat history",
        )
        .await;
    }
    gui_acceptance::click_when_ready(
        &peer,
        Locator::Css("[data-testid='local-chat-history-drawer'] .hc-mini-history-open"),
        "open the saved parent conversation in the peer",
    )
    .await;
    gui_acceptance::click_pane_action(
        &peer,
        "[data-testid=local-chat-view-changes]",
        "open Changes in the second GUI",
    )
    .await;
    gui_acceptance::wait_until("the peer Changes view displays the saved discussion", TIMEOUT, || async {
        let panel = peer.execute(
            r#"const panel = document.querySelector('[data-chat-area="changes"]');
               const marker = document.querySelector('[aria-label="Reopen selection discussion"]');
               return { visible: !!panel && !!marker,
                        contents: document.querySelector('[data-testid="local-chat-window"]')?.innerText.slice(0, 600) };"#,
            vec![],
        ).await.map_err(|error| error.to_string())?;
        if panel["visible"] == true {
            Ok(true)
        } else {
            Err(panel.to_string())
        }
    }).await.unwrap();

    delete_chat(&primary, parent).await;
    expect_thread_deleted(&peer, project, thread).await;
    for client in [&*primary, &peer] {
        gui_acceptance::wait_for_js(
            client, "the cascade removed the open discussion",
            r#"return !document.querySelector('[data-testid="selection-mini-thread"], [aria-label="Reopen selection discussion"]');"#,
            vec![], TIMEOUT,
        ).await;
    }
    peer.close().await.unwrap();
}

fn account_catalog(home: &Path) -> (String, Value) {
    let db = rusqlite::Connection::open_with_flags(
        data_dir(home).join("local-chat.db"),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .unwrap();
    let (scope, raw):(String,String) = db.query_row(
        "SELECT sidecar_key,value_json FROM catalog_sidecars WHERE kind='catalog_document' AND length(sidecar_key)=64 AND sidecar_key NOT GLOB '*[^0-9a-fA-F]*'",
        [],|row|Ok((row.get(0)?,row.get(1)?))
    ).expect("account catalog exists");
    (scope, serde_json::from_str(&raw).unwrap())
}

async fn anchor_git(path: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .args([
            "-c",
            "user.name=Review fixture",
            "-c",
            "user.email=review@example.test",
        ])
        .args(args)
        .current_dir(path)
        .output()
        .await
        .unwrap();
    assert!(
        output.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

fn anchor_args(path: &Path, thread: Uuid, parent: Option<&str>) -> Value {
    json!({
        "worktree": path,
        "threadId": thread,
        "location": {
            "path": "selection.ts",
            "side": "RIGHT",
            "source": {"kind": "worktree", "commit": null}
        },
        "range": {"startLine": 2, "line": 2},
        "subject": {"kind": "selection", "selectedText": "const selected = 42;"},
        "parent": parent.map(|chat| json!({"chatId": chat, "projectPath": path}))
    })
}

async fn capture_anchor(client: &Client, args: Value) -> Value {
    ipc(client, "capture_review_anchor", json!({"request": args})).await
}

async fn assert_anchor_position(client: &Client, capture: &Value, blob: &Value, line: Option<u32>) {
    let expected_status = if line.is_some() { "open" } else { "outdated" };
    let args = json!({
        "worktree": capture["worktree"],
        "threads": [{
            "threadId": capture["threadId"],
            "originalBlobId": blob,
            "location": capture["location"],
            "range": capture["range"]
        }]
    });
    let expected = json!([{
        "threadId": capture["threadId"],
        "status": expected_status,
        "startLine": line,
        "line": line
    }]);
    assert_eq!(
        ipc(client, "map_review_threads", args.clone()).await,
        expected
    );
    assert_eq!(ipc(client, "map_review_threads", args).await, expected);
}

#[when("a review anchor encounters working-tree edits, commits, a branch switch and a rebase")]
async fn git_anchor_mapping(world: &mut GuiWorld) {
    let client = world.webdriver.as_ref().unwrap().lock().await;
    let path = world.temp_dir.as_deref().unwrap();
    let parent = format!("anchor-{}", Uuid::new_v4());
    save_chat(&client, &parent, path).await;
    let thread = Uuid::new_v4();
    let capture = anchor_args(path, thread, Some(&parent));
    let status = anchor_git(path, &["status", "--porcelain"]).await;
    let staged = anchor_git(path, &["diff", "--cached"]).await;
    let anchor = capture_anchor(&client, capture.clone()).await;
    // The capture returns the lines it kept.
    assert_eq!(
        anchor["code"].as_str().map(str::trim_end),
        Some("const selected = 42;")
    );
    assert_anchor_position(&client, &capture, &anchor["originalBlobId"], Some(2)).await;
    assert_eq!(anchor_git(path, &["status", "--porcelain"]).await, status);
    assert_eq!(anchor_git(path, &["diff", "--cached"]).await, staged);
    let blob = &anchor["originalBlobId"];
    let reference = format!("refs/vertebrae/threads/{thread}");
    assert_eq!(
        anchor_git(path, &["rev-parse", &reference]).await,
        blob.as_str().unwrap()
    );

    let original = fs::read_to_string(path.join("selection.ts")).unwrap();
    fs::write(path.join("selection.ts"), format!("// shifted\n{original}")).unwrap();
    assert_anchor_position(&client, &capture, blob, Some(3)).await;

    anchor_git(path, &["switch", "-c", "shifted"]).await;
    anchor_git(path, &["add", "selection.ts"]).await;
    anchor_git(path, &["commit", "-m", "shift the selection"]).await;
    assert_anchor_position(&client, &capture, blob, Some(3)).await;

    anchor_git(path, &["switch", "main"]).await;
    assert_anchor_position(&client, &capture, blob, None).await;
    fs::write(path.join("other"), "new baseline\n").unwrap();
    anchor_git(path, &["add", "other"]).await;
    anchor_git(path, &["commit", "-m", "new baseline"]).await;
    anchor_git(path, &["switch", "shifted"]).await;
    assert_anchor_position(&client, &capture, blob, Some(3)).await;
    anchor_git(path, &["rebase", "main"]).await;
    assert_anchor_position(&client, &capture, blob, Some(3)).await;

    fs::write(path.join("selection.ts"), original.replace("42", "43")).unwrap();
    assert_anchor_position(&client, &capture, blob, None).await;
    anchor_git(path, &["gc", "--prune=now"]).await;
    assert_eq!(
        ipc(
            &client,
            "read_review_anchor",
            json!({
                "worktree": path,
                "threadId": thread,
                "range": capture["range"]
            })
        )
        .await,
        "const selected = 42;\n"
    );
    let project = world.project_id.as_deref().unwrap();
    ipc(
        &client,
        "tombstone_review_thread",
        json!({"projectId": project, "threadId": thread}),
    )
    .await;
    assert!(
        anchor_git(path, &["for-each-ref", &reference])
            .await
            .is_empty()
    );

    // The parent stays in the project while the second anchor is captured
    // in a nested Git repository with a different object database.
    let nested = path.join("nested-anchor-repo");
    fs::create_dir(&nested).unwrap();
    anchor_git(&nested, &["init", "-b", "main"]).await;
    anchor_git(
        &nested,
        &["commit", "--allow-empty", "-m", "nested baseline"],
    )
    .await;
    fs::write(nested.join("selection.ts"), original).unwrap();
    let thread = Uuid::new_v4();
    let mut nested_capture = anchor_args(path, thread, Some(&parent));
    nested_capture["worktree"] = json!(nested);
    capture_anchor(&client, nested_capture).await;
    assert!(
        !anchor_git(&nested, &["for-each-ref", "refs/vertebrae/threads"])
            .await
            .is_empty()
    );
    delete_chat(&client, &parent).await;
}

#[cucumber::then("acknowledged review thread deletes release their Git refs")]
async fn review_anchor_cascade_released(world: &mut GuiWorld) {
    let path = world
        .temp_dir
        .as_deref()
        .unwrap()
        .join("nested-anchor-repo");
    gui_acceptance::wait_until(
        "cascade removes retained review anchors",
        TIMEOUT,
        || async {
            Ok(
                anchor_git(&path, &["for-each-ref", "refs/vertebrae/threads"])
                    .await
                    .is_empty(),
            )
        },
    )
    .await
    .unwrap();
}

#[when("review anchors are requested before and after the first Git commit")]
async fn review_anchor_requires_head(world: &mut GuiWorld) {
    let client = world.webdriver.as_ref().unwrap().lock().await;
    let path = world.temp_dir.as_deref().unwrap();
    let project = world.project_id.as_deref().unwrap();
    let parent = format!("anchor-{}", Uuid::new_v4());
    save_chat(&client, &parent, path).await;
    let thread = Uuid::new_v4();
    let args = anchor_args(path, thread, Some(&parent));
    fs::write(
        path.join("selection.ts"),
        "const first = 1;\nconst selected = 42;\n",
    )
    .unwrap();
    assert_eq!(
        ipc_reply(&client, "capture_review_anchor", json!({"request": &args})).await["error"],
        "not_repository"
    );

    assert_eq!(threads(&client, project).await, json!([]));
    anchor_git(path, &["init", "-b", "main"]).await;
    assert_eq!(
        ipc_reply(&client, "capture_review_anchor", json!({"request": &args})).await["error"],
        "unborn_head"
    );
    assert!(
        anchor_git(path, &["for-each-ref", "refs/vertebrae/threads"])
            .await
            .is_empty()
    );
    assert!(
        anchor_git(path, &["cat-file", "--batch-all-objects", "--batch-check"])
            .await
            .is_empty()
    );

    assert_eq!(threads(&client, project).await, json!([]));
    let sessions = ipc(&client, "load_local_chat_session_index", json!({})).await;
    assert!(
        sessions
            .as_array()
            .unwrap()
            .iter()
            .any(|session| session["id"] == parent)
    );
    anchor_git(path, &["commit", "--allow-empty", "-m", "first commit"]).await;
    let anchor = capture_anchor(&client, args).await;
    assert!(anchor["originalBlobId"].is_string());
    assert_eq!(
        threads(&client, project).await[0]["threadId"],
        json!(thread)
    );
}
