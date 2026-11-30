//! gisdo-service：无头服务壳。装配 [`Backend`] 并经 HTTP/WS 暴露，
//! 可同时托管 Web 版前端（dist-web），在普通浏览器里跑完整任务闭环。
//!
//! 用法：gisdo-service [--host 127.0.0.1] [--port 8687] [--db <sqlite>]
//!         [--static <dir>] [--app-root <dir>]
//! 默认数据库与桌面版同一份（AppData）；`--app-root` 用于定位 workers/ 脚本，
//! 缺省取 GISDO_APP_ROOT 环境变量，再缺省为调试构建的仓库根目录。

use std::path::PathBuf;
use std::sync::Arc;

use anyhow::Context;
use directories::UserDirs;
use gisdo_service::http::router;
use gisdo_service::{Backend, worker_configs};
use gisdo_storage::{Database, WindowsCredentialStore};
use gisdo_worker_client::WorkerSupervisor;
use tokio::net::TcpListener;

struct Options {
    host: String,
    port: u16,
    db: Option<PathBuf>,
    static_dir: Option<PathBuf>,
    token: Option<String>,
    app_root: PathBuf,
}

fn parse_options() -> Options {
    let mut host = "127.0.0.1".into();
    let mut port: u16 = 8687;
    let mut db: Option<PathBuf> = None;
    let mut static_dir: Option<PathBuf> = None;
    let mut token: Option<String> = None;
    let mut app_root_arg: Option<PathBuf> = None;
    let mut args = std::env::args().skip(1);
    while let Some(flag) = args.next() {
        let mut value = || args.next().unwrap_or_else(|| panic!("缺少 {flag} 的值"));
        match flag.as_str() {
            "--host" => host = value(),
            "--port" => {
                port = value()
                    .parse()
                    .unwrap_or_else(|_| panic!("--port 需要数字"))
            }
            "--db" => db = Some(value().into()),
            "--static" => static_dir = Some(value().into()),
            "--token" => token = Some(value()),
            "--app-root" => app_root_arg = Some(value().into()),
            other => panic!("未知参数：{other}"),
        }
    }
    // app_root 决定 workers/*.py 的定位；显式参数 > 环境变量 > 调试构建仓库根。
    let app_root = app_root_arg
        .or_else(|| std::env::var_os("GISDO_APP_ROOT").map(PathBuf::from))
        .unwrap_or_else(|| {
            if cfg!(debug_assertions) {
                PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                    .parent()
                    .and_then(|crates| crates.parent())
                    .expect("repo root")
                    .to_owned()
            } else {
                std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
            }
        });
    Options {
        host,
        port,
        db,
        static_dir,
        token,
        app_root,
    }
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .init();
    let options = parse_options();
    let mut database = match &options.db {
        Some(path) => {
            Database::open(path).with_context(|| format!("打开数据库 {}", path.display()))?
        }
        None => {
            let path = gisdo_storage::database_path()?;
            tracing::info!("使用默认数据库 {}", path.display());
            Database::open_default()?
        }
    };
    // 仅在使用默认数据库时执行旧版 ~/.gisdo 迁移；显式指定 --db 的测试/独立实例
    // 不应导入旧版配置或触碰全局系统凭据。
    if options.db.is_none()
        && let Some(user_dirs) = UserDirs::new()
    {
        let legacy_root = user_dirs.home_dir().join(".gisdo");
        if legacy_root.is_dir()
            && let Err(error) = database.import_legacy(&legacy_root, &WindowsCredentialStore)
        {
            tracing::warn!(%error, "legacy import skipped");
        }
    }
    let settings = database.load_settings()?;
    let registry = Arc::new(Backend::load_registry().expect("工具清单加载失败"));
    let workers = Arc::new(WorkerSupervisor::new(worker_configs(
        &settings,
        &options.app_root,
    )));
    workers.set_engine(settings.execution_engine);
    let backend = Backend::new(
        database,
        workers.clone(),
        registry,
        options.app_root.clone(),
    );
    backend.start();
    let warm = backend.clone();
    let warm_workers = workers.clone();
    tokio::spawn(async move {
        let settings = match warm.database.lock().await.load_settings() {
            Ok(value) => value,
            Err(error) => {
                tracing::error!(%error);
                return;
            }
        };
        // 先初始化编排器，避免 Worker 预热期间调用 start_task 误报 "LLM 尚未配置"。
        if let Err(error) = Backend::rebuild_orchestrator(&warm, &settings).await {
            tracing::warn!(%error, "LLM orchestrator unavailable");
        }
        tokio::spawn(async move {
            warm_workers.prewarm().await;
        });
    });
    let static_dir = options
        .static_dir
        .filter(|dir| dir.is_dir())
        .inspect(|dir| tracing::info!("托管静态前端 {}", dir.display()))
        .or_else(|| {
            tracing::info!("未配置 --static；仅提供 API 与事件流");
            None
        });
    if options.token.is_some() {
        tracing::info!("已启用 token 鉴权：/api/invoke 需 Bearer 头，/ws 需 ?token=");
    }
    let app = router(backend, static_dir, options.token);
    let addr = format!("{}:{}", options.host, options.port);
    let listener = TcpListener::bind(&addr)
        .await
        .with_context(|| format!("监听 {addr}"))?;
    tracing::info!("gisdo-service 已就绪：http://{addr}（API /api/invoke · 事件 /ws）");
    axum::serve(listener, app).await.context("服务异常退出")?;
    Ok(())
}
