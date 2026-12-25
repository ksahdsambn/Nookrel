use nookrel_adapters::authz::{
    Action, AuthzDecision, AuthzError, PolicyFlags, ProjectAuthzService, ProjectRole,
    SubjectContext, evaluate_policy,
};
use nookrel_adapters::bootstrap::{BootstrapService, InitRequest};
use nookrel_adapters::db::DbPool;
use nookrel_adapters::identity::BoundedArgon2Hasher;
use nookrel_adapters::onboarding::OnboardingService;
use std::collections::HashSet;
use std::fs;
use std::path::PathBuf;

fn temp_dir(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "nookrel-t021-{}-{}-{}",
        label,
        std::process::id(),
        time::OffsetDateTime::now_utc().unix_timestamp_nanos()
    ));
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

fn synth_subject(role: Option<ProjectRole>, is_root: bool, is_agent: bool) -> SubjectContext {
    SubjectContext {
        subject_uid: "sub-test".to_owned(),
        is_active: true,
        is_agent,
        is_root_admin: is_root,
        can_create_project: false,
        project_role: role,
        explicit_denies: HashSet::new(),
        flags: PolicyFlags::default(),
    }
}

#[test]
fn c01_prd_3_2_full_role_matrix_verification() {
    let p_admin = synth_subject(Some(ProjectRole::ProjectAdmin), false, false);
    let root_admin = synth_subject(Some(ProjectRole::ProjectAdmin), true, false);
    let editor = synth_subject(Some(ProjectRole::Editor), false, false);
    let viewer = synth_subject(Some(ProjectRole::Viewer), false, false);
    let agent_default = synth_subject(Some(ProjectRole::Agent), false, true);
    let non_member = synth_subject(None, false, false);

    // Row 1: ViewProject
    assert_eq!(
        evaluate_policy(&p_admin, Action::ViewProject),
        AuthzDecision::Allow
    );
    assert_eq!(
        evaluate_policy(&editor, Action::ViewProject),
        AuthzDecision::Allow
    );
    assert_eq!(
        evaluate_policy(&viewer, Action::ViewProject),
        AuthzDecision::Allow
    );
    assert!(matches!(
        evaluate_policy(&agent_default, Action::ViewProject),
        AuthzDecision::Deny(_)
    ));
    assert!(matches!(
        evaluate_policy(&non_member, Action::ViewProject),
        AuthzDecision::Deny(_)
    ));

    // Row 2: EditContent
    assert_eq!(
        evaluate_policy(&p_admin, Action::EditContent),
        AuthzDecision::Allow
    );
    assert_eq!(
        evaluate_policy(&editor, Action::EditContent),
        AuthzDecision::Allow
    );
    assert!(matches!(
        evaluate_policy(&viewer, Action::EditContent),
        AuthzDecision::Deny(_)
    ));
    assert!(matches!(
        evaluate_policy(&agent_default, Action::EditContent),
        AuthzDecision::Deny(_)
    ));

    // Row 3: ExportDownload (project policy for editor/viewer, default off for agent)
    assert_eq!(
        evaluate_policy(&p_admin, Action::ExportDownload),
        AuthzDecision::Allow
    );
    assert!(matches!(
        evaluate_policy(&editor, Action::ExportDownload),
        AuthzDecision::Deny(_)
    ));
    let mut editor_exp = editor.clone();
    editor_exp.flags.allow_export = true;
    assert_eq!(
        evaluate_policy(&editor_exp, Action::ExportDownload),
        AuthzDecision::Allow
    );
    assert!(matches!(
        evaluate_policy(&viewer, Action::ExportDownload),
        AuthzDecision::Deny(_)
    ));
    assert!(matches!(
        evaluate_policy(&agent_default, Action::ExportDownload),
        AuthzDecision::Deny(_)
    ));

    // Row 4: DeleteOrRestore (own content by policy for editor)
    assert_eq!(
        evaluate_policy(&p_admin, Action::DeleteOrRestore),
        AuthzDecision::Allow
    );
    assert!(matches!(
        evaluate_policy(&editor, Action::DeleteOrRestore),
        AuthzDecision::Deny(_)
    ));
    let mut editor_del = editor.clone();
    editor_del.flags.allow_delete_own = true;
    editor_del.flags.is_own_content = true;
    assert_eq!(
        evaluate_policy(&editor_del, Action::DeleteOrRestore),
        AuthzDecision::Allow
    );
    assert!(matches!(
        evaluate_policy(&viewer, Action::DeleteOrRestore),
        AuthzDecision::Deny(_)
    ));
    assert!(matches!(
        evaluate_policy(&agent_default, Action::DeleteOrRestore),
        AuthzDecision::Deny(_)
    ));

    // Row 5: EditSharedLayout
    assert_eq!(
        evaluate_policy(&p_admin, Action::EditSharedLayout),
        AuthzDecision::Allow
    );
    assert!(matches!(
        evaluate_policy(&editor, Action::EditSharedLayout),
        AuthzDecision::Deny(_)
    ));
    let mut editor_lay = editor.clone();
    editor_lay.flags.allow_shared_layout = true;
    assert_eq!(
        evaluate_policy(&editor_lay, Action::EditSharedLayout),
        AuthzDecision::Allow
    );
    assert!(matches!(
        evaluate_policy(&viewer, Action::EditSharedLayout),
        AuthzDecision::Deny(_)
    ));
    assert!(matches!(
        evaluate_policy(&agent_default, Action::EditSharedLayout),
        AuthzDecision::Deny(_)
    ));

    // Row 6: ManageMembers
    assert_eq!(
        evaluate_policy(&p_admin, Action::ManageMembers),
        AuthzDecision::Allow
    );
    assert!(matches!(
        evaluate_policy(&editor, Action::ManageMembers),
        AuthzDecision::Deny(_)
    ));
    assert!(matches!(
        evaluate_policy(&viewer, Action::ManageMembers),
        AuthzDecision::Deny(_)
    ));
    assert!(matches!(
        evaluate_policy(&agent_default, Action::ManageMembers),
        AuthzDecision::Deny(_)
    ));

    // Row 7: ArchiveDeleteProject (NEVER allowed for Editor, Viewer, or Agent)
    assert_eq!(
        evaluate_policy(&p_admin, Action::ArchiveDeleteProject),
        AuthzDecision::Allow
    );
    assert!(matches!(
        evaluate_policy(&editor, Action::ArchiveDeleteProject),
        AuthzDecision::Deny(_)
    ));
    assert!(matches!(
        evaluate_policy(&viewer, Action::ArchiveDeleteProject),
        AuthzDecision::Deny(_)
    ));
    let mut agent_escalated = agent_default.clone();
    agent_escalated.project_role = Some(ProjectRole::ProjectAdmin);
    agent_escalated.is_root_admin = true; // must be ignored for agents!
    assert!(matches!(
        evaluate_policy(&agent_escalated, Action::ArchiveDeleteProject),
        AuthzDecision::Deny(_)
    ));

    // Row 8: ConfigureGlobalSecretsBackup (ONLY root team admin, never project_admin or agent)
    assert_eq!(
        evaluate_policy(&root_admin, Action::ConfigureGlobalSecretsBackup),
        AuthzDecision::Allow
    );
    assert!(matches!(
        evaluate_policy(&p_admin, Action::ConfigureGlobalSecretsBackup),
        AuthzDecision::Deny(_)
    ));
    assert!(matches!(
        evaluate_policy(&editor, Action::ConfigureGlobalSecretsBackup),
        AuthzDecision::Deny(_)
    ));
    assert!(matches!(
        evaluate_policy(&viewer, Action::ConfigureGlobalSecretsBackup),
        AuthzDecision::Deny(_)
    ));
    assert!(matches!(
        evaluate_policy(&agent_escalated, Action::ConfigureGlobalSecretsBackup),
        AuthzDecision::Deny(_)
    ));

    // Explicit deny ALWAYS wins even over root_admin!
    let mut root_denied = root_admin.clone();
    root_denied.explicit_denies.insert(Action::EditContent);
    assert_eq!(
        evaluate_policy(&root_denied, Action::EditContent),
        AuthzDecision::Deny("explicit_deny")
    );
}

#[tokio::test]
async fn c02_independent_team_create_project_and_explicit_deny_in_db() {
    let dir = temp_dir("c02");
    let pool = DbPool::open(&dir.join("rbac.db"), 1, 16).unwrap();
    let hasher = BoundedArgon2Hasher::single_core_default();

    let boot = BootstrapService::new(pool.clone(), hasher.clone(), Some("boot-t021"));
    let init = boot
        .initialize(InitRequest {
            request_id: "b1".to_owned(),
            init_token: "boot-t021".to_owned(),
            team_name: "Nookrel".to_owned(),
            admin_username: "root_adm".to_owned(),
            admin_email: None,
            admin_password: "RootPassword#2026".to_owned(),
            visitor_locale: Some("zh-CN".to_owned()),
        })
        .await
        .unwrap();

    let onb = OnboardingService::new(pool.clone(), hasher);
    let editor_user = onb
        .admin_create_user(
            init.admin_user.id,
            "u-ed",
            "proj_editor",
            None,
            "EditorPass#2026",
            "member",
            Some("zh-CN"),
        )
        .await
        .unwrap();

    let svc = ProjectAuthzService::new(pool.clone());

    // Root admin creates project 1 and makes `proj_editor` an Editor on it
    let p1 = svc
        .create_project(init.admin_user.id, "Alpha", 1_000)
        .await
        .unwrap();
    assert_eq!(p1.visibility, "private");
    svc.set_project_member(
        p1.id,
        &editor_user.user_uid,
        "human",
        ProjectRole::Editor,
        &[],
    )
    .await
    .unwrap();

    // Merely having Editor on project Alpha does NOT allow creating a new project!
    assert_eq!(
        svc.create_project(editor_user.id, "UnauthorizedProj", 2_000)
            .await,
        Err(AuthzError::Denied("team_create_project_required"))
    );

    // Grant independent team-level create_project -> now succeeds and creator becomes project_admin!
    svc.set_team_create_project(editor_user.id, true)
        .await
        .unwrap();
    let p2 = svc
        .create_project(editor_user.id, "Beta", 3_000)
        .await
        .unwrap();
    let ctx_p2 = svc
        .load_human_context(editor_user.id, Some(p2.id))
        .await
        .unwrap();
    assert_eq!(ctx_p2.project_role, Some(ProjectRole::ProjectAdmin));
    assert_eq!(
        evaluate_policy(&ctx_p2, Action::ManageMembers),
        AuthzDecision::Allow
    );

    // Explicit deny persisted in DB overrides ProjectAdmin!
    svc.set_project_member(
        p2.id,
        &editor_user.user_uid,
        "human",
        ProjectRole::ProjectAdmin,
        &[Action::ExportDownload],
    )
    .await
    .unwrap();
    let ctx_p2_denied = svc
        .load_human_context(editor_user.id, Some(p2.id))
        .await
        .unwrap();
    assert_eq!(
        evaluate_policy(&ctx_p2_denied, Action::ExportDownload),
        AuthzDecision::Deny("explicit_deny")
    );

    let _ = fs::remove_dir_all(&dir);
}
