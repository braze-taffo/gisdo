//! dispatch 路由端到端覆盖：HTTP RPC 与桌面 Tauri 命令共用此入口，
//! 参数命名与前端 camelCase 契约在这里锁定。

use std::path::PathBuf;
use std::sync::Arc;

use gisdo_service::Backend;
use gisdo_storage::Database;
use gisdo_worker_client::WorkerSupervisor;
use serde_json::json;

async fn backend() -> Arc<Backend> {
    let database = Database::open_memory().expect("database");
    let workers = Arc::new(WorkerSupervisor::new(Vec::new()));
    let registry = Arc::new(Backend::load_registry().expect("registry"));
    Backend::new(database, workers, registry, PathBuf::from("."))
}

#[tokio::test]
async fn dispatch_roundtrips_projects_conversations_and_tasks() {
    let backend = backend().await;

    let boot = Backend::dispatch(&backend, "bootstrap", json!({}))
        .await
        .unwrap();
    assert_eq!(boot["settings"]["language"], json!("zh"));
    assert!(boot["projects"].as_array().unwrap().is_empty());
    assert!(
        boot["tool_count"].as_u64().unwrap() > 500,
        "内置工具清单应随包加载"
    );

    let project = Backend::dispatch(
        &backend,
        "create_project",
        json!({"name": "  广州   建筑 ", "projectDir": "E:/GIS/gz", "mapOutputDir": "E:/GIS/gz/outs"}),
    )
    .await
    .unwrap();
    // 标题清洗：压缩空白；路径反斜杠化由前端负责，这里原样保存。
    assert_eq!(project["name"], json!("广州 建筑"));
    let project_id = project["id"].as_str().unwrap().to_owned();

    let projects = Backend::dispatch(&backend, "list_projects", json!({}))
        .await
        .unwrap();
    assert_eq!(projects.as_array().unwrap().len(), 1);

    let conversation = Backend::dispatch(
        &backend,
        "create_conversation",
        json!({"projectId": project_id, "title": null}),
    )
    .await
    .unwrap();
    assert_eq!(conversation["title"], json!("新对话"));
    let conversation_id = conversation["id"].as_str().unwrap().to_owned();

    let renamed = Backend::dispatch(
        &backend,
        "rename_conversation",
        json!({"projectId": project_id, "conversationId": conversation_id, "title": "裁剪与校验"}),
    )
    .await
    .unwrap();
    assert_eq!(renamed["title"], json!("裁剪与校验"));

    let messages = Backend::dispatch(
        &backend,
        "list_messages",
        json!({"conversationId": conversation_id}),
    )
    .await
    .unwrap();
    assert!(messages.as_array().unwrap().is_empty());

    // Pro 插件现场注入：set 覆盖式存储，get 原样读回。
    assert!(
        Backend::dispatch(&backend, "get_pro_context", json!({}))
            .await
            .unwrap()
            .is_null()
    );
    let inventory = json!({"map": "地图", "layers": [
        {"name": "建筑", "uri": "C:/data/buildings.gdb/建筑", "selection": 37}
    ]});
    Backend::dispatch(&backend, "set_pro_context", json!({"inventory": inventory}))
        .await
        .unwrap();
    let stored = Backend::dispatch(&backend, "get_pro_context", json!({}))
        .await
        .unwrap();
    assert_eq!(stored, inventory);
    // 覆盖语义：第二次 set 替换第一次。
    let next = json!({"map": "另一张图", "layers": []});
    Backend::dispatch(&backend, "set_pro_context", json!({"inventory": next}))
        .await
        .unwrap();
    assert_eq!(
        Backend::dispatch(&backend, "get_pro_context", json!({}))
            .await
            .unwrap(),
        next
    );

    // 未配置 LLM 时任务被明确拒绝，而不是静默失败。
    let error = Backend::dispatch(
        &backend,
        "start_task",
        json!({"conversationId": conversation_id, "goal": "裁剪建筑"}),
    )
    .await
    .unwrap_err();
    assert!(error.contains("LLM 尚未配置"), "实际错误：{error}");

    let missing = Backend::dispatch(&backend, "cancel_task", json!({"taskId": uuid()}))
        .await
        .unwrap_err();
    assert!(missing.contains("任务不存在"), "实际错误：{missing}");

    let unknown = Backend::dispatch(&backend, "no_such_command", json!({}))
        .await
        .unwrap_err();
    assert!(unknown.contains("未知命令"), "实际错误：{unknown}");

    // 归档、恢复与删除会话/项目。
    let archived_conv = Backend::dispatch(
        &backend,
        "archive_conversation",
        json!({"projectId": project_id, "conversationId": conversation_id, "archived": true}),
    )
    .await
    .unwrap();
    assert_eq!(archived_conv["archived"], json!(true));

    let archived_proj = Backend::dispatch(
        &backend,
        "archive_project",
        json!({"projectId": project_id, "archived": true}),
    )
    .await
    .unwrap();
    assert_eq!(archived_proj["archived"], json!(true));

    Backend::dispatch(
        &backend,
        "delete_conversation",
        json!({"conversationId": conversation_id}),
    )
    .await
    .unwrap();
    let convs_after = Backend::dispatch(
        &backend,
        "list_conversations",
        json!({"projectId": project_id}),
    )
    .await
    .unwrap();
    assert!(convs_after.as_array().unwrap().is_empty());

    Backend::dispatch(&backend, "delete_project", json!({"projectId": project_id}))
        .await
        .unwrap();
    let projs_after = Backend::dispatch(&backend, "list_projects", json!({}))
        .await
        .unwrap();
    assert!(projs_after.as_array().unwrap().is_empty());
}

#[tokio::test]
async fn dispatch_settings_roundtrip_without_credentials() {
    let backend = backend().await;
    let settings = Backend::dispatch(&backend, "get_settings", json!({}))
        .await
        .unwrap();
    assert_eq!(settings["execution_engine"], json!("worker"));

    let updated = Backend::dispatch(
        &backend,
        "set_execution_engine",
        json!({"engine": "legacy"}),
    )
    .await
    .unwrap();
    assert_eq!(updated["execution_engine"], json!("legacy"));

    // save_settings：api_key 为空时不触碰凭据库，ai_enabled=false 不建编排器。
    let mut input = settings;
    input["ai_enabled"] = json!(false);
    let saved = Backend::dispatch(
        &backend,
        "save_settings",
        json!({"input": {"settings": input, "api_key": null}}),
    )
    .await
    .unwrap();
    assert_eq!(saved["ai_enabled"], json!(false));

    let task = Backend::dispatch(&backend, "get_task", json!({"taskId": uuid()}))
        .await
        .unwrap();
    assert!(task.is_null());
}

fn uuid() -> String {
    uuid::Uuid::new_v4().to_string()
}
