//! Paged and grouped session listings (#275).

use super::*;
use crate::projects::{NewProject, ProjectStore};

/// Creates a session with the given columns; `updated_at` is what orders and buckets it.
async fn add(h: &Harness, title: &str, project: Option<&str>, updated_at: i64) -> SessionId {
    let (id, _) = h.create(vec![Message::user("x")]).await;
    sqlx::query("UPDATE sessions SET title = ?, project_id = ?, updated_at = ? WHERE id = ?")
        .bind(title)
        .bind(project)
        .bind(updated_at)
        .bind(&id)
        .execute(h.store.pool())
        .await
        .unwrap();
    id
}

async fn set(h: &Harness, id: &str, assignment: &str) {
    sqlx::query(&format!("UPDATE sessions SET {assignment} WHERE id = ?"))
        .bind(id)
        .execute(h.store.pool())
        .await
        .unwrap();
}

async fn project(h: &Harness, name: &str) -> String {
    let input = NewProject {
        name: name.into(),
        ..Default::default()
    };
    h.store.create_project(input).await.unwrap().id
}

fn titles(items: &[SessionMeta]) -> Vec<&str> {
    items.iter().map(|m| m.title.as_str()).collect()
}

#[tokio::test]
async fn pages_follow_list_order_without_gaps_or_repeats() {
    let h = Harness::new(vec![]).await;
    for i in 0..5 {
        // Two share a timestamp: the id breaks the tie.
        add(&h, &format!("s{i}"), None, 100 + i / 2).await;
    }
    let old_pin = add(&h, "pin", None, 1).await;
    set(&h, &old_pin, "pinned = 1").await;

    let mut query = SessionListQuery {
        limit: Some(2),
        ..Default::default()
    };
    let mut seen = Vec::new();
    loop {
        let page = h.store.list_sessions_page(&query).await.unwrap();
        assert_eq!(page.total, 6, "the cursor does not change the total");
        assert!(page.items.len() <= 2);
        seen.extend(page.items);
        let Some(next) = page.next_cursor else { break };
        // The text form round-trips.
        query.cursor = Some(next.to_string().parse().unwrap());
    }
    assert_eq!(seen, h.store.list_sessions().await.unwrap());
    assert_eq!(seen[0].title, "pin");

    for bad in ["", "x", "2.1.a", "1.x.a", "1.5", "1.5."] {
        assert!(bad.parse::<SessionCursor>().is_err(), "{bad:?}");
    }
}

#[tokio::test]
async fn pages_filter_by_project_archive_time_and_text() {
    let h = Harness::new(vec![]).await;
    let p = project(&h, "P").await;
    add(&h, "in project", Some(&p), 10).await;
    add(&h, "loose 100%", None, 20).await;
    let gone = add(&h, "gone", Some(&p), 30).await;
    set(&h, &gone, "archived = 1").await;

    let find = async |q: SessionListQuery| {
        let page = h.store.list_sessions_page(&q).await.unwrap();
        assert_eq!(page.total as usize, page.items.len());
        titles(&page.items).join(",")
    };
    let all = SessionListQuery::default;
    let in_p = Some(ProjectFilter::Project(p.clone()));
    assert_eq!(find(all()).await, "gone,loose 100%,in project");
    assert_eq!(
        find(SessionListQuery {
            project: in_p.clone(),
            ..all()
        })
        .await,
        "gone,in project"
    );
    assert_eq!(
        find(SessionListQuery {
            project: in_p,
            archived: Some(false),
            ..all()
        })
        .await,
        "in project"
    );
    assert_eq!(
        find(SessionListQuery {
            project: Some(ProjectFilter::Standalone),
            ..all()
        })
        .await,
        "loose 100%"
    );
    assert_eq!(
        find(SessionListQuery {
            updated_since: Some(10),
            updated_before: Some(30),
            ..all()
        })
        .await,
        "loose 100%,in project"
    );
    // Any word order, any case; wildcards are literal.
    assert_eq!(
        find(SessionListQuery {
            text: Some("PROJECT in".into()),
            ..all()
        })
        .await,
        "in project"
    );
    assert_eq!(
        find(SessionListQuery {
            text: Some("0%".into()),
            ..all()
        })
        .await,
        "loose 100%"
    );
}

#[tokio::test]
async fn groups_count_everything_but_load_only_the_first_sessions() {
    let h = Harness::new(vec![]).await;
    let (p, empty) = (project(&h, "P").await, project(&h, "Empty").await);
    let mut in_p = Vec::new();
    for i in 0..5 {
        in_p.push(add(&h, &format!("p{i}"), Some(&p), 100 + i).await);
    }
    add(&h, "loose", None, 50).await;
    let archived = add(&h, "archived", Some(&p), 500).await;
    set(&h, &archived, "archived = 1").await;
    let hidden = add(&h, "hidden", Some(&p), 500).await;
    set(&h, &hidden, "is_branch_hidden = 1").await;

    let query = SessionGroupsQuery {
        grouping: SessionGrouping::Project,
        archived: false,
        limit: 2,
        include: vec![],
    };
    // `create` leaves sessions with work to do; settle them so that only rank counts.
    sqlx::query("UPDATE sessions SET status = 'idle'")
        .execute(h.store.pool())
        .await
        .unwrap();
    let got = h.store.session_groups(&query).await.unwrap();
    assert_eq!(got.totals, [(String::new(), 1), (p.clone(), 5)]);
    assert!(got.totals.iter().all(|(k, _)| *k != empty));
    assert_eq!(titles(&got.items), ["p4", "p3", "loose"]);
    assert_eq!(got.archived_total, 1);

    // Pinned, waiting and asked-for sessions come along wherever they rank.
    set(&h, &in_p[0], "pinned = 1").await;
    set(&h, &in_p[1], "status = 'needs_approval'").await;
    let with = SessionGroupsQuery {
        include: vec![in_p[2].clone(), hidden, "nope".into()],
        ..query.clone()
    };
    let got = h.store.session_groups(&with).await.unwrap();
    assert_eq!(titles(&got.items), ["p0", "p4", "p3", "p2", "p1", "loose"]);

    let recent = SessionGroupsQuery {
        grouping: SessionGrouping::Recent {
            today: 104,
            yesterday: 102,
            last7: 100,
        },
        limit: 1,
        ..query
    };
    set(&h, &in_p[1], "status = 'idle'").await;
    let got = h.store.session_groups(&recent).await.unwrap();
    let totals: Vec<(&str, u64)> = got.totals.iter().map(|(k, n)| (k.as_str(), *n)).collect();
    assert_eq!(
        totals,
        [
            ("last7", 1),
            ("older", 1),
            ("pinned", 1),
            ("today", 1),
            ("yesterday", 2)
        ]
    );
    assert_eq!(titles(&got.items), ["p0", "p4", "p3", "p1", "loose"]);

    let archive = SessionGroupsQuery {
        archived: true,
        ..recent
    };
    let got = h.store.session_groups(&archive).await.unwrap();
    assert_eq!(titles(&got.items), ["archived"]);
    assert_eq!(got.totals, [("today".to_string(), 1)]);
    assert_eq!(got.archived_total, 1);
}

/// The rows hold whole prompts and tool catalogs: ranking and counting must not read them.
#[tokio::test]
async fn listing_index_covers_grouping_and_counting() {
    let h = Harness::new(vec![]).await;
    let top = "s.parent_session_id IS NULL AND s.is_branch_hidden = 0";
    for (what, rest) in [
        (
            "COALESCE(s.project_id, ''), COUNT(*)",
            "AND s.archived = 0 GROUP BY 1",
        ),
        (
            "s.id, s.pinned, ROW_NUMBER() OVER (PARTITION BY COALESCE(s.project_id, ''), s.pinned \
             ORDER BY s.updated_at DESC, s.id DESC)",
            "AND s.archived = 0",
        ),
        ("s.id", "AND s.status IN ('running', 'needs_approval')"),
    ] {
        let listing = crate::session_list::LISTING;
        let sql = format!("SELECT {what} FROM {listing} WHERE {top} {rest}");
        let plan: Vec<(i64, i64, i64, String)> =
            sqlx::query_as(&format!("EXPLAIN QUERY PLAN {sql}"))
                .fetch_all(h.store.pool())
                .await
                .unwrap();
        assert!(
            plan.iter()
                .any(|r| r.3.contains("COVERING INDEX sessions_listing")),
            "{plan:?}"
        );
    }
}
