//! Pure transport doubles, including hosted writes. No CLI or credentials.
use super::*;
use std::cell::RefCell;

const REPO: &str = "Atlas/Maps";
const HEAD: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const BASE: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const OTHER: &str = "cccccccccccccccccccccccccccccccccccccccc";

struct Mock {
    response: V,
    files: V,
    writes: RefCell<Vec<(String, String, V)>>,
    fail_receipt: bool,
}

impl Mock {
    fn fixture() -> Self {
        let mut item = json!({
            "id":"pr-42","number":42,"title":"Keep the newest search results",
            "headRefName":"fix/search","baseRefName":"main","headRefOid":HEAD,"baseRefOid":BASE,
            "body":"Prevent an old request from replacing the latest search results.",
            "author":{"login":"teammate"},"state":"OPEN","isDraft":false,
            "additions":4,"deletions":1,"changedFiles":2,
            "reviewDecision":"APPROVED","mergeable":"MERGEABLE","mergeStateStatus":"CLEAN",
        });
        let messages = json!({
            "comments":{"nodes":[{"author":{"login":"teammate"},"body":"The regression test now covers both response orders.","createdAt":"2026-10-20T04:00:00Z"}]},
            "reviews":{"nodes":[{"author":{"login":"qa"},"state":"APPROVED","submittedAt":"2026-10-21T04:00:00Z","body":"Both scenarios pass."}]},
            "reviewThreads":{"nodes":[{"comments":{"nodes":[{
                "path":"src/search.ts","line":2,"author":{"login":"reviewer"},"body":"Use an incrementing request ID.","createdAt":"2026-10-19T04:00:00Z"
            }]}}]},
        });
        item.as_object_mut()
            .unwrap()
            .extend(messages.as_object().unwrap().clone());
        item["commits"] = json!({"nodes":[{"commit":{"oid":HEAD,"statusCheckRollup":{"state":"SUCCESS","contexts":{
        "pageInfo":{"hasNextPage":false},"nodes":[
            {"__typename":"CheckRun","name":"Desktop build","status":"COMPLETED","conclusion":"SUCCESS","checkSuite":{"workflowRun":{"databaseId":1024}}},
            {"__typename":"StatusContext","context":"Dependency audit","state":"SUCCESS"},
            {"__typename":"CheckRun","name":"Search regression","status":"COMPLETED","conclusion":"SUCCESS"}
        ]}}}}]});

        Self {
            response: json!({"data":{"viewer":{"id":"u1","login":"tester"},"repository":{
                "nameWithOwner":REPO,"id":"r1","viewerPermission":"WRITE","defaultBranchRef":{"name":"main"},
                "mergeCommitAllowed":true,"squashMergeAllowed":true,"rebaseMergeAllowed":false,
                "pullRequests":{"nodes":[item.clone()],"pageInfo":{"hasNextPage":false}},"pullRequest":item,
                "source":{"target":{"oid":HEAD}},"base":{"target":{"oid":BASE}}
            }}}),
            files: json!([
                {"status":"modified","filename":"src/search.ts","additions":3,"deletions":1,"patch":"@@ -1,2 +1,4 @@\n+let latest = 0;\n async function search() {\n-  show(await fetchResults());\n+  const id = ++latest;\n+  if (id === latest) show(results);"},
                {"status":"added","filename":"tests/search.ts","additions":1,"deletions":0,"patch":"@@ -0,0 +1 @@\n+test('newest query wins');"}
            ]),
            writes: RefCell::default(),
            fail_receipt: false,
        }
    }
    fn who(&self) -> Identity {
        Identity {
            repo: REPO.into(),
            login: "tester".into(),
            node: "r1".into(),
            viewer: "u1".into(),
        }
    }
    fn branch(&self) -> Branch {
        Branch {
            name: "fix/search".into(),
            sha: HEAD.into(),
        }
    }
    fn run(&self, task: Task) -> Result<Update> {
        api::dispatch(self, REPO, Some(self.branch()), task)
    }
    fn detail(&self) -> Box<Detail> {
        let Update::Opened(d) = self.run(Task::Open(self.who(), 42)).unwrap() else {
            panic!()
        };
        d
    }
    fn apply(&self, a: &mut Deck, t: Task) {
        let update = self.run(t).unwrap();
        a.accept_pull_event(Event {
            cwd: a.data.cwd.clone(),
            update,
        });
    }
    fn submit(&self, pull: &Detail, op: Op, text: &str) -> Result<Update> {
        let draft = Draft {
            text: text.into(),
            op,
            ..Default::default()
        };
        self.run(Task::Write(Write::Submit(draft.submission(pull)?)))
    }
    fn pr(&mut self) -> &mut V {
        &mut self.response["data"]["repository"]["pullRequest"]
    }
}
impl transport::Api for Mock {
    fn request(&self, method: &str, route: &str, body: Option<V>) -> Result<V> {
        if route == "graphql" {
            assert_eq!(method, "POST");
            let data = body.unwrap();
            assert!(data["query"].as_str().unwrap().starts_with("query("));
            assert_eq!(data["variables"]["owner"], "Atlas");
            assert_eq!(data["variables"]["repo"], "Maps");
            return Ok(self.response.clone());
        }
        if method == "GET" {
            assert_eq!(route, "repos/Atlas/Maps/pulls/42/files?per_page=30&page=1");
            return Ok(self.files.clone());
        }
        self.writes
            .borrow_mut()
            .push((method.into(), route.into(), body.unwrap()));
        if self.fail_receipt {
            return Err("pr_uncertain");
        }
        Ok(json!({"merged":true,"number":50,"id":399}))
    }
}

#[test]
fn merge_rechecks_viewer_origin_commit_review_and_ci_before_exactly_one_write() {
    let mut fake = Mock::fixture();
    let pull = fake.detail();
    assert_eq!(pull.checks.len(), 3);
    assert_eq!(pull.checks[0].run, Some(1024));
    assert_eq!(pull.merge_block(), None);
    let action = Op::Merge(Strategy::Squash);
    let pristine = fake.response.clone();
    for (pointer, v) in [
        ("/headRefOid", json!(OTHER)),
        ("/baseRefOid", json!(OTHER)),
        ("/id", json!("different")),
        ("/state", json!("MERGED")),
        ("/isDraft", json!(true)),
        ("/mergeable", json!("UNKNOWN")),
        ("/mergeStateStatus", json!("BLOCKED")),
        ("/reviewDecision", json!("CHANGES_REQUESTED")),
        ("/reviewDecision", json!("REVIEW_REQUIRED")),
        (
            "/commits/nodes/0/commit/statusCheckRollup/state",
            json!("PENDING"),
        ),
        (
            "/commits/nodes/0/commit/statusCheckRollup/contexts/nodes/0/conclusion",
            json!("FAILURE"),
        ),
        (
            "/commits/nodes/0/commit/statusCheckRollup/contexts/nodes/0/status",
            json!("IN_PROGRESS"),
        ),
        (
            "/commits/nodes/0/commit/statusCheckRollup/contexts/pageInfo/hasNextPage",
            json!(true),
        ),
    ] {
        *fake.pr().pointer_mut(pointer).unwrap() = v;
        assert!(fake.submit(&pull, action, "").is_err(), "{pointer}");
        fake.response = pristine.clone();
    }
    for (pointer, v) in [
        ("/data/viewer/id", "moved"),
        ("/data/repository/nameWithOwner", "other/repo"),
        ("/data/repository/viewerPermission", "READ"),
    ] {
        *fake.response.pointer_mut(pointer).unwrap() = json!(v);
        assert!(fake.submit(&pull, action, "").is_err());
        fake.response = pristine.clone();
    }
    assert!(fake.submit(&pull, Op::Merge(Strategy::Rebase), "").is_err());
    assert!(fake.writes.borrow().is_empty());
    fake.submit(&pull, action, "").unwrap();
    assert_eq!(
        fake.writes.borrow().as_slice(),
        [(
            "PUT".into(),
            "repos/Atlas/Maps/pulls/42/merge".into(),
            json!({"sha":HEAD,"merge_method":"squash"})
        )]
    );
}

#[test]
fn multiline_github_reviews_use_the_correct_side_and_exact_commit() {
    let mut fake = Mock::fixture();
    let p = fake.detail();
    let Update::Files(_, _, files) = fake.run(Task::Files(p.target.clone(), 1)).unwrap() else {
        panic!()
    };
    assert_eq!(files[1].kind, Kind::Added);
    assert_eq!(files[0].path, "src/search.ts");
    let mut d = Draft {
        op: Op::Review,
        review: Review {
            files,
            selected: Some((0, 5)),
            tail: Some(4),
            text: "Please test this.".into(),
            ..Default::default()
        },
        ..Default::default()
    };
    let r = &mut d.review;
    r.notes.push(r.note(0, 5).unwrap());
    r.notes.push(r.note(0, 3).unwrap());
    r.text.clear();
    let submission = d.submission(&p).unwrap();
    fake.run(Task::Write(Write::Submit(submission))).unwrap();
    {
        let log = fake.writes.borrow();
        assert_eq!(log.len(), 1);
        assert_eq!(log[0].1, "repos/Atlas/Maps/pulls/42/reviews");
        let body = &log[0].2;
        assert_eq!(body["event"], "COMMENT");
        assert_eq!(body["commit_id"], HEAD);
        assert_eq!(
            body["comments"][0],
            json!({"path":"src/search.ts","line":4,"side":"RIGHT","start_line":3,"start_side":"RIGHT","body":"Please test this."})
        );
        assert_eq!(
            body["comments"][1],
            json!({"path":"src/search.ts","line":2,"side":"LEFT","body":"Please test this."})
        );
    }
    d.review.notes[0].line = 3;
    assert_eq!(d.submission(&p).unwrap_err(), "pr_side");
    fake.pr()["headRefOid"] = json!(OTHER);
    assert!(fake.run(Task::Files(p.target.clone(), 1)).is_err());
}

#[test]
fn review_types_and_comments_do_not_share_endpoints_or_retry_ambiguous_posts() {
    let mut fake = Mock::fixture();
    let p = fake.detail();
    assert!(fake.submit(&p, Op::RequestChanges, "").is_err());
    fake.submit(&p, Op::Approve, "").unwrap();
    fake.submit(&p, Op::RequestChanges, "Add tests").unwrap();
    fake.fail_receipt = true;
    let arbitrary = "--body @secret {repo}\n@-";
    assert!(matches!(
        fake.submit(&p, Op::Comment, arbitrary),
        Err("pr_uncertain")
    ));
    fake.pr()["author"]["login"] = json!("tester");
    assert!(fake.submit(&p, Op::Approve, "").is_err());
    let log = fake.writes.borrow();
    assert_eq!(log.len(), 3);
    assert_eq!(log[0].2["event"], "APPROVE");
    assert_eq!(log[1].2["event"], "REQUEST_CHANGES");
    assert_eq!(log[2].1, "repos/Atlas/Maps/issues/42/comments");
    assert_eq!(log[2].2["body"], arbitrary);
}

#[test]
fn creation_never_pushes_and_requires_matching_source_and_base() {
    let mut fake = Mock::fixture();
    let c = Creation {
        who: fake.who(),
        branch: fake.branch(),
        base: "main".into(),
        title: "Fix search".into(),
        body: "The last response wins.".into(),
        draft: true,
    };
    let Update::Preview(w) = fake.run(Task::Preview(c.clone())).unwrap() else {
        panic!()
    };
    assert!(fake.writes.borrow().is_empty());
    fake.response["data"]["repository"]["base"]["target"]["oid"] = json!(OTHER);
    assert!(fake.run(Task::Write(w.clone())).is_err());
    fake.response["data"]["repository"]["base"]["target"]["oid"] = json!(BASE);
    fake.response["data"]["repository"]["source"]["target"]["oid"] = json!(OTHER);
    assert!(fake.run(Task::Write(w.clone())).is_err());
    fake.response["data"]["repository"]["source"]["target"]["oid"] = json!(HEAD);
    assert!(fake.writes.borrow().is_empty());
    fake.run(Task::Write(w)).unwrap();
    assert_eq!(
        fake.writes.borrow()[0].2,
        json!({"head":"fix/search","base":"main","title":c.title,"body":c.body,"draft":true})
    );
}

#[test]
fn confirmed_write_clears_only_its_original_workspace_draft() {
    let dir = tempfile::tempdir().unwrap();
    let mut a = crate::studio::tests::sample(dir.path());
    let fake = Mock::fixture();
    let cwd = a.data.cwd.clone();
    let other = dir.path().join("elsewhere");
    fake.apply(&mut a, Task::Open(fake.who(), 42));
    a.studio.pulls.draft.text = "submitted".into();
    let write = Write::Submit(a.studio.pulls.draft.submission(&fake.detail()).unwrap());
    a.studio.pulls.confirmation = Some(write.clone());
    a.data.cwd = other.clone();
    a.focus_pull_workspace();
    assert!(a.studio.pulls.pull.is_none() && !a.studio.pulls.draft.dirty());
    assert!(a.studio.pull_drafts[&cwd].confirmation.is_none());
    a.studio.pulls.draft.text = "keep me".into();
    a.accept_pull_event(Event {
        cwd: cwd.clone(),
        update: fake.run(Task::Write(write)).unwrap(),
    });
    assert!(a.studio.pulls.receipt.is_none());
    assert_eq!(a.studio.pulls.draft.text, "keep me");
    a.data.cwd = cwd;
    a.focus_pull_workspace();
    assert_eq!(a.studio.pulls.receipt.as_ref().unwrap().number, 42);
    assert!(!a.studio.pulls.draft.dirty());
    a.data.cwd = other;
    a.focus_pull_workspace();
    assert_eq!(a.studio.pulls.draft.text, "keep me");
    assert_eq!(fake.writes.borrow().len(), 1);
}

#[test]
fn localized_pull_desk_can_preview_an_action_without_sending() {
    use crate::tests::{click_control, click_named, preview};
    let fake = Mock::fixture();
    for (lang, dark, ww, wh, tag) in [
        (Lang::Zh, false, 1180., 790., "zh"),
        (Lang::En, true, 900., 690., "en"),
    ] {
        let d = tempfile::tempdir().unwrap();
        let mut a = crate::studio::tests::sample(d.path());
        a.data.lang = lang;
        a.data.dark = dark;
        let mut theme = crate::theme(dark);
        theme.motion = 0.;
        let mut ctx = cpui::Context::new(theme);
        let mut canvas = cpui::Offscreen::new(ww, wh, 1.).unwrap();
        let settle = |c: &mut cpui::Context, b: &mut cpui::Offscreen, a: &mut Deck| {
            for _ in 0..5 {
                c.frame(b, a);
            }
        };
        settle(&mut ctx, &mut canvas, &mut a);
        click_control(&mut ctx, &mut canvas, &mut a, "desk_title");
        click_control(&mut ctx, &mut canvas, &mut a, "desk_pulls");
        assert_eq!(a.studio.page, Page::Pulls);
        assert!(!a.studio.working());
        fake.apply(&mut a, Task::List(ListKind::Open, None));
        settle(&mut ctx, &mut canvas, &mut a);
        preview(&canvas, &format!("pull-list-{tag}"));
        fake.apply(&mut a, Task::Open(fake.who(), 42));
        let target = fake.detail().target;
        fake.apply(&mut a, Task::Files(target, 1));
        a.studio.pulls.tab = Tab::Overview;
        settle(&mut ctx, &mut canvas, &mut a);
        preview(&canvas, &format!("pull-overview-{tag}"));
        click_named(
            &mut ctx,
            &mut canvas,
            &mut a,
            &format!("{} 3", lang.t("pr_checks")),
        );
        settle(&mut ctx, &mut canvas, &mut a);
        assert!(matches!(a.studio.pulls.tab, Tab::Checks));
        preview(&canvas, &format!("pull-checks-{tag}"));
        click_named(
            &mut ctx,
            &mut canvas,
            &mut a,
            &format!("{} 2", lang.t("pr_files")),
        );
        settle(&mut ctx, &mut canvas, &mut a);
        click_named(&mut ctx, &mut canvas, &mut a, "src/search.ts");
        settle(&mut ctx, &mut canvas, &mut a);
        preview(&canvas, &format!("pull-patch-{tag}"));
        click_control(&mut ctx, &mut canvas, &mut a, "pr_respond");
        a.studio.pulls.draft.text = "Ready for a second look.".into();
        settle(&mut ctx, &mut canvas, &mut a);
        click_control(&mut ctx, &mut canvas, &mut a, "pr_preview");
        settle(&mut ctx, &mut canvas, &mut a);
        assert!(a.studio.pulls.confirmation.is_some());
        assert!(!a.studio.working());
        preview(&canvas, &format!("pull-confirm-{tag}"));
        click_control(&mut ctx, &mut canvas, &mut a, "desk_return");
        assert!(a.studio.pulls.confirmation.is_none());
        assert!(fake.writes.borrow().is_empty());
    }
}
