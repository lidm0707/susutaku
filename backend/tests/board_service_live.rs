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

/// `TOOL: CARD_ROUTINE` must create a real routine (the scheduler and the
/// routines page read the `routines` table), not a legacy card cron.
#[tokio::test]
async fn board_service_card_routine_creates_real_routine() {
    let store = Arc::new(Store::connect(Store::default_url()).await.expect("connect"));
    let owner = user_token(&store, "routine_owner", Role::Owner).await;
    let editor = user_token(&store, "routine_editor", Role::Editor).await;
    let board = BoardService::new(Arc::clone(&store), None, None, None);

    let title = unique_name("routine-card");
    let card = board
        .exec(req(
            &owner,
            BoardOp::CreateCard {
                project_id: 1,
                title: title.clone(),
                description: Some("study plan".to_string()),
            },
        ))
        .await
        .expect("create card");
    let card_id: i64 = card
        .split_whitespace()
        .find_map(|t| t.trim_end_matches(':').parse().ok())
        .expect("card id in reply");
    let agent = unique_name(AGENT_NAME);
    board
        .exec(req(
            &owner,
            BoardOp::AssignAgent {
                card_id,
                agent: agent.clone(),
            },
        ))
        .await
        .expect("assign agent");

    // Editors may not manage routines.
    let denied = board
        .exec(req(
            &editor,
            BoardOp::SetRoutine {
                card_id,
                cron: CRON_DAILY.to_string(),
            },
        ))
        .await;
    assert!(matches!(&denied, Err(e) if e.contains("owner")), "{denied:?}");

    // Bad cron is refused.
    assert!(
        board
            .exec(req(
                &owner,
                BoardOp::SetRoutine {
                    card_id,
                    cron: "nope".to_string()
                }
            ))
            .await
            .is_err()
    );

    let ok = board
        .exec(req(
            &owner,
            BoardOp::SetRoutine {
                card_id,
                cron: CRON_DAILY.to_string(),
            },
        ))
        .await
        .expect("set routine");
    assert!(ok.contains("created"), "{ok}");
    let named: Vec<_> = store
        .list_routines()
        .await
        .expect("list")
        .into_iter()
        .filter(|r| r.name == title)
        .collect();
    assert_eq!(named.len(), 1);
    assert_eq!(named[0].cron, CRON_DAILY);
    assert_eq!(named[0].agent, agent);
    assert_eq!(named[0].instruction, "study plan");
    assert!(named[0].enabled);

    // Second call updates the cron instead of duplicating.
    let ok = board
        .exec(req(
            &owner,
            BoardOp::SetRoutine {
                card_id,
                cron: CRON_HOURLY.to_string(),
            },
        ))
        .await
        .expect("update routine");
    assert!(ok.contains("updated"), "{ok}");
    let named: Vec<_> = store
        .list_routines()
        .await
        .expect("list")
        .into_iter()
        .filter(|r| r.name == title)
        .collect();
    assert_eq!(named.len(), 1);
    assert_eq!(named[0].cron, CRON_HOURLY);

    // Clear deletes it; the card stays.
    let ok = board
        .exec(req(&owner, BoardOp::ClearRoutine { card_id }))
        .await
        .expect("clear routine");
    assert!(ok.contains("deleted"), "{ok}");
    assert!(
        !store
            .list_routines()
            .await
            .expect("list")
            .iter()
            .any(|r| r.name == title)
    );
    assert!(store.get(card_id).await.expect("get").is_some());

    store.remove(card_id).await.expect("cleanup card");
    store.logout(&owner).await.expect("logout");
    store.logout(&editor).await.expect("logout");
}
