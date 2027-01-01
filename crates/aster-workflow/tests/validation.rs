use aster_protocol::{Format, Node, ParallelBranch, Step, Workflow};
use aster_workflow::{MAX_BRANCHES, MAX_ROUNDS, edges, validate};
use uuid::Uuid;

fn node(key: &str, next: Option<&str>, step: Step) -> Node {
    Node {
        key: key.into(),
        next: next.map(str::to_owned),
        step,
    }
}

fn workflow(nodes: Vec<Node>) -> Workflow {
    Workflow {
        id: Uuid::new_v4().to_string(),
        name: "Validation".into(),
        revision: 0,
        nodes,
    }
}

fn branch(agent: &str, prompt: &str) -> ParallelBranch {
    ParallelBranch {
        agent: agent.into(),
        prompt: prompt.into(),
        worktree_session: None,
    }
}

fn parallel_workflow(branches: usize) -> Workflow {
    workflow(vec![node(
        "fan",
        None,
        Step::Parallel {
            branches: (0..branches)
                .map(|index| branch("worker", &format!("task {index}")))
                .collect(),
        },
    )])
}

fn repeat_workflow(rounds: u8, target: &str) -> Workflow {
    workflow(vec![
        node(
            "work",
            Some("loop"),
            Step::Agent {
                agent: "worker".into(),
                prompt: "work".into(),
            },
        ),
        node(
            "loop",
            None,
            Step::Repeat {
                target: target.into(),
                rounds,
                until: None,
            },
        ),
    ])
}

#[test]
fn parallel_branch_bounds_agents_sessions_and_prompts() {
    let agents = ["worker".to_string()];
    for (count, ok) in [
        (1, false),
        (2, true),
        (MAX_BRANCHES, true),
        (MAX_BRANCHES + 1, false),
    ] {
        assert_eq!(
            validate(&parallel_workflow(count), &agents).is_ok(),
            ok,
            "branch count {count}"
        );
    }

    let mut unregistered = parallel_workflow(2);
    let Step::Parallel { branches } = &mut unregistered.nodes[0].step else {
        panic!("expected parallel node");
    };
    branches[1].agent = "missing".into();
    assert!(validate(&unregistered, &agents).is_err());

    let mut duplicate = parallel_workflow(2);
    let Step::Parallel { branches } = &mut duplicate.nodes[0].step else {
        panic!("expected parallel node");
    };
    let shared = Uuid::new_v4().to_string();
    branches[0].worktree_session = Some(shared.clone());
    branches[1].worktree_session = Some(shared);
    assert!(validate(&duplicate, &agents).is_err());

    let mut distinct = parallel_workflow(2);
    let Step::Parallel { branches } = &mut distinct.nodes[0].step else {
        panic!("expected parallel node");
    };
    branches[0].worktree_session = Some(Uuid::new_v4().to_string());
    branches[1].worktree_session = Some(Uuid::new_v4().to_string());
    validate(&distinct, &agents).unwrap();

    let mut invalid_session = parallel_workflow(2);
    let Step::Parallel { branches } = &mut invalid_session.nodes[0].step else {
        panic!("expected parallel node");
    };
    branches[0].worktree_session = Some("not-a-uuid".into());
    assert!(validate(&invalid_session, &agents).is_err());

    let mut empty_prompt = parallel_workflow(2);
    let Step::Parallel { branches } = &mut empty_prompt.nodes[0].step else {
        panic!("expected parallel node");
    };
    branches[1].prompt = " \t ".into();
    assert!(validate(&empty_prompt, &agents).is_err());
}

#[test]
fn repeat_round_limits_and_target_checks() {
    let agents = ["worker".to_string()];
    for (rounds, ok) in [
        (1, false),
        (2, true),
        (MAX_ROUNDS, true),
        (MAX_ROUNDS + 1, false),
    ] {
        assert_eq!(
            validate(&repeat_workflow(rounds, "work"), &agents).is_ok(),
            ok,
            "rounds {rounds}"
        );
    }

    let mut self_target = repeat_workflow(2, "work");
    self_target.nodes[1].step = Step::Repeat {
        target: "loop".into(),
        rounds: 2,
        until: None,
    };
    assert!(validate(&self_target, &agents).is_err());

    assert!(validate(&repeat_workflow(2, ""), &agents).is_err());
    assert!(validate(&repeat_workflow(2, "missing"), &agents).is_err());
}

#[test]
fn repeat_target_must_dominate_approval_alternate_paths() {
    let flow = workflow(vec![
        node(
            "gate",
            Some("work"),
            Step::Approval {
                message: "go?".into(),
                on_deny: Some("loop".into()),
            },
        ),
        node(
            "work",
            Some("loop"),
            Step::Agent {
                agent: "worker".into(),
                prompt: "work".into(),
            },
        ),
        node(
            "loop",
            None,
            Step::Repeat {
                target: "work".into(),
                rounds: 2,
                until: None,
            },
        ),
    ]);
    let error = validate(&flow, &["worker".to_string()])
        .expect_err("deny alternate bypasses the repeat target");
    assert!(
        error.to_string().contains("repeat target must precede"),
        "{error}"
    );
}

#[test]
fn repeat_valid_target_and_non_repeat_cycles() {
    let agents = ["worker".to_string()];
    let legal = workflow(vec![
        node(
            "start",
            Some("step"),
            Step::Agent {
                agent: "worker".into(),
                prompt: "start".into(),
            },
        ),
        node(
            "step",
            Some("loop"),
            Step::Agent {
                agent: "worker".into(),
                prompt: "step".into(),
            },
        ),
        node(
            "loop",
            None,
            Step::Repeat {
                target: "start".into(),
                rounds: 2,
                until: None,
            },
        ),
    ]);
    validate(&legal, &agents).unwrap();

    let cycle = workflow(vec![
        node(
            "start",
            Some("a"),
            Step::Condition {
                contains: "go".into(),
                otherwise: "exit".into(),
            },
        ),
        node(
            "a",
            Some("b"),
            Step::Agent {
                agent: "worker".into(),
                prompt: "a".into(),
            },
        ),
        node(
            "b",
            Some("a"),
            Step::Artifact {
                title: "Output".into(),
                format: Format::Text,
            },
        ),
        node(
            "exit",
            None,
            Step::Artifact {
                title: "Done".into(),
                format: Format::Text,
            },
        ),
    ]);
    let error = validate(&cycle, &agents).expect_err("plain back edge must be rejected");
    assert!(error.to_string().contains("workflow cycle"), "{error}");
}

#[test]
fn repeat_budget_limits_steps_and_tasks_separately() {
    let agents = ["worker".to_string()];

    let mut step_heavy = vec![node(
        "work",
        Some("r0"),
        Step::Agent {
            agent: "worker".into(),
            prompt: "work".into(),
        },
    )];
    for index in 0..13 {
        step_heavy.push(Node {
            key: format!("r{index}"),
            next: (index + 1 < 13).then(|| format!("r{}", index + 1)),
            step: Step::Repeat {
                target: "work".into(),
                rounds: MAX_ROUNDS,
                until: None,
            },
        });
    }
    let error = validate(&workflow(step_heavy), &agents).expect_err("step budget exceeded");
    assert!(error.to_string().contains("round budget"), "{error}");

    let mut task_heavy = Vec::new();
    for index in 0..7 {
        task_heavy.push(Node {
            key: format!("a{index}"),
            next: Some(if index < 6 {
                format!("a{}", index + 1)
            } else {
                "r0".into()
            }),
            step: Step::Agent {
                agent: "worker".into(),
                prompt: format!("task {index}"),
            },
        });
    }
    task_heavy.push(Node {
        key: "r0".into(),
        next: Some("r1".into()),
        step: Step::Repeat {
            target: "a0".into(),
            rounds: MAX_ROUNDS,
            until: None,
        },
    });
    task_heavy.push(Node {
        key: "r1".into(),
        next: None,
        step: Step::Repeat {
            target: "a0".into(),
            rounds: MAX_ROUNDS,
            until: None,
        },
    });
    let error = validate(&workflow(task_heavy), &agents).expect_err("task budget exceeded");
    assert!(error.to_string().contains("round budget"), "{error}");
}

#[test]
fn edges_include_alternate_and_repeat_routes() {
    let approval = node(
        "gate",
        Some("allow"),
        Step::Approval {
            message: "go?".into(),
            on_deny: Some("deny".into()),
        },
    );
    assert_eq!(
        edges(&approval).cloned().collect::<Vec<_>>(),
        vec!["allow", "deny"]
    );
    let repeat = node(
        "loop",
        Some("after"),
        Step::Repeat {
            target: "work".into(),
            rounds: 2,
            until: None,
        },
    );
    assert_eq!(
        edges(&repeat).cloned().collect::<Vec<_>>(),
        vec!["after", "work"]
    );
    let condition = node(
        "choose",
        Some("yes"),
        Step::Condition {
            contains: "ok".into(),
            otherwise: "no".into(),
        },
    );
    assert_eq!(
        edges(&condition).cloned().collect::<Vec<_>>(),
        vec!["yes", "no"]
    );
}
