//! Drives every hub tool through a real MCP client.

#![allow(clippy::unwrap_used)]

mod common;

use common::{project, writer};
use pitcrew::mcp::HubServer;
use rmcp::model::CallToolRequestParams;
use rmcp::service::RunningService;
use rmcp::{RoleClient, ServiceExt};
use serde_json::{Value, json};

async fn call(
    client: &RunningService<RoleClient, ()>,
    tool: &'static str,
    args: Value,
) -> (bool, String) {
    let params = CallToolRequestParams::new(tool).with_arguments(args.as_object().unwrap().clone());
    let result = client.call_tool(params).await.unwrap();
    let text = result
        .content
        .first()
        .and_then(|c| c.as_text())
        .unwrap()
        .text
        .clone();
    (result.is_error == Some(true), text)
}

async fn ok(client: &RunningService<RoleClient, ()>, tool: &'static str, args: Value) -> Value {
    let (failed, text) = call(client, tool, args).await;
    assert!(!failed, "{tool}: {text}");
    serde_json::from_str(&text).unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_hub_can_run_a_card_from_start_to_merge() {
    let (dir, jobs) = project("", vec![writer("codex")]);
    let (server_side, client_side) = tokio::io::duplex(1 << 20);
    let server = tokio::spawn(async move {
        HubServer::new(jobs)
            .serve(server_side)
            .await
            .unwrap()
            .waiting()
            .await
            .unwrap();
    });
    let client = ().serve(client_side).await.unwrap();

    let mut tools = client.list_all_tools().await.unwrap();
    tools.sort_by(|a, b| a.name.cmp(&b.name));
    let shapes: Vec<Value> = tools
        .iter()
        .map(|t| json!({"name": t.name, "input": t.input_schema}))
        .collect();
    insta::assert_json_snapshot!("hub_tools", shapes);

    let card = serde_json::to_value(common::card("C-1", "git cat-file -e HEAD:out.txt")).unwrap();
    ok(&client, "card_create", card).await;
    let job = ok(
        &client,
        "delegate",
        json!({"card_id": "C-1", "cli": "codex"}),
    )
    .await;
    let id = job["job_id"].clone();
    let waited = ok(&client, "job_wait", json!({"job_id": id, "timeout_s": 30})).await;
    assert_eq!(waited["status"], "succeeded");
    let result = ok(&client, "job_result", json!({"job_id": id})).await;
    assert_eq!(result["summary"], "I created out.txt");
    let diff = ok(&client, "job_diff", json!({"job_id": id, "page": 9})).await;
    assert_eq!(
        (diff["page"].as_u64(), diff["pages"].as_u64()),
        (Some(1), Some(1))
    );
    assert!(diff["diff"].as_str().unwrap().contains("+hello"));
    assert_eq!(
        ok(&client, "job_list", json!({}))
            .await
            .as_array()
            .unwrap()
            .len(),
        1
    );
    ok(&client, "job_apply", json!({"job_id": id})).await;
    assert!(dir.path().join("out.txt").exists());

    // Refusals come back as readable tool errors, not protocol failures.
    let (failed, text) = call(&client, "job_cancel", json!({"job_id": "nonsense"})).await;
    assert!(failed && text.contains("not a job id"), "{text}");

    client.cancel().await.unwrap();
    server.await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_worker_can_look_things_up_and_leave_notes_but_nothing_else() {
    use pitcrew::mcp::WorkerServer;
    let (dir, _jobs) = project("", vec![]);
    let brain = dir.path().join(".pitcrew/brain");
    std::fs::write(brain.join("prd.md"), "Orders are paginated with a cursor.").unwrap();
    let (server_side, client_side) = tokio::io::duplex(1 << 20);
    let root = dir.path().to_path_buf();
    tokio::spawn(async move {
        WorkerServer::new(root)
            .serve(server_side)
            .await
            .unwrap()
            .waiting()
            .await
            .unwrap();
    });
    let client = ().serve(client_side).await.unwrap();

    let mut tools = client.list_all_tools().await.unwrap();
    tools.sort_by(|a, b| a.name.cmp(&b.name));
    let shapes: Vec<Value> = tools
        .iter()
        .map(|t| json!({"name": t.name, "input": t.input_schema}))
        .collect();
    insta::assert_json_snapshot!("worker_tools", shapes);

    let read = ok(&client, "brain_read", json!({"path": "prd.md"})).await;
    assert!(read["text"].as_str().unwrap().contains("cursor"));
    let (failed, text) = call(&client, "brain_read", json!({"path": "../Cargo.toml"})).await;
    assert!(failed, "{text}");

    let found = ok(
        &client,
        "brain_search",
        json!({"query": "cursor pagination"}),
    )
    .await;
    assert_eq!(found[0]["path"], "brain/prd.md");

    let saved = ok(
        &client,
        "note_write",
        json!({"name": "pagination", "text": "Cursors are opaque strings."}),
    )
    .await;
    assert_eq!(saved["saved"], "notes/pagination.md");
    assert_eq!(
        std::fs::read_to_string(brain.join("notes/pagination.md")).unwrap(),
        "Cursors are opaque strings."
    );
    let (failed, _) = call(&client, "note_write", json!({"name": "../x", "text": "no"})).await;
    assert!(failed);
    let (failed, _) = call(
        &client,
        "note_write",
        json!({"name": "big", "text": "x".repeat(20_001)}),
    )
    .await;
    assert!(failed);
}

#[tokio::test(flavor = "multi_thread")]
async fn principals_write_plan_documents_and_group_cards_into_epics() {
    let (dir, jobs) = project("", vec![]);
    let (server_side, client_side) = tokio::io::duplex(1 << 20);
    tokio::spawn(async move {
        HubServer::new(jobs)
            .serve(server_side)
            .await
            .unwrap()
            .waiting()
            .await
            .unwrap();
    });
    let client = ().serve(client_side).await.unwrap();
    let brain = dir.path().join(".pitcrew/brain");

    ok(
        &client,
        "doc_write",
        json!({"path": "prd.md", "text": "# PRD"}),
    )
    .await;
    assert_eq!(
        std::fs::read_to_string(brain.join("prd.md")).unwrap(),
        "# PRD"
    );
    for bad in ["charter.md", "../x.md", "epics/../charter.md"] {
        let (failed, _) = call(&client, "doc_write", json!({"path": bad, "text": "x"})).await;
        assert!(failed, "{bad}");
    }
    assert!(!brain.join("charter.md").exists());

    for id in ["E-1", "E-2"] {
        let card = serde_json::to_value(common::card(id, "git cat-file -e HEAD:out.txt")).unwrap();
        ok(&client, "card_create", card).await;
    }
    let (failed, _) = call(
        &client,
        "epic_create",
        json!({"id": "orders", "title": "Orders", "goal": "g", "card_ids": ["E-1", "nope"]}),
    )
    .await;
    assert!(failed);
    assert!(!brain.join("epics/orders.md").exists(), "all or nothing");

    ok(
        &client,
        "epic_create",
        json!({"id": "orders", "title": "Orders", "goal": "Paginate.", "card_ids": ["E-1", "E-2"]}),
    )
    .await;
    let text = std::fs::read_to_string(brain.join("epics/orders.md")).unwrap();
    assert!(
        text.contains("# Orders") && text.contains("`E-2`"),
        "{text}"
    );
    for id in ["E-1", "E-2"] {
        let card = std::fs::read_to_string(brain.join(format!("cards/{id}.json"))).unwrap();
        assert!(card.contains("\"epic\": \"orders\""), "{card}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn hub_records_connected_client_name_as_delegated_by() {
    use pitcrew_store::JobFilter;
    use rmcp::ClientHandler;
    use rmcp::model::{ClientConfig, Implementation};

    #[derive(Clone, Default)]
    struct NamedClient;

    impl ClientHandler for NamedClient {
        fn get_info(&self) -> ClientConfig {
            let mut info = ClientConfig::default();
            info.client_info = Implementation::new("test-hub", "0.1.0");
            info
        }
    }

    let (_dir, jobs) = project("", vec![writer("codex")]);
    let (server_side, client_side) = tokio::io::duplex(1 << 20);
    let server_jobs = jobs.clone();
    let server = tokio::spawn(async move {
        HubServer::new(server_jobs)
            .serve(server_side)
            .await
            .unwrap()
            .waiting()
            .await
            .unwrap();
    });
    let client = NamedClient.serve(client_side).await.unwrap();

    let card = serde_json::to_value(common::card("C-1", "git cat-file -e HEAD:out.txt")).unwrap();
    let create_params =
        CallToolRequestParams::new("card_create").with_arguments(card.as_object().unwrap().clone());
    let create_res = client.call_tool(create_params).await.unwrap();
    assert_ne!(create_res.is_error, Some(true));

    let delegate_args = json!({"card_id": "C-1", "cli": "codex"});
    let delegate_params = CallToolRequestParams::new("delegate")
        .with_arguments(delegate_args.as_object().unwrap().clone());
    let delegate_res = client.call_tool(delegate_params).await.unwrap();
    assert_ne!(delegate_res.is_error, Some(true));

    let recorded = jobs.list(&JobFilter::default()).unwrap();
    assert_eq!(recorded.len(), 1);
    assert_eq!(recorded[0].delegated_by.as_deref(), Some("test-hub"));

    client.cancel().await.unwrap();
    server.await.unwrap();
}
