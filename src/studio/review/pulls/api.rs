use super::*;
use transport::Api;

const LIST: &str = r#"
    pullRequests(first:30,after:$cursor,states:[$state],orderBy:{field:UPDATED_AT,direction:DESC}){
      nodes{number title state isDraft additions deletions changedFiles author{login} headRefName headRepository{nameWithOwner} isCrossRepository baseRefName}
      pageInfo{hasNextPage endCursor}
    }
"#;

const DETAIL: &str = r#"
    pullRequest(number:$number){
      id number title state isDraft author{login} body createdAt
      headRefName headRepository{nameWithOwner} isCrossRepository headRefOid baseRefName baseRefOid additions deletions changedFiles
      mergeable mergeStateStatus reviewDecision
      comments(last:20){nodes{author{login} createdAt body}}
      reviews(last:20){nodes{author{login} submittedAt state body}}
      reviewThreads(last:12){nodes{comments(last:4){nodes{author{login} createdAt body path line}}}}
      commits(last:1){nodes{commit{
        oid
        statusCheckRollup{
          state
          contexts(first:100){
            pageInfo{hasNextPage}
            nodes{
              __typename
              ...on CheckRun{name status conclusion checkSuite{workflowRun{databaseId}}}
              ...on StatusContext{context state}
            }
          }
        }
      }}}
    }
"#;

const CREATE: &str = r#"
    source:ref(qualifiedName:$source){target{oid}}
    base:ref(qualifiedName:$base){target{oid}}
"#;

const VERIFY: &str = r#"pullRequest(number:$number){id headRefOid baseRefOid}"#;

struct Client<'a> {
    api: &'a dyn Api,
    repo: &'a str,
    local: Option<Branch>,
}

fn text<'a>(v: &'a V, key: &str) -> Result<&'a str> {
    v[key].as_str().filter(|s| !s.is_empty()).ok_or(INVALID)
}
fn number(v: &V, key: &str) -> Result<usize> {
    v[key]
        .as_u64()
        .and_then(|n| usize::try_from(n).ok())
        .ok_or(INVALID)
}
fn parse_item(v: &V) -> Result<Item> {
    Ok(Item {
        num: v["number"].as_u64().filter(|n| *n > 0).ok_or(INVALID)?,
        title: state::short(text(v, "title")?, 360),
        branch: if v["isCrossRepository"] == true {
            format!(
                "{}:{}",
                v["headRepository"]["nameWithOwner"].as_str().unwrap_or("—"),
                text(v, "headRefName")?
            )
        } else {
            text(v, "headRefName")?.into()
        },
        base: text(v, "baseRefName")?.into(),
        author: v["author"]["login"].as_str().unwrap_or("—").to_owned(),
        state: match text(v, "state")? {
            "OPEN" => ListKind::Open,
            "MERGED" => ListKind::Merged,
            "CLOSED" => ListKind::Closed,
            _ => return Err(INVALID),
        },
        draft: v["isDraft"].as_bool().ok_or(INVALID)?,
        added: number(v, "additions")?,
        removed: number(v, "deletions")?,
        files: number(v, "changedFiles")?,
    })
}

fn message_state(state: &str) -> Option<&'static str> {
    Some(match state {
        "APPROVED" => "pr_approved",
        "CHANGES_REQUESTED" => "pr_changes",
        "REVIEW_REQUIRED" => "pr_required",
        "COMMENTED" => "pr_reviewed",
        "DISMISSED" => "pr_dismissed",
        _ => return None,
    })
}
fn messages(v: &V) -> Vec<Message> {
    let mut result = vec![];
    let mut add = |row: &V| {
        let author = row["author"]["login"].as_str().unwrap_or("—").to_owned();
        let Some(date) = row["createdAt"]
            .as_str()
            .or_else(|| row["submittedAt"].as_str())
        else {
            return;
        };
        let status = row["state"].as_str().and_then(message_state);
        let mut body = state::short(row["body"].as_str().unwrap_or_default(), 5000);
        if let Some(path) = row["path"].as_str() {
            let line = row["line"]
                .as_u64()
                .map(|n| format!(":{n}"))
                .unwrap_or_default();
            body = format!("{path}{line}\n{body}");
        }
        if !body.is_empty() || status.is_some() {
            result.push(Message {
                author,
                body,
                status,
                date: date.into(),
            });
        }
    };
    for key in ["comments", "reviews"] {
        for row in v[key]["nodes"].as_array().into_iter().flatten() {
            add(row);
        }
    }
    for thread in v["reviewThreads"]["nodes"].as_array().into_iter().flatten() {
        for row in thread["comments"]["nodes"].as_array().into_iter().flatten() {
            add(row);
        }
    }
    result.sort_by(|a, b| b.date.cmp(&a.date));
    result
}

fn check(v: &V) -> Result<Check> {
    let (name, state, run) = match text(v, "__typename")? {
        "CheckRun" => (
            text(v, "name")?,
            if v["status"] == "COMPLETED" {
                v["conclusion"].as_str().unwrap_or("UNKNOWN")
            } else {
                "PENDING"
            },
            v["checkSuite"]["workflowRun"]["databaseId"].as_u64(),
        ),
        "StatusContext" => (text(v, "context")?, text(v, "state")?, None),
        _ => return Err(INVALID),
    };
    let state = match state {
        "SUCCESS" => CheckState::Passed,
        "SKIPPED" | "NEUTRAL" => CheckState::Skipped,
        "PENDING" | "EXPECTED" => CheckState::Pending,
        "FAILURE" | "TIMED_OUT" | "ACTION_REQUIRED" | "ERROR" | "STARTUP_FAILURE" | "CANCELLED"
        | "STALE" => CheckState::Failed,
        _ => CheckState::Unknown,
    };
    Ok(Check {
        name: state::short(name, 280),
        state,
        run,
    })
}

impl Client<'_> {
    fn query(
        &self,
        variables: &str,
        fields: &str,
        mut args: V,
        expected: Option<&Identity>,
    ) -> Result<(Session, V)> {
        if expected.is_some_and(|who| who.repo != self.repo) {
            return Err(CHANGED);
        }
        let (owner, repo) = self.repo.split_once('/').ok_or("pr_origin")?;
        args["owner"] = json!(owner);
        args["repo"] = json!(repo);
        let query = format!(
            r#"query($owner:String!, $repo:String!, {variables}){{
            viewer{{id login}}
            repository(owner:$owner,name:$repo){{
                id nameWithOwner defaultBranchRef{{name}} viewerPermission
                mergeCommitAllowed squashMergeAllowed rebaseMergeAllowed
                {fields}
            }}
        }}"#
        );
        let mut response = self.api.request(
            "POST",
            "graphql",
            Some(json!({"query":query,"variables":args})),
        )?;
        if !response["errors"].is_null() {
            return Err("pr_denied");
        }
        let v = response
            .get_mut("data")
            .and_then(|d| d.get_mut("repository"))
            .ok_or(INVALID)?
            .take();
        let viewer = &response["data"]["viewer"];
        let who = Identity {
            repo: self.repo.into(),
            node: text(&v, "id")?.into(),
            login: text(viewer, "login")?.into(),
            viewer: text(viewer, "id")?.into(),
        };
        if !text(&v, "nameWithOwner")?.eq_ignore_ascii_case(self.repo)
            || expected.is_some_and(|w| &who != w)
        {
            return Err(CHANGED);
        }
        let mut methods = vec![];
        if matches!(
            v["viewerPermission"].as_str(),
            Some("WRITE" | "MAINTAIN" | "ADMIN")
        ) {
            for (k, m) in [
                ("mergeCommitAllowed", Strategy::Merge),
                ("squashMergeAllowed", Strategy::Squash),
                ("rebaseMergeAllowed", Strategy::Rebase),
            ] {
                if v[k] == true {
                    methods.push(m)
                }
            }
        }
        Ok((
            Session {
                who,
                local: self.local.clone(),
                default_branch: v["defaultBranchRef"]["name"]
                    .as_str()
                    .unwrap_or_default()
                    .into(),
                methods,
            },
            v,
        ))
    }

    fn list(&self, kind: ListKind, page: Option<(Identity, String)>) -> Result<Listing> {
        let (session, v) = self.query(
            "$cursor:String, $state:PullRequestState!",
            LIST,
            json!({"state":kind.query(),"cursor":page.as_ref().map(|p|&p.1)}),
            page.as_ref().map(|p| &p.0),
        )?;
        let items = &v["pullRequests"];
        let rows = items["nodes"]
            .as_array()
            .ok_or(INVALID)?
            .iter()
            .map(parse_item)
            .collect::<Result<Vec<_>>>()?;
        let next = if items["pageInfo"]["hasNextPage"] == true {
            Some(text(&items["pageInfo"], "endCursor")?.to_owned())
        } else {
            None
        };
        Ok(Listing {
            session,
            kind,
            rows,
            next,
        })
    }

    fn detail(&self, who: &Identity, n: u64) -> Result<Detail> {
        let (session, v) = self.query("$number:Int!", DETAIL, json!({"number":n}), Some(who))?;
        let p = &v["pullRequest"];
        let item = parse_item(p)?;
        let head = text(p, "headRefOid")?;
        let base = text(p, "baseRefOid")?;
        let commit = &p["commits"]["nodes"][0]["commit"];
        if item.num != n || !valid_sha(head) || !valid_sha(base) || commit["oid"] != head {
            return Err(CHANGED);
        }
        let target = Target {
            who: session.who.clone(),
            number: n,
            node: text(p, "id")?.into(),
            head: Branch {
                name: item.branch.clone(),
                sha: head.into(),
            },
            base: Branch {
                name: item.base.clone(),
                sha: base.into(),
            },
        };
        let rollup = commit.get("statusCheckRollup").ok_or(INVALID)?;
        let mut checks = vec![];
        let mut checks_more = false;
        if !rollup.is_null() {
            let contexts = &rollup["contexts"];
            checks_more = contexts["pageInfo"]["hasNextPage"]
                .as_bool()
                .ok_or(INVALID)?;
            checks = contexts["nodes"]
                .as_array()
                .ok_or(INVALID)?
                .iter()
                .map(check)
                .collect::<Result<_>>()?;
            checks.sort_by_key(|c| match c.state {
                CheckState::Failed => 0,
                CheckState::Pending => 1,
                CheckState::Unknown => 2,
                _ => 3,
            });
        }
        let author = item.author.eq_ignore_ascii_case(&who.login);
        let status = match p.get("reviewDecision") {
            Some(V::Null) => "pr_no_review",
            Some(V::String(s)) => message_state(s).ok_or(INVALID)?,
            _ => return Err(INVALID),
        };
        Ok(Detail {
            session,
            target,
            item,
            body: p["body"].as_str().unwrap_or_default().into(),
            messages: messages(p),
            checks,
            checks_more,
            checks_ok: rollup.is_null() || rollup["state"] == "SUCCESS",
            status,
            merge_state: text(p, "mergeStateStatus")?.to_owned(),
            mergeable: p["mergeable"] == "MERGEABLE",
            author,
        })
    }

    fn files(&self, target: &Target, page: usize) -> Result<Vec<Diff>> {
        if !(1..=100).contains(&page) || self.repo != target.who.repo {
            return Err(CHANGED);
        }
        let v = self.api.request(
            "GET",
            &format!(
                "repos/{}/pulls/{}/files?per_page={PAGE_SIZE}&page={page}",
                self.repo, target.number
            ),
            None,
        )?;
        let (_, control) = self.query(
            "$number:Int!",
            VERIFY,
            json!({"number":target.number}),
            Some(&target.who),
        )?;
        let p = &control["pullRequest"];
        if p["id"] != target.node
            || p["headRefOid"] != target.head.sha
            || p["baseRefOid"] != target.base.sha
        {
            return Err(CHANGED);
        }
        let rows = v
            .as_array()
            .filter(|a| !a.is_empty() && a.len() <= PAGE_SIZE)
            .ok_or(INVALID)?;
        rows.iter().map(remote_diff).collect()
    }

    fn prepare(&self, c: &Creation) -> Result<String> {
        if self.local.as_ref() != Some(&c.branch)
            || !valid_branch(&c.branch.name)
            || !valid_branch(&c.base)
            || c.base == c.branch.name
            || c.title.trim().is_empty()
            || c.title.len() > 256
            || c.title.contains(char::is_control)
            || !safe_body(&c.body)
        {
            return Err("pr_bad_create");
        }
        let (_,v)=self.query("$source:String!, $base:String!",CREATE,json!({
            "source":format!("refs/heads/{}",c.branch.name),"base":format!("refs/heads/{}",c.base)
        }),Some(&c.who))?;
        if v["source"]["target"]["oid"] != c.branch.sha {
            return Err("pr_push_first");
        }
        let base = v["base"]["target"]["oid"]
            .as_str()
            .filter(|s| valid_sha(s) && *s != c.branch.sha)
            .ok_or("pr_bad_create")?;
        Ok(base.to_owned())
    }

    fn submit(&self, w: Write) -> Result<Receipt> {
        let key = w.key();
        let repo = self.repo;
        let (who, number) = match w {
            Write::Create(c, base) => {
                if self.prepare(&c)? != base {
                    return Err(CHANGED);
                }
                let v=self.api.request("POST",&format!("repos/{repo}/pulls"),Some(json!({
                    "head":c.branch.name,"base":c.base,"title":c.title,"body":c.body,"draft":c.draft
                })))?;
                (
                    c.who,
                    v["number"]
                        .as_u64()
                        .filter(|n| *n > 0)
                        .ok_or("pr_uncertain")?,
                )
            }
            Write::Submit(s) => {
                let n = s.target.number;
                let p = self.detail(&s.target.who, n)?;
                s.validate(&p)?;
                match s.op {
                    Op::Comment => {
                        let v = self.api.request(
                            "POST",
                            &format!("repos/{repo}/issues/{n}/comments"),
                            Some(json!({"body":s.text})),
                        )?;
                        if v["id"].as_u64().is_none() {
                            return Err("pr_uncertain");
                        }
                    }
                    Op::Merge(strategy) => {
                        let v = self.api.request(
                            "PUT",
                            &format!("repos/{repo}/pulls/{n}/merge"),
                            Some(json!({
                                "sha":s.target.head.sha,"merge_method":strategy.wire()
                            })),
                        )?;
                        if v["merged"] != true {
                            return Err("pr_merge_blocked");
                        }
                    }
                    op => {
                        let event = match op {
                            Op::Approve => "APPROVE",
                            Op::RequestChanges => "REQUEST_CHANGES",
                            _ => "COMMENT",
                        };
                        let mut payload = json!({"event":event,"commit_id":s.target.head.sha});
                        if !s.text.is_empty() {
                            payload["body"] = json!(s.text)
                        }
                        if !s.notes.is_empty() {
                            payload["comments"]=V::Array(s.notes.iter().map(|n|{
                                let mut note=json!({"path":n.path,"line":n.last,"side":n.side,"body":n.body});
                                if n.first!=n.last{note["start_line"]=json!(n.first);note["start_side"]=json!(n.side);}
                                note
                            }).collect());
                        }
                        let v = self.api.request(
                            "POST",
                            &format!("repos/{repo}/pulls/{n}/reviews"),
                            Some(payload),
                        )?;
                        if v["id"].as_u64().is_none() {
                            return Err("pr_uncertain");
                        }
                    }
                }
                (s.target.who, n)
            }
        };
        Ok(Receipt { number, who, key })
    }
}

fn remote_diff(v: &V) -> Result<Diff> {
    let path = text(v, "filename")?;
    if path.len() > 4096 || path.contains(char::is_control) {
        return Err(INVALID);
    }
    let mut f = if let Some(patch) = v["patch"].as_str().filter(|p| p.starts_with("@@ ")) {
        let mut files = parse(&format!("diff --git a/f b/f\n{patch}"));
        if files.len() != 1 {
            return Err(INVALID);
        }
        files.pop().ok_or(INVALID)?
    } else {
        Diff::new(path.into())
    };
    f.path = path.into();
    f.kind = match text(v, "status")? {
        "added" | "copied" => Kind::Added,
        "removed" => Kind::Deleted,
        "renamed" => Kind::Renamed,
        _ => Kind::Modified,
    };
    let (added, removed) = (number(v, "additions")?, number(v, "deletions")?);
    f.trimmed |= f.added != added || f.removed != removed;
    f.added = added;
    f.removed = removed;
    Ok(f)
}

pub(super) fn run(cwd: &Path, task: Task) -> Result<Update> {
    let repo = transport::origin(cwd)?;
    let gh = transport::Gh::detect()?;
    dispatch(&gh, &repo, transport::branch(cwd), task)
}
pub(super) fn dispatch(
    api: &dyn Api,
    repo: &str,
    local: Option<Branch>,
    task: Task,
) -> Result<Update> {
    let cli = Client { api, repo, local };
    match task {
        Task::List(kind, page) => {
            let extend = page.is_some();
            cli.list(kind, page)
                .map(|list| Update::Listed(list, extend))
        }
        Task::Open(who, n) => cli.detail(&who, n).map(|p| Update::Opened(Box::new(p))),
        Task::Files(target, page) => cli
            .files(&target, page)
            .map(|files| Update::Files(target, page, files)),
        Task::Preview(c) => cli
            .prepare(&c)
            .map(|sha| Update::Preview(Write::Create(c, sha))),
        Task::Write(w) => cli.submit(w).map(Update::Done),
    }
}
