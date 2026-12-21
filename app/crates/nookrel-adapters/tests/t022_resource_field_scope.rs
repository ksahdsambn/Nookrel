use nookrel_adapters::authz::{Action, PolicyFlags, ProjectRole, SubjectContext};
use nookrel_adapters::scope_guard::{
    Channel, DelegationScope, FieldPolicy, OperationMode, ScopedRequest, ScopedResource,
    UniformNotFound, aggregate_and_count_safe, can_access_field, can_access_resource,
    lookup_resource_uniform,
};
use std::collections::{BTreeMap, HashMap, HashSet};

fn sample_store() -> Vec<ScopedResource> {
    let mut pols = HashMap::new();
    pols.insert("name".to_owned(), FieldPolicy::ordinary());
    pols.insert(
        "salary".to_owned(),
        FieldPolicy {
            sensitive: true,
            can_read: true,
            can_edit: false,
            can_export: false,
            can_send_to_model: false,
            visible_to_agent: false,
        },
    );
    pols.insert(
        "secret_note".to_owned(),
        FieldPolicy::restricted_sensitive(),
    );

    let make_res = |proj: &str, uid: &str, salary_val: i64, secret: &str| {
        let mut fields = BTreeMap::new();
        fields.insert("name".to_owned(), "SameTitle".to_owned());
        fields.insert("salary".to_owned(), salary_val.to_string());
        fields.insert("secret_note".to_owned(), secret.to_owned());
        let mut nums = BTreeMap::new();
        nums.insert("salary".to_owned(), salary_val);
        nums.insert("qty".to_owned(), 10);
        ScopedResource {
            project_uid: proj.to_owned(),
            resource_uid: uid.to_owned(),
            title: "SameTitle".to_owned(),
            fields,
            numeric_fields: nums,
            field_policies: pols.clone(),
        }
    };

    vec![
        make_res("prj-a", "res-1", 1000, "top-secret-a"),
        make_res("prj-b", "res-1", 9000, "top-secret-b"), // SAME name & resource_uid in another project!
    ]
}

#[test]
fn c01_resource_field_channel_and_delegation_intersection_modes() {
    let mut editor = SubjectContext {
        subject_uid: "u-editor".to_owned(),
        is_active: true,
        is_agent: false,
        is_root_admin: false,
        can_create_project: false,
        project_role: Some(ProjectRole::Editor),
        explicit_denies: HashSet::new(),
        flags: PolicyFlags {
            allow_export: true,
            ..Default::default()
        },
    };
    let salary_pol = FieldPolicy {
        sensitive: true,
        can_read: true,
        can_edit: false,
        can_export: false,
        can_send_to_model: false,
        visible_to_agent: false,
    };

    // Human editor: Read allowed, Edit/Export/OutboundModel denied on `salary`!
    let mk_req = |subj: &SubjectContext, ch: Channel, mode: OperationMode, del| ScopedRequest {
        subject: subj.clone(),
        channel: ch,
        mode,
        delegation: del,
    };
    assert!(can_access_field(
        &mk_req(&editor, Channel::Web, OperationMode::Read, None),
        &salary_pol
    ));
    assert!(!can_access_field(
        &mk_req(&editor, Channel::Web, OperationMode::Edit, None),
        &salary_pol
    ));
    assert!(!can_access_field(
        &mk_req(&editor, Channel::Web, OperationMode::Export, None),
        &salary_pol
    ));
    assert!(!can_access_field(
        &mk_req(
            &editor,
            Channel::AiModelOutbound,
            OperationMode::OutboundModel,
            None
        ),
        &salary_pol
    ));

    // Delegation narrows channel to RestApi and mode to Read on prj-a/res-1 only
    let del = Some(DelegationScope {
        allowed_projects: HashSet::from(["prj-a".to_owned()]),
        allowed_resources: Some(HashSet::from(["res-1".to_owned()])),
        allowed_channels: HashSet::from([Channel::RestApi]),
        allowed_modes: HashSet::from([OperationMode::Read]),
    });
    assert!(can_access_resource(
        &mk_req(&editor, Channel::RestApi, OperationMode::Read, del.clone()),
        "prj-a",
        "res-1"
    ));
    assert!(!can_access_resource(
        &mk_req(&editor, Channel::Mcp, OperationMode::Read, del.clone()),
        "prj-a",
        "res-1"
    ));
    assert!(!can_access_resource(
        &mk_req(&editor, Channel::RestApi, OperationMode::Edit, del.clone()),
        "prj-a",
        "res-1"
    ));
    assert!(!can_access_resource(
        &mk_req(&editor, Channel::RestApi, OperationMode::Read, del),
        "prj-b",
        "res-1"
    ));

    // Agent with Read grant still cannot see `salary` (`visible_to_agent = false`)
    editor.is_agent = true;
    editor.project_role = Some(ProjectRole::Agent);
    editor
        .flags
        .agent_granted_actions
        .insert(Action::ViewProject);
    assert!(!can_access_field(
        &mk_req(&editor, Channel::Mcp, OperationMode::Read, None),
        &salary_pol
    ));
}

#[test]
fn c02_cross_project_uniform_not_found_and_non_leaking_aggregation() {
    let store = sample_store();
    let authorized_only_a = HashSet::from(["prj-a".to_owned()]);

    let req_read = ScopedRequest {
        subject: SubjectContext {
            subject_uid: "u-viewer".to_owned(),
            is_active: true,
            is_agent: false,
            is_root_admin: false,
            can_create_project: false,
            project_role: Some(ProjectRole::Viewer),
            explicit_denies: HashSet::new(),
            flags: PolicyFlags::default(),
        },
        channel: Channel::Web,
        mode: OperationMode::Read,
        delegation: None,
    };

    // 1. Authorized project A returns redacted view (`secret_note` omitted, `name` & `salary` present)
    let view_a =
        lookup_resource_uniform(&store, &req_read, &authorized_only_a, "prj-a", "res-1").unwrap();
    assert_eq!(view_a.project_uid, "prj-a");
    assert!(view_a.fields.contains_key("name"));
    assert!(view_a.fields.contains_key("salary"));
    assert!(!view_a.fields.contains_key("secret_note"));

    // 2. Unauthorized project B (same name & id!) vs nonexistent ID return IDENTICAL UniformNotFound
    let err_unauth =
        lookup_resource_uniform(&store, &req_read, &authorized_only_a, "prj-b", "res-1")
            .unwrap_err();
    let err_missing =
        lookup_resource_uniform(&store, &req_read, &authorized_only_a, "prj-a", "res-999")
            .unwrap_err();
    assert_eq!(err_unauth, UniformNotFound);
    assert_eq!(err_missing, UniformNotFound);
    assert_eq!(err_unauth.to_string(), err_missing.to_string());

    // 3. Cross-project aggregation ONLY includes prj-a (never leaks prj-b's 9000 or count!)
    let agg_human = aggregate_and_count_safe(&store, &req_read, &authorized_only_a, "salary", None);
    assert_eq!(agg_human.visible_count, 1);
    assert_eq!(agg_human.sum, 1000);

    // 4. Filter-count oracle on restricted `secret_note` yields 0 matches (cannot infer hidden value!)
    let agg_oracle = aggregate_and_count_safe(
        &store,
        &req_read,
        &authorized_only_a,
        "qty",
        Some(("secret_note", "top-secret-a")),
    );
    assert_eq!(agg_oracle.visible_count, 0);
    assert_eq!(agg_oracle.sum, 0);

    // 5. Agent aggregating restricted `salary` gets sum=0 (sensitive field not leaked via sum!)
    let req_agent = ScopedRequest {
        subject: SubjectContext {
            subject_uid: "agt-1".to_owned(),
            is_active: true,
            is_agent: true,
            is_root_admin: false,
            can_create_project: false,
            project_role: Some(ProjectRole::Agent),
            explicit_denies: HashSet::new(),
            flags: PolicyFlags {
                agent_granted_actions: HashSet::from([Action::ViewProject]),
                ..Default::default()
            },
        },
        channel: Channel::Mcp,
        mode: OperationMode::Read,
        delegation: None,
    };
    let agg_agent =
        aggregate_and_count_safe(&store, &req_agent, &authorized_only_a, "salary", None);
    assert_eq!(agg_agent.visible_count, 1);
    assert_eq!(agg_agent.sum, 0);
}
