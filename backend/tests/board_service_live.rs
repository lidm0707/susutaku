//! Live-DB test: the agent's board tool path (BoardService::exec) against a
//! real Postgres — the exact path `TOOL: CARD_AGENT` / `TOOL: CARD_IMAGE` /
//! `TOOL: CARD_RUN` take at runtime.

use std::sync::Arc;

use backend::app::board::BoardService;
use backend::domain::{BoardOp, BoardRequest};
use backend::infra::postgres::Store;
use backend::port::outbound::BoardOps;
use task_rs::{NewUser, Role};

const AGENT_NAME: &str = "agent-live-test";
const IMAGE: &str = "debian:stable-slim";
const PASSWORD: &str = "s3cret-password";

fn unique_name(tag: &str) -> String {
    use std::time::{SystemTime, UNIX_EPOCH};
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.subsec_nanos())
        .unwrap_or(0);
    format!("{tag}_{nanos}")
}

fn req(token: &str, op: BoardOp) -> BoardRequest {
    BoardRequest {
        token: Some(token.to_string()),
        op,
    }
}

#[tokio::test]
async fn board_service_card_agent_path_against_live_db() {
    let store = Arc::new(Store::connect(Store::default_url()).await.expect("connect"));

    let username = unique_name("agent_board_user");
    store
        .create_user(&NewUser {
            username: &username,
            password: PASSWORD,
            role: Role::Editor,
        })
        .await
        .expect("create user");
    let token = store
        .login(&username, PASSWORD)
        .await
        .expect("login")
        .expect("token");

    let board = BoardService::new(Arc::clone(&store), None, None, None);

    // Create a card, assign an agent, set an image, run it (fails without an
    // engine — deterministic), and clear the image again.
    let card = board
        .exec(req(
            &token,
            BoardOp::CreateCard {
                project_id: 1,
                title: unique_name("live-card"),
                description: None,
            },
        ))
        .await
        .expect("create card");
    let card_id: i64 = card
        .split_whitespace()
        .find_map(|t| t.trim_end_matches(':').parse().ok())
        .expect("card id in reply");

    let ok = board
        .exec(req(
            &token,
            BoardOp::AssignAgent {
                card_id,
                agent: unique_name(AGENT_NAME),
            },
        ))
        .await
        .expect("assign agent");
    assert!(ok.contains("assigned"));

    let ok = board
        .exec(req(
            &token,
            BoardOp::SetImage {
                card_id,
                image: Some(IMAGE.to_string()),
            },
        ))
        .await
        .expect("set image");
    assert!(ok.contains(IMAGE));

    let card = store.get(card_id).await.expect("get").expect("card");
    assert_eq!(card.image.as_deref(), Some(IMAGE));

    let cleared = board
        .exec(req(
            &token,
            BoardOp::SetImage {
                card_id,
                image: None,
            },
        ))
        .await
        .expect("clear image");
    assert!(cleared.contains("cleared"));
    let card = store.get(card_id).await.expect("get").expect("card");
    assert_eq!(card.image, None);

    store.remove(card_id).await.expect("cleanup card");
    store.logout(&token).await.expect("logout");
}

const CRON_DAILY: &str = "0 1 * * *";
const CRON_HOURLY: &str = "0 * * * *";

async fn user_token(store: &Store, tag: &str, role: Role) -> String {
    let username = unique_name(tag);
    store
        .create_user(&NewUser {
            username: &username,
            password: PASSWORD,
            role,
        })
        .await
        .expect("create user");
    store
        .login(&username, PASSWORD)
        .await
        .expect("login")
        .expect("token")
}

/// ROUTINE_CREATE makes a standalone routine (the scheduler and the routines
/// page read the `routines` table); ROUTINE_CRON / ROUTINE_AGENT /
/// ROUTINE_DELETE change it by its own id. Owner only.
#[tokio::test]
async fn board_service_routine_tools_manage_standalone_routines() {
    let store = Arc::new(Store::connect(Store::default_url()).await.expect("connect"));
    let owner = user_token(&store, "routine_owner", Role::Owner).await;
    let editor = user_token(&store, "routine_editor", Role::Editor).await;
    let board = BoardService::new(Arc::clone(&store), None, None, None);
    let name = unique_name("routine");
    let agent = unique_name(AGENT_NAME);
    let create = |cron: &str| BoardOp::CreateRoutine {
        name: name.clone(),
        cron: cron.to_string(),
        agent: agent.clone(),
        instruction: "study plan".to_string(),
    };

    // Editors may not manage routines; a bad cron is refused.
    let denied = board.exec(req(&editor, create(CRON_DAILY))).await;
    assert!(matches!(&denied, Err(e) if e.contains("owner")), "{denied:?}");
    assert!(board.exec(req(&owner, create("nope"))).await.is_err());

    let ok = board
        .exec(req(&owner, create(CRON_DAILY)))
        .await
        .expect("create routine");
    assert!(ok.contains("created"), "{ok}");
    let find = |store: Arc<Store>, name: String| async move {
        store
            .list_routines()
            .await
            .expect("list")
            .into_iter()
            .find(|r| r.name == name)
    };
    let r = find(Arc::clone(&store), name.clone()).await.expect("routine");
    assert_eq!(r.cron, CRON_DAILY);
    assert_eq!(r.agent, agent);
    assert_eq!(r.instruction, "study plan");
    assert!(r.enabled);

    // Cron change by routine id keeps the rest (a disabled routine stays off).
    let draft = task_rs::RoutineDraft {
        name: r.name.clone(),
        cron: r.cron.clone(),
        agent: r.agent.clone(),
        instruction: r.instruction.clone(),
        enabled: false,
        discord_notify: r.discord_notify,
        discord_mention: r.discord_mention.clone(),
    };
    store.update_routine(r.id, &draft).await.expect("disable");
    board
        .exec(req(
            &owner,
            BoardOp::SetRoutineCron {
                routine_id: r.id,
                cron: CRON_HOURLY.to_string(),
            },
        ))
        .await
        .expect("cron");
    let after = find(Arc::clone(&store), name.clone()).await.expect("routine");
    assert_eq!(after.cron, CRON_HOURLY);
    assert!(!after.enabled);
    assert_eq!(after.agent, agent);

    // Agent `default` clears it (the saved default agent runs it).
    board
        .exec(req(
            &owner,
            BoardOp::SetRoutineAgent {
                routine_id: r.id,
                agent: "default".to_string(),
            },
        ))
        .await
        .expect("agent");
    assert_eq!(find(Arc::clone(&store), name.clone()).await.expect("routine").agent, "");

    let ok = board
        .exec(req(&owner, BoardOp::DeleteRoutine { routine_id: r.id }))
        .await
        .expect("delete");
    assert!(ok.contains("deleted"), "{ok}");
    assert!(find(Arc::clone(&store), name.clone()).await.is_none());

    store.logout(&owner).await.expect("logout");
    store.logout(&editor).await.expect("logout");
}

/// CARD_AGENT only touches the card — a routine with the card's name is a
/// separate object and keeps its agent. ROUTINE_AGENT works by routine id.
#[tokio::test]
async fn card_agent_leaves_routines_alone_and_routine_agent_sets_by_id() {
    let store = Arc::new(Store::connect(Store::default_url()).await.expect("connect"));
    let owner = user_token(&store, "sync_owner", Role::Owner).await;
    let editor = user_token(&store, "sync_editor", Role::Editor).await;
    let board = BoardService::new(Arc::clone(&store), None, None, None);

    let title = unique_name("sync-card");
    let card = board
        .exec(req(
            &owner,
            BoardOp::CreateCard {
                project_id: 1,
                title: title.clone(),
                description: None,
            },
        ))
        .await
        .expect("create card");
    let card_id: i64 = card
        .split_whitespace()
        .find_map(|t| t.trim_end_matches(':').parse().ok())
        .expect("card id in reply");
    let first = unique_name("first-agent");
    board
        .exec(req(
            &owner,
            BoardOp::CreateRoutine {
                name: title.clone(),
                cron: CRON_DAILY.to_string(),
                agent: first.clone(),
                instruction: "same name as the card".to_string(),
            },
        ))
        .await
        .expect("routine");
    let routine = |store: Arc<Store>, title: String| async move {
        store
            .list_routines()
            .await
            .expect("list")
            .into_iter()
            .find(|r| r.name == title)
            .expect("routine")
    };

    let boss = unique_name("boss");
    let ok = board
        .exec(req(
            &owner,
            BoardOp::AssignAgent {
                card_id,
                agent: boss.clone(),
            },
        ))
        .await
        .expect("assign");
    assert!(!ok.contains("routine"), "{ok}");
    assert_eq!(routine(Arc::clone(&store), title.clone()).await.agent, first);

    // ROUTINE_AGENT by routine id: owner only; unknown id explains itself.
    let r = routine(Arc::clone(&store), title.clone()).await;
    let denied = board
        .exec(req(
            &editor,
            BoardOp::SetRoutineAgent {
                routine_id: r.id,
                agent: boss.clone(),
            },
        ))
        .await;
    assert!(
        matches!(&denied, Err(e) if e.contains("owner")),
        "{denied:?}"
    );
    let missing = board
        .exec(req(
            &owner,
            BoardOp::SetRoutineAgent {
                routine_id: i64::MAX,
                agent: boss.clone(),
            },
        ))
        .await;
    assert!(
        matches!(&missing, Err(e) if e.contains("no such routine")),
        "{missing:?}"
    );
    board
        .exec(req(
            &owner,
            BoardOp::SetRoutineAgent {
                routine_id: r.id,
                agent: boss.clone(),
            },
        ))
        .await
        .expect("routine agent");
    assert_eq!(routine(Arc::clone(&store), title.clone()).await.agent, boss);

    board
        .exec(req(&owner, BoardOp::DeleteRoutine { routine_id: r.id }))
        .await
        .expect("clean up routine");
    store.remove(card_id).await.expect("clean up card");
    store.logout(&owner).await.expect("logout");
    store.logout(&editor).await.expect("logout");
}
