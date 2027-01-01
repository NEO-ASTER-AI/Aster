//! Direct Inbox request/response channel. Requests carry the notice sequence
//! and an Inbox epoch so replies for an older view are discarded by the UI.
use aster_host::{Host, HostRuntime};
use aster_protocol::{
    AcpDecision, AgentQuestion, Answers, Approval, Call, FlowAction, FlowRun, Notice,
    QuestionAction, Reply, Task,
};
use std::collections::BTreeSet;

const MAX_WORKFLOW_ANSWER: usize = 65536;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Target {
    AgentQuestion { session: String, reference: String },
    WorkflowQuestion { session: String, run: String },
    Permission { session: String, reference: String },
}

impl Target {
    pub(crate) fn from_notice(notice: &Notice) -> Option<Self> {
        if !notice.waiting {
            return None;
        }
        let reference = notice.reference.clone()?;
        match notice.kind.as_str() {
            "AgentQuestion" => Some(Self::AgentQuestion {
                session: notice.session.clone(),
                reference,
            }),
            "WorkflowQuestion" => Some(Self::WorkflowQuestion {
                session: notice.session.clone(),
                run: reference,
            }),
            "PermissionRequested" => Some(Self::Permission {
                session: notice.session.clone(),
                reference,
            }),
            _ => None,
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) enum Request {
    Load {
        seq: i64,
        epoch: u64,
        target: Target,
    },
    AnswerQuestion {
        seq: i64,
        epoch: u64,
        session: String,
        task: String,
        id: String,
        action: QuestionAction,
        values: Answers,
    },
    AnswerWorkflow {
        seq: i64,
        epoch: u64,
        session: String,
        run: String,
        node: String,
        step: Option<i64>,
        text: String,
    },
    DecideAcp {
        seq: i64,
        epoch: u64,
        id: String,
        choice: AcpDecision,
    },
    Decide {
        seq: i64,
        epoch: u64,
        id: String,
        allow: bool,
    },
}

impl Request {
    pub(crate) fn seq(&self) -> i64 {
        match self {
            Self::Load { seq, .. }
            | Self::AnswerQuestion { seq, .. }
            | Self::AnswerWorkflow { seq, .. }
            | Self::DecideAcp { seq, .. }
            | Self::Decide { seq, .. } => *seq,
        }
    }

    pub(crate) fn epoch(&self) -> u64 {
        match self {
            Self::Load { epoch, .. }
            | Self::AnswerQuestion { epoch, .. }
            | Self::AnswerWorkflow { epoch, .. }
            | Self::DecideAcp { epoch, .. }
            | Self::Decide { epoch, .. } => *epoch,
        }
    }

    pub(crate) fn write(&self) -> bool {
        !matches!(self, Self::Load { .. })
    }
}

#[derive(Clone, Debug)]
pub(crate) struct AgentQuestionView {
    pub session: String,
    pub task: String,
    pub question: AgentQuestion,
}

#[derive(Clone, Debug)]
pub(crate) struct WorkflowQuestionView {
    pub run: FlowRun,
}

impl WorkflowQuestionView {
    pub(crate) fn answerable(&self) -> bool {
        self.run.state == "question"
            && !self.run.paused
            && self
                .run
                .node
                .as_deref()
                .is_some_and(|node| !node.trim().is_empty())
            && self
                .run
                .question
                .as_deref()
                .is_some_and(|question| !question.trim().is_empty())
    }

    pub(crate) fn node(&self) -> Option<&str> {
        self.run.node.as_deref()
    }

    pub(crate) fn question(&self) -> Option<&str> {
        self.run.question.as_deref()
    }
}

#[derive(Clone, Debug)]
pub(crate) struct PermissionView {
    pub approval: Approval,
}

#[derive(Clone, Debug)]
pub(crate) enum Loaded {
    AgentQuestion(Result<AgentQuestionView, String>),
    WorkflowQuestion(Result<WorkflowQuestionView, String>),
    Permission(Result<PermissionView, String>),
}

#[derive(Clone, Debug)]
pub(crate) enum Outcome {
    Loaded(Box<Loaded>),
    Written(Result<(), String>),
}

#[derive(Clone, Debug)]
pub(crate) struct Message {
    pub seq: i64,
    pub epoch: u64,
    pub outcome: Outcome,
}

/// Resolve the notice reference to exactly one pending question on a running
/// task. Labels and list order are never used to pick a target.
pub(crate) fn resolve_agent_question(
    session: &str,
    reference: &str,
    tasks: &[Task],
) -> Result<AgentQuestionView, String> {
    let mut matches = Vec::new();
    for task in tasks.iter().filter(|task| task.session == session) {
        for question in &task.questions {
            if question.id == reference && question.state == "pending" {
                matches.push((task, question));
            }
        }
    }
    if matches.is_empty() {
        let resolved = tasks
            .iter()
            .filter(|task| task.session == session)
            .flat_map(|task| &task.questions)
            .any(|question| question.id == reference);
        return Err(if resolved {
            "该问题已不再等待回答。".into()
        } else {
            "找不到等待回答的问题，可能已失效。".into()
        });
    }
    if matches.len() > 1 {
        return Err("匹配到多个待回答问题，无法确定目标。".into());
    }
    let (task, question) = matches[0];
    if task.state != "running" {
        return Err("该问题所属任务已不在运行。".into());
    }
    Ok(AgentQuestionView {
        session: session.into(),
        task: task.id.clone(),
        question: question.clone(),
    })
}

/// Resolve the reference across both Approvals rows and History task
/// approvals. A reference must identify one pending target only.
pub(crate) fn resolve_permission(
    session: &str,
    reference: &str,
    tasks: &[Task],
    approvals: &[Approval],
) -> Result<PermissionView, String> {
    let mut matches = Vec::new();
    for approval in approvals.iter().filter(|approval| approval.id == reference) {
        matches.push((approval.clone(), None));
    }
    for task in tasks
        .iter()
        .filter(|task| task.approval.as_deref() == Some(reference) && task.decision.is_none())
    {
        matches.push((
            Approval {
                id: reference.into(),
                session: task.session.clone(),
                kind: "agent".into(),
                details: task.approval_details.clone().unwrap_or_default(),
                state: "pending".into(),
                decision: None,
            },
            Some(task),
        ));
    }
    if matches.len() > 1 {
        return Err("匹配到多个待审批请求，无法确定目标。".into());
    }
    let Some((approval, task)) = matches.pop() else {
        return Err("找不到等待处理的审批请求，可能已处理。".into());
    };
    if approval.session != session {
        return Err("审批所属会话与通知不一致。".into());
    }
    if approval.state != "pending" {
        return Err("该审批已处理或不再等待。".into());
    }
    if let Some(task) = task
        && task.state != "running"
    {
        return Err("该审批所属任务已不在运行。".into());
    }
    Ok(PermissionView { approval })
}

/// Validate the inspected run against the notice and the current question
/// semantics. Paused runs still load so the UI can show the waiting question
/// without allowing a submission.
pub(crate) fn resolve_workflow_question(
    session: &str,
    reference: &str,
    run: FlowRun,
) -> Result<WorkflowQuestionView, String> {
    if run.id != reference {
        return Err("Server 返回了其他运行记录。".into());
    }
    if run.session != session {
        return Err("运行所属会话与通知不一致。".into());
    }
    if run.state != "question" {
        return Err("该工作流问题已不再等待回答。".into());
    }
    if run
        .node
        .as_deref()
        .is_none_or(|node| node.trim().is_empty())
    {
        return Err("当前运行没有等待回答的节点。".into());
    }
    if run
        .question
        .as_deref()
        .is_none_or(|question| question.trim().is_empty())
    {
        return Err("当前运行没有等待回答的问题。".into());
    }
    Ok(WorkflowQuestionView { run })
}

pub(crate) fn validate_workflow_answer(node: &str, text: &str) -> Result<(), String> {
    if node.trim().is_empty() {
        return Err("等待回答的节点无效。".into());
    }
    if text.trim().is_empty() {
        return Err("请输入回答。".into());
    }
    if text.len() > MAX_WORKFLOW_ANSWER {
        return Err("回答不能超过 64 KiB。".into());
    }
    Ok(())
}

pub(crate) fn validate_workflow_submission(
    view: &WorkflowQuestionView,
    expected_node: &str,
    expected_step: Option<i64>,
    text: &str,
) -> Result<(), String> {
    if view.run.state != "question" {
        return Err("该工作流问题已不再等待回答。".into());
    }
    if view.run.paused {
        return Err("工作流已暂停，继续后才能回答。".into());
    }
    if view.run.node.as_deref() != Some(expected_node) || view.run.question_step != expected_step {
        return Err("等待回答的节点已变化，请刷新后重新核对。".into());
    }
    if view
        .run
        .question
        .as_deref()
        .is_none_or(|question| question.trim().is_empty())
    {
        return Err("当前运行没有等待回答的问题。".into());
    }
    validate_workflow_answer(expected_node, text)
}

pub(crate) fn next_in_order(order: &[i64], seq: i64, notices: &[Notice]) -> Option<i64> {
    let index = order.iter().position(|candidate| *candidate == seq)?;
    let available: BTreeSet<i64> = notices.iter().map(|notice| notice.seq).collect();
    order[index + 1..]
        .iter()
        .find(|candidate| available.contains(candidate))
        .copied()
}

pub(crate) async fn execute(host: &Host, request: Request) -> Message {
    let seq = request.seq();
    let epoch = request.epoch();
    let outcome = match request {
        Request::Load { target, .. } => Outcome::Loaded(Box::new(load(host, target).await)),
        Request::AnswerQuestion {
            session,
            task,
            id,
            action,
            values,
            ..
        } => {
            let call = Call::AnswerQuestion {
                session,
                task,
                id,
                action,
                values,
            };
            Outcome::Written(write(host, call).await)
        }
        Request::AnswerWorkflow {
            session,
            run,
            node,
            step,
            text,
            ..
        } => Outcome::Written(answer_workflow(host, session, run, node, step, text).await),
        Request::DecideAcp { id, choice, .. } => {
            Outcome::Written(write(host, Call::DecideAcp { id, choice }).await)
        }
        Request::Decide { id, allow, .. } => {
            let call = Call::Decide { id, allow };
            Outcome::Written(write(host, call).await)
        }
    };
    Message {
        seq,
        epoch,
        outcome,
    }
}

async fn load(host: &Host, target: Target) -> Loaded {
    match target {
        Target::AgentQuestion { session, reference } => {
            let result = match host
                .call(Call::History {
                    session: session.clone(),
                })
                .await
            {
                Ok(Reply::History(tasks)) => resolve_agent_question(&session, &reference, &tasks),
                Ok(_) => Err("Server 返回了无效的历史记录。".into()),
                Err(error) => Err(crate::connection::user_error(&error.to_string())),
            };
            Loaded::AgentQuestion(result)
        }
        Target::WorkflowQuestion {
            session,
            run: reference,
        } => {
            let result = match host
                .call(Call::Workflow {
                    action: FlowAction::Inspect {
                        run: reference.clone(),
                    },
                })
                .await
            {
                Ok(Reply::RunDetail { run, .. }) => {
                    resolve_workflow_question(&session, &reference, run)
                }
                Ok(_) => Err("Server 返回了无效的运行记录。".into()),
                Err(error) => Err(crate::connection::user_error(&error.to_string())),
            };
            Loaded::WorkflowQuestion(result)
        }
        Target::Permission { session, reference } => {
            let history = host
                .call(Call::History {
                    session: session.clone(),
                })
                .await;
            let approvals = host
                .call(Call::Approvals {
                    session: session.clone(),
                })
                .await;
            let result = match (history, approvals) {
                (Ok(Reply::History(tasks)), Ok(Reply::Approvals(approvals))) => {
                    resolve_permission(&session, &reference, &tasks, &approvals)
                }
                (Err(error), _) | (_, Err(error)) => {
                    Err(crate::connection::user_error(&error.to_string()))
                }
                _ => Err("Server 返回了无效的审批记录。".into()),
            };
            Loaded::Permission(result)
        }
    }
}

async fn answer_workflow(
    host: &Host,
    session: String,
    run_id: String,
    node: String,
    step: Option<i64>,
    text: String,
) -> Result<(), String> {
    validate_workflow_answer(&node, &text)?;
    let inspected = host
        .call(Call::Workflow {
            action: FlowAction::Inspect {
                run: run_id.clone(),
            },
        })
        .await
        .map_err(|error| crate::connection::user_error(&error.to_string()))?;
    let Reply::RunDetail { run, .. } = inspected else {
        return Err("Server 返回了无效的运行记录。".into());
    };
    let view = resolve_workflow_question(&session, &run_id, run)?;
    validate_workflow_submission(&view, &node, step, &text)?;
    let action = match step {
        Some(step) => FlowAction::AnswerStep {
            run: run_id,
            node,
            step,
            text,
        },
        None => FlowAction::Answer {
            run: run_id,
            node,
            text,
        },
    };
    match host.call(Call::Workflow { action }).await {
        Ok(Reply::Run(_)) => Ok(()),
        Ok(_) => Err("Server 返回了无效的结果。".into()),
        Err(error) => Err(write_error(
            "回答未提交。问题节点或运行状态可能已变化。",
            &error.to_string(),
        )),
    }
}

async fn write(host: &Host, call: Call) -> Result<(), String> {
    let conflict = match &call {
        Call::AnswerQuestion { .. } => {
            "回答未提交。请检查问题是否仍在等待，确认填写范围并移除敏感内容。"
        }
        Call::Decide { .. } | Call::DecideAcp { .. } => {
            "审批未提交。该请求可能已处理或状态已变化。"
        }
        _ => "操作未提交。目标可能已处理或状态已变化。",
    };
    match host.call(call).await {
        Ok(Reply::Ok) => Ok(()),
        Ok(_) => Err("Server 返回了无效的结果。".into()),
        Err(error) => Err(write_error(conflict, &error.to_string())),
    }
}

fn write_error(conflict: &str, detail: &str) -> String {
    if detail.contains("400 ") {
        conflict.into()
    } else {
        crate::connection::user_error(detail)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use aster_protocol::{Choice, Field, FieldKind, QuestionForm};

    fn question(id: &str, state: &str) -> AgentQuestion {
        AgentQuestion {
            id: id.into(),
            agent: "CLI".into(),
            form: QuestionForm {
                message: "Continue?".into(),
                fields: vec![Field {
                    key: "scope".into(),
                    label: "Scope".into(),
                    description: String::new(),
                    kind: FieldKind::Select,
                    required: true,
                    free_text: false,
                    options: vec![Choice {
                        value: "both".into(),
                        label: "Both".into(),
                        hint: String::new(),
                    }],
                    min: None,
                    max: None,
                    initial: vec!["both".into()],
                }],
            },
            state: state.into(),
        }
    }

    fn task(id: &str, session: &str, state: &str, questions: Vec<AgentQuestion>) -> Task {
        Task {
            id: id.into(),
            steerable: false,
            steering: vec![],
            questions,
            progress: Default::default(),
            session: session.into(),
            prompt: String::new(),
            output: String::new(),
            state: state.into(),
            error: None,
            approval: None,
            approval_details: None,
            decision: None,
            files: vec![],
            memories: vec![],
        }
    }

    fn approval(id: &str, session: &str, state: &str) -> Approval {
        Approval {
            id: id.into(),
            session: session.into(),
            kind: "file_write".into(),
            details: "{}".into(),
            state: state.into(),
            decision: None,
        }
    }

    fn run(
        id: &str,
        session: &str,
        state: &str,
        node: Option<&str>,
        question: Option<&str>,
    ) -> FlowRun {
        FlowRun {
            id: id.into(),
            session: session.into(),
            flow: "flow".into(),
            name: "Inbox".into(),
            node: node.map(str::to_owned),
            state: state.into(),
            paused: false,
            task: None,
            approval: None,
            question: question.map(str::to_owned),
            question_step: None,
            output: String::new(),
            error: None,
            updated: 0,
        }
    }

    #[test]
    fn agent_question_requires_the_exact_pending_reference_on_a_running_task() {
        let tasks = vec![
            task(
                "old",
                "s1",
                "completed",
                vec![question("resolved", "accepted")],
            ),
            task(
                "live",
                "s1",
                "running",
                vec![question("pending", "pending")],
            ),
        ];
        let view = resolve_agent_question("s1", "pending", &tasks).unwrap();
        assert_eq!(view.task, "live");
        assert_eq!(view.question.id, "pending");
        assert!(resolve_agent_question("s1", "resolved", &tasks).is_err());
        assert!(resolve_agent_question("s1", "other", &tasks).is_err());
        assert!(resolve_agent_question("s2", "pending", &tasks).is_err());

        let stopped = vec![task(
            "live",
            "s1",
            "interrupted",
            vec![question("pending", "pending")],
        )];
        assert!(resolve_agent_question("s1", "pending", &stopped).is_err());

        let ambiguous = vec![
            task("a", "s1", "running", vec![question("pending", "pending")]),
            task("b", "s1", "running", vec![question("pending", "pending")]),
        ];
        assert!(resolve_agent_question("s1", "pending", &ambiguous).is_err());
    }

    #[test]
    fn permission_requires_one_pending_target_across_history_and_approvals() {
        let mut task_approval = task("task", "s1", "running", vec![]);
        task_approval.approval = Some("task-pending".into());
        task_approval.approval_details = Some("Allow command?".into());
        let tasks = vec![task_approval];
        let approvals = vec![
            approval("row-pending", "s1", "pending"),
            approval("row-done", "s1", "completed"),
        ];

        let row = resolve_permission("s1", "row-pending", &tasks, &approvals).unwrap();
        assert_eq!(row.approval.id, "row-pending");
        assert_eq!(row.approval.kind, "file_write");
        let task_view = resolve_permission("s1", "task-pending", &tasks, &approvals).unwrap();
        assert_eq!(task_view.approval.kind, "agent");
        assert_eq!(task_view.approval.details, "Allow command?");

        assert!(resolve_permission("s1", "row-done", &tasks, &approvals).is_err());
        assert!(resolve_permission("s1", "missing", &tasks, &approvals).is_err());
        assert!(resolve_permission("s2", "row-pending", &tasks, &approvals).is_err());

        let stopped = vec![task("stopped", "s1", "interrupted", vec![])];
        let mut stopped = stopped;
        stopped[0].approval = Some("task-pending".into());
        assert!(resolve_permission("s1", "task-pending", &stopped, &approvals).is_err());

        let mut both = tasks.clone();
        both[0].approval = Some("row-pending".into());
        assert!(resolve_permission("s1", "row-pending", &both, &approvals).is_err());

        for decision in [true, false] {
            let mut decided = task("decided", "s1", "running", vec![]);
            decided.approval = Some("task-decided".into());
            decided.decision = Some(decision);
            assert!(
                resolve_permission("s1", "task-decided", &[decided], &approvals).is_err(),
                "decision={decision}"
            );
        }
    }

    #[test]
    fn workflow_question_checks_run_identity_state_node_question_and_paused() {
        let ok = resolve_workflow_question(
            "s1",
            "run",
            run("run", "s1", "question", Some("ask"), Some("Continue?")),
        )
        .unwrap();
        assert!(ok.answerable());
        assert_eq!(ok.node(), Some("ask"));
        assert_eq!(ok.question(), Some("Continue?"));

        let mut paused = run("run", "s1", "question", Some("ask"), Some("Continue?"));
        paused.paused = true;
        let view = resolve_workflow_question("s1", "run", paused).unwrap();
        assert!(!view.answerable());
        assert!(validate_workflow_submission(&view, "ask", None, "yes").is_err());

        assert!(
            resolve_workflow_question(
                "s1",
                "other",
                run("run", "s1", "question", Some("ask"), Some("Continue?")),
            )
            .is_err()
        );
        assert!(
            resolve_workflow_question(
                "s2",
                "run",
                run("run", "s1", "question", Some("ask"), Some("Continue?")),
            )
            .is_err()
        );
        assert!(
            resolve_workflow_question(
                "s1",
                "run",
                run("run", "s1", "completed", Some("ask"), Some("Continue?")),
            )
            .is_err()
        );
        assert!(
            resolve_workflow_question(
                "s1",
                "run",
                run("run", "s1", "question", None, Some("Continue?")),
            )
            .is_err()
        );
        assert!(resolve_workflow_question(
            "s1",
            "run",
            run("run", "s1", "question", Some("ask"), None),
        )
        .is_err());
    }

    #[test]
    fn workflow_answer_requires_non_empty_bounded_text_and_current_node() {
        let view = resolve_workflow_question(
            "s1",
            "run",
            run("run", "s1", "question", Some("ask"), Some("Continue?")),
        )
        .unwrap();
        assert!(validate_workflow_answer("ask", "yes").is_ok());
        assert!(validate_workflow_answer("", "yes").is_err());
        assert!(validate_workflow_answer("ask", " \n").is_err());
        assert!(validate_workflow_answer("ask", &"x".repeat(MAX_WORKFLOW_ANSWER + 1)).is_err());
        assert!(validate_workflow_submission(&view, "ask", None, "yes").is_ok());
        assert!(validate_workflow_submission(&view, "next", None, "yes").is_err());
    }

    #[test]
    fn repeated_workflow_question_rejects_stale_answers_even_for_the_same_node() {
        let mut run = run("run", "s1", "question", Some("ask"), Some("Continue?"));
        run.question_step = Some(99);
        let view = resolve_workflow_question("s1", "run", run).unwrap();
        assert!(validate_workflow_submission(&view, "ask", None, "yes").is_err());
        assert!(validate_workflow_submission(&view, "ask", Some(88), "yes").is_err());
        assert!(validate_workflow_submission(&view, "ask", Some(99), "yes").is_ok());
    }

    #[test]
    fn request_marks_only_writes_and_next_follows_the_submitted_order() {
        let target = Target::AgentQuestion {
            session: "s".into(),
            reference: "q".into(),
        };
        let load = Request::Load {
            seq: 5,
            epoch: 3,
            target: target.clone(),
        };
        assert!(!load.write());
        assert_eq!(load.seq(), 5);
        assert_eq!(load.epoch(), 3);
        let decide = Request::Decide {
            seq: 5,
            epoch: 4,
            id: "a".into(),
            allow: true,
        };
        assert!(decide.write());
        assert_eq!(decide.seq(), 5);
        assert_eq!(decide.epoch(), 4);

        let notices = vec![
            Notice {
                seq: 7,
                session: "s".into(),
                title: "seven".into(),
                kind: "TaskCompleted".into(),
                created: 0,
                seen: false,
                waiting: false,
                reference: None,
                version: None,
                snooze_until: None,
            },
            Notice {
                seq: 3,
                session: "s".into(),
                title: "three".into(),
                kind: "TaskCompleted".into(),
                created: 0,
                seen: false,
                waiting: false,
                reference: None,
                version: None,
                snooze_until: None,
            },
        ];
        assert_eq!(next_in_order(&[7, 5, 3], 5, &notices), Some(3));
        assert_eq!(next_in_order(&[7, 5], 5, &notices), None);
        assert_eq!(next_in_order(&[7, 5, 3], 9, &notices), None);
    }
}
