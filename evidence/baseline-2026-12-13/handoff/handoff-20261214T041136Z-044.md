# Nookrel 交接记录

生成于 2026-12-14T12:11:36+08:00（UTC 2026-12-14T04:11:36.433Z）。原因：会话 02（T030–T053）审查修复与全量回归通过，完成终版交接并放行 T054。本文件是当前唯一入口，历次副本保存在 evidence/baseline-2026-12-13/handoff/。

## 身份与版本

| 项目 | 值 |
| --- | --- |
| 会话号 / 尝试号 | 02 / 当前任务 T053 尝试 1 |
| 时间与时区 | 2026-12-14T12:11:36+08:00；UTC 2026-12-14T04:11:36.433Z |
| 执行者 | unspecified-executor |
| 根路径 | D:/codex/Nookrel |
| 分支 / 提交 | main / c3b2d882ab2de2d029bc78a0b8fa934d9a87bb2e |
| 基线摘要（PRD） | 12F21B9862AB9BB51E3B0C0FC993E642F5C7BC4FB441ACB967C62D30D9663A66 |
| 基线摘要（实施计划） | F3EA38C49BB6D53EEDA9E975DE4087E75FCBF19DCC7D6A3CF83E9398B2C63D78 |
| 基线日期 / 证据目录 | 2026-12-13 / evidence/baseline-2026-12-13/ |
| 当前构建 | nookrel 0.1.0 (SQLite V029, embedded precompressed web dist refreshed with Brotli/gzip; login cold-start Brotli = 30,556 B <= 30 KiB, lazy routes for Tasks/Progress/Activity/Mine/Settings/FileCenter) |
| 冻结候选标识 | 无（冻结候选在 T160 建立，尚未到达；未发布生产） |

## 进度边界

| 项目 | 值 |
| --- | --- |
| 连续通过至 | T053（共 53 项） |
| 当前编号与状态 | T053：通过（尝试 1） |
| 首个未通过项 | T054 |
| 首个待做动作 | 开启会话 03（从 T054 ProseMirror 文档编辑器与块存储起），按 Nookrel-Session-Plan.md 第 2.1 节复核基线、交接、台账与证据并重新加锁后，从唯一恢复位置 T054 领取并继续执行 |
| 允许的最后编号 | 未登记 |
| 应使用的提示词 | 同一执行权内继续用 Nookrel-Session-Plan.md 第 4 节“会话 02”提示词（上限 未登记）；中断或换执行者后用第 5 节通用续跑提示词 |

已通过和未通过的检查项：

- T001：通过@1，检查项 13/13 通过
- T002：通过@1，检查项 11/11 通过
- T003：通过@1，检查项 16/16 通过
- T004：通过@1，检查项 10/10 通过
- T005：通过@1，检查项 11/11 通过
- T006：通过@1，检查项 6/6 通过
- T007：通过@1，检查项 7/7 通过
- T008：通过@1，检查项 5/5 通过
- T009：通过@1，检查项 4/4 通过
- T010：通过@1，检查项 5/5 通过
- T011：通过@1，检查项 3/3 通过
- T012：通过@1，检查项 3/3 通过
- T013：通过@1，检查项 3/3 通过
- T014：通过@1，检查项 3/3 通过
- T015：通过@1，检查项 3/3 通过
- T016：通过@1，检查项 3/3 通过
- T017：通过@1，检查项 3/3 通过
- T018：通过@1，检查项 3/3 通过
- T019：通过@1，检查项 3/3 通过
- T020：通过@1，检查项 3/3 通过
- T021：通过@1，检查项 3/3 通过
- T022：通过@1，检查项 3/3 通过
- T023：通过@1，检查项 3/3 通过
- T024：通过@1，检查项 3/3 通过
- T025：通过@1，检查项 3/3 通过
- T026：通过@1，检查项 3/3 通过
- T027：通过@1，检查项 3/3 通过
- T028：通过@1，检查项 3/3 通过
- T029：通过@1，检查项 3/3 通过
- T030：通过@1，检查项 4/4 通过
- T031：通过@1，检查项 4/4 通过
- T032：通过@1，检查项 4/4 通过
- T033：通过@1，检查项 4/4 通过
- T034：通过@1，检查项 4/4 通过
- T035：通过@1，检查项 4/4 通过
- T036：通过@1，检查项 4/4 通过
- T037：通过@1，检查项 4/4 通过
- T038：通过@1，检查项 4/4 通过
- T039：通过@1，检查项 4/4 通过
- T040：通过@1，检查项 4/4 通过
- T041：通过@1，检查项 4/4 通过
- T042：通过@1，检查项 4/4 通过
- T043：通过@1，检查项 4/4 通过
- T044：通过@1，检查项 4/4 通过
- T045：通过@1，检查项 4/4 通过
- T046：通过@1，检查项 4/4 通过
- T047：通过@1，检查项 4/4 通过
- T048：通过@1，检查项 4/4 通过
- T049：通过@1，检查项 3/3 通过
- T050：通过@1，检查项 2/2 通过
- T051：通过@1，检查项 2/2 通过
- T052：通过@1，检查项 4/4 通过
- T053：通过@1，检查项 4/4 通过

## 工作区

工作区摘要（排除锁、台账、追踪表、交接、证据、暂存与构建产物）：576734AFD7AB05AC0DB18D8725A5AE06B6356A5F7EEE1E02CBB9484D472BB778，共 282 个文件。
Git 未提交变化 313 项（本次工作的文件均未提交）。

| 路径 | Git 状态 | 字节 | SHA-256 | 登记任务 | 变更目的 |
| --- | --- | --- | --- | --- | --- |
| .gitignore | 已提交且未修改 | 183 | DE67548E9ADBCEF60AAEB5B65084E66A4EB4250119BE2E13BFFD002A637612BC | — | 未登记变更目的 |
| Nookrel-Implementation-Plan.md | 已提交且未修改 | 79115 | F3EA38C49BB6D53EEDA9E975DE4087E75FCBF19DCC7D6A3CF83E9398B2C63D78 | — | 基线原件，未修改 |
| Nookrel-PRD.md | 已提交且未修改 | 76586 | 12F21B9862AB9BB51E3B0C0FC993E642F5C7BC4FB441ACB967C62D30D9663A66 | — | 基线原件，未修改 |
| Nookrel-Session-Plan.md | 已提交且未修改 | 32279 | 40A37AEC9A0D8B8728C125292E486CA9A122D00ED6B5049C2F262AE57B09EC1B | — | 基线原件，未修改 |
| app/Cargo.lock | 已提交且未修改 | 76671 | 72C9C7AB4A900B7307A98ACE9FDDEA50FE268EB1EF567D9D1C63C15A530C115B | — | 未登记变更目的 |
| app/Cargo.toml | 已提交且未修改 | 3926 | 35BAAE7C5EB42F71EE461455A37C07D759E3410577C9FAF6B275B249A30DE367 | — | 未登记变更目的 |
| app/LICENSE | 已提交且未修改 | 34523 | 0D96A4FF68AD6D4B6F1F30F713B18D5184912BA8DD389F86AA7710DB079ABCB0 | — | 未登记变更目的 |
| app/SOURCE-DISTRIBUTION.md | 已提交且未修改 | 1645 | 18383EC6A81FC09D27CC9AD07DC6074B25279374F0B0B8385DCFD9764E29147F | — | 未登记变更目的 |
| app/THIRD-PARTY-LICENSES.json | 已提交且未修改 | 72379 | 0B5F74EC0C0E4512721590C154247B69E95A4AD33197D00F0A2F151F79414F8B | — | 未登记变更目的 |
| app/THIRD-PARTY-NOTICES.md | 已提交且未修改 | 19644 | F0EEC7AEA70B9ADC0DA16F76CCEEF9B625FBB6E67DCA21521A1BE24B44303132 | — | 未登记变更目的 |
| app/contracts/api-contract.json | 已提交且未修改 | 520 | E8BAABCD6143AB05435FCD9F37A7B30B5EB8E8BC06C6C79344A8032A6BA02967 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/Cargo.toml | M | 858 | 3D0388DD85C761AD9B58064077326D22D3D83E437EF8CC43BD956ED9766E9C09 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/account_recovery.rs | 已提交且未修改 | 30291 | E5C9B9D27FAE776628E0F1BD11DCFD99CAB7BE8772762E867F6287B32316C79C | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/activity.rs | ?? | 15734 | 6F9E13DEA5EF7BE3417AF7CF96EDE9DDF8B137B6B56C3A9EDF2B5A711EF190C8 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/agent_identity.rs | 已提交且未修改 | 13045 | F677328D391E63B7E6BA99AA63F382782B9D11DFEAE69044A09E688E1271EBFC | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/auth.rs | 已提交且未修改 | 16839 | C517A5025B924BD37F46A6CA3CCAAA87C7EC8ED7B29384BB365420EFDD7FB025 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/authz.rs | 已提交且未修改 | 19219 | 8ABFA821911FED3912134488DAE33C497FD233930145086DC39C56D1C12A7764 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/bootstrap.rs | 已提交且未修改 | 9729 | F9E146FD4779B2773B69D33B64CEB80BB05B606205CD7E8DC956013B87209F04 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/comments.rs | ?? | 29520 | A4F8DD53AA56ABA1CCF00FDF2ED71015676C7A64B2FF7609556903A87C142D2E | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/config.rs | 已提交且未修改 | 21517 | 1EEA149028144617D472B6374E058DACF7751EA64DB76F7021602383F9F87922 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/credentials.rs | 已提交且未修改 | 23349 | BB47231D45A697E1E782329312F462FBA0285AA4B00F04E4F67D89AC6D999A74 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/db.rs | M | 52304 | 7F84DCFAB4E77331B584B3296FEEE52ED1839A78AD44A9CBC995C6C9381A970E | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/edit_lock.rs | 已提交且未修改 | 12766 | 607DC4FE59A42727377263B33CBE486A74F59CAB522DE630E8F514B8FACDC512 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/file_center.rs | ?? | 28024 | 92186161DC9149A2DD14528EB064D9C73959FFA9FD4BBB41C13A9C0B919DB1A9 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/file_preview.rs | ?? | 12839 | 069F549E69847D8E92CCE78A89FCB1AC448C3D14C1564D7AA6E9F40B1FEF4263 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/file_security.rs | ?? | 20728 | 7B31D631BB0834E48A5AEBFE92105549A6EFE4E62AAB07F89F77E0432AEB05FF | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/file_store.rs | ?? | 32651 | 07FD29B98EFA4690B947046EC6AB19E5FF0EB84FF55D45BFC4CB2FBF72BE67E0 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/file_uploads.rs | ?? | 30051 | 0F0BE65AF12A841D67F43FF8C9A90C46E4294343A8B6C6CF13232E201175141D | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/governance.rs | 已提交且未修改 | 21170 | 851D3700678BE6A2B4C65EBBE82A1F864CB42A55B3CDCFEC51891A053EF87E86 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/idempotency.rs | 已提交且未修改 | 5024 | 7EE4BAD8F1947837810C3CC1107263867D60895DAD3C2EF10404CD4C0885D824 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/identity.rs | 已提交且未修改 | 15764 | 17ED654E3DD1296ECF3B1C2E523FEFB9386D48C5A43AD472942CA49C089BF8C0 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/lib.rs | M | 3233 | F43D2DFA2EFAE55B83E39F7893E64DACEEE4D59972275A7FDDB69559E64E3822 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/limits.rs | 已提交且未修改 | 19591 | 1FFFA0D4FF7641A86EAAA4AD3D6E20DC22B07320BBC3B5FF0B4953C89E845124 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/mine.rs | ?? | 19661 | 38D9F0D6A3748FF1E5B59A1425C88E3735B7BA7EFD53CE3B2B1CCC37F038264A | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/notifications.rs | ?? | 28874 | 66A9522B9FA412580826C32D356D9EB4C5E2E649943B4C5BACD428F3505188A5 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/observability.rs | 已提交且未修改 | 9196 | C8A981774D9E1BC81C8A9D2AF023E70D39CC57BCDC156D0EFCB6A4C4C8D83584 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/offboarding.rs | ?? | 30115 | 97443314CEEDA5891B4BBB1F8664DB6EA80956F2DFE0045BD6568BC5261C6F7D | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/onboarding.rs | 已提交且未修改 | 18100 | 9DCA1106FFD2677D7A20B471CAB083300539909BDC4DD2A4BB85A1DE40213C9B | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/outbound.rs | 已提交且未修改 | 6278 | 9316A01488C78971B94694EFF5C4D532DECEBAB5BF3D773F2E720C6D8919B76B | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/progress.rs | ?? | 28794 | F5F6B7E353EA19E26720277CDA588294C078EE03B95E3A840728D93482712C09 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/projects.rs | ?? | 52319 | AD231A2E02EC7D721173B0C9177A96B6833EA901CCAAEDEB676AD225ADC084CA | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/queue.rs | 已提交且未修改 | 26217 | F2EBE8BD27AB17A490CED7C4C19CF6CA012E47AD62A54E343D490B57E4F6655A | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/recycle_bin.rs | 已提交且未修改 | 15452 | 846E34F6647A9BC9D507A823C8CF695FF788E37CA0DB5CB4807F93830E311D07 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/revocation_guard.rs | 已提交且未修改 | 10437 | 6428A87096A0EAC6A23F241143CE3BE8EA8CFD7641135EDCD7967F0B692EDE05 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/scope_guard.rs | 已提交且未修改 | 7707 | 5E06FBD4EF281CA15EE56D5F472511D3E6548F3014E40B663F4BFDA05EAA7B4B | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/session.rs | M | 40834 | 871D3AB0D70AC07A3F55D73867E2F3EE6B928C9A33D9E2892EF2BD98BB44629F | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/tasks.rs | ?? | 127587 | 905A57B58E02F4037870F68F8E8E731139A140933B5780304149128BA41A8CEB | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/versioning.rs | 已提交且未修改 | 18225 | 3230E333FA88FA085C3ED3E034077B836BFF2717DD60F767CA6BD7ED151183DA | — | 未登记变更目的 |
| app/crates/nookrel-adapters/tests/config_startup.rs | 已提交且未修改 | 11612 | 872B78C27566ECD6784C08F2B9283C0F4A65FADB5A6340C9689249877BD6D67F | — | 未登记变更目的 |
| app/crates/nookrel-adapters/tests/db_sqlite.rs | 已提交且未修改 | 8356 | 666F1C169BD7DB3143D7C4E207906461D90F82C24B8DE440345F12DDB926E564 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/tests/session01_audit_regressions.rs | 已提交且未修改 | 11044 | 1DC2343FA65DDF4244950C55F4EAE7E0A02CB3638712FBD5BE969CA903FC91C3 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/tests/t010_contracts_outbound.rs | 已提交且未修改 | 7764 | B4548448406B363D9681C300842305BE5CCCAFD24EE35847E56F8D7C561DD870 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/tests/t011_observability_audit.rs | 已提交且未修改 | 4900 | 9A3A26BE5294BE821CA0736327386ACC90F56968602D7F92A4E7638BB91FE9DF | — | 未登记变更目的 |
| app/crates/nookrel-adapters/tests/t012_job_queue.rs | 已提交且未修改 | 11209 | AD10954EB4F109C4AAB34B4838B40F3629245B3F68287D085ED51823DD56A815 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/tests/t013_resource_limits.rs | 已提交且未修改 | 6434 | B856A81F2A45F9B4C7259930AE60470E97D5B00346E20DDB0AF969BD68BE36A1 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/tests/t014_identity_argon2.rs | 已提交且未修改 | 6662 | 682797530BC360F9D6EC5BC941527FFA70329456ED550487D8CDDEA1ED0E03D4 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/tests/t015_bootstrap_root_team.rs | 已提交且未修改 | 6932 | 40607EE7F650F7A0D31F286F620936D745393CC7A9C3B3A15118AF1236CC6163 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/tests/t016_login_auth.rs | 已提交且未修改 | 6638 | B92AB2B58C44F992228761019A395875E372585FB67AF99BAC7831674EA3D305 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/tests/t017_sessions_csrf.rs | 已提交且未修改 | 8150 | B3E37134C4DE5321AE6004F25F1ADC420354E156ADDB1849C1D21200307EA943 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/tests/t018_admin_create_and_invites.rs | 已提交且未修改 | 7418 | C02C2458B74EDC12A16508FE4553E70DD53B3270D70F831FEEE3C3CDE0F1C5D3 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/tests/t019_recovery_and_mail.rs | 已提交且未修改 | 13295 | 6A1D1706790B033D7E0CEBE379B4FEC00D3C603EC258FCD1050368C5B6584E66 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/tests/t020_admin_governance.rs | 已提交且未修改 | 9691 | EF26342ACFEF7A8618665FAD74973664BAB38F6FB15C05C7EF63313CB8A5773B | — | 未登记变更目的 |
| app/crates/nookrel-adapters/tests/t021_rbac_policy.rs | 已提交且未修改 | 9413 | 3567B19F616A37798716D9E27E7D790C7B6C0945115C9368FAC28BAB63D98056 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/tests/t022_resource_field_scope.rs | 已提交且未修改 | 7791 | 7F44A33F249CCD1FB67BB6B0628A09283B89FFD605CF6C66831C2E192AF3E4D2 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/tests/t023_agent_identity.rs | 已提交且未修改 | 4623 | AB03DDF2ABDA0ED53E3DFFF591F582BFA585222558A4493CCD4F14F23EA8CBCD | — | 未登记变更目的 |
| app/crates/nookrel-adapters/tests/t024_credentials_envelope.rs | 已提交且未修改 | 5955 | B319D99B20D3B11EEA40D684431F918AC61413110C3C567A802FFAAFAE1F0590 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/tests/t025_revocation_propagation.rs | 已提交且未修改 | 7101 | 971FB15D8C0B8981284A9300F7D5EBE376B57878632692E0EA18A196FABA7D8F | — | 未登记变更目的 |
| app/crates/nookrel-adapters/tests/t026_single_edit_lock.rs | 已提交且未修改 | 5492 | EFFBB5F4402AD5937836690BB2B50EEF5EDB972B41EFA570F9DFFCE2C4F6EB88 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/tests/t027_versions_and_restore.rs | 已提交且未修改 | 4155 | C4EB501A69CD20C37358F0AA0301749AC8E0E9B46278CF79C186D4D343F2B06E | — | 未登记变更目的 |
| app/crates/nookrel-adapters/tests/t028_recycle_bin.rs | 已提交且未修改 | 6540 | E2E53F054492FE1C5A1AA727FE582AB28ED3F585170BABB287C3393D2694C903 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/tests/t049_immutable_file_store.rs | ?? | 8833 | E2D7C806554D11F27456988D220CCDD2430A2F00FE71E2B6FC17FDE174BD3A74 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/tests/t050_file_security.rs | ?? | 6453 | EC6C6194CA4EF58CCAA8A3A903F1A31878400D7E0F32F6948B9445EC37FFD0EB | — | 未登记变更目的 |
| app/crates/nookrel-contracts/Cargo.toml | 已提交且未修改 | 350 | 1BC9B89A43430BE642AEC9ADBB34560B467F2B6936048D58EC20F66F4BE874C6 | — | 未登记变更目的 |
| app/crates/nookrel-contracts/src/api.rs | 已提交且未修改 | 5034 | 1126DE4D73F4FFF370FD617991CFD9C4EFCDF5CA46C9150F8A2144EFBD0FC2BE | — | 未登记变更目的 |
| app/crates/nookrel-contracts/src/lib.rs | 已提交且未修改 | 5403 | D890EF8CCAD220C8AA8335128E5954B104BD84CFF695D86A253718C26113A6F5 | — | 未登记变更目的 |
| app/crates/nookrel-domain/Cargo.toml | 已提交且未修改 | 339 | 0314B6D32335BC7446F4139053E1C6B6453B36CBF5E0DA41045273EB3F5D8A15 | — | 未登记变更目的 |
| app/crates/nookrel-domain/src/lib.rs | 已提交且未修改 | 1841 | C4638DC7376E1B4A292E203E49B2FA35AFA22F9E0CDE67400B9E6A9A92BF020B | — | 未登记变更目的 |
| app/crates/nookrel-server/Cargo.toml | 已提交且未修改 | 463 | 02284D138A859860604AE11B337CE00BD7EA29EC4AB7920936AAB32503AFB62F | — | 未登记变更目的 |
| app/crates/nookrel-server/src/main.rs | M | 9518 | 5569BDEAAF38DF6119A4B7670FC997D0F633540CDCA4BD8A4596E144A5424FFE | — | 未登记变更目的 |
| app/crates/nookrel-web/Cargo.toml | M | 627 | C3E3D2CC100C1711E003927FCFA343D797A54669DC932232B277D64B5EC43799 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/ActivityView-COXXn4qR.js | ?? | 6024 | 00FB4CDA848E187F38ACAF33729722EE05EC73919ED1BD6565F3FC2AB44ED402 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/ActivityView-COXXn4qR.js.br | ?? | 2089 | D316A0B8A5C6ADAAC5E3E16C8C8F7E3160BE2B882DEF7EB7AD9FE8229BC7044C | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/ActivityView-COXXn4qR.js.gz | ?? | 2289 | C0B88EE5CED3077BE40AEC944BBA677CB6923D4C1C3CF0BFDF5D59B32683F6E7 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AppShell-BJDYSvrm.js | ?? | 36780 | 009B93E2D27C4EF0912D78FD2CF8A844B9EEAD7AD2341A51501540720749334C | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AppShell-BJDYSvrm.js.br | ?? | 9645 | 252A6E2FDCF7EB9E3B7A903414085482EFF78C37D4B5CF9F8B366C945DDEDC74 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AppShell-BJDYSvrm.js.gz | ?? | 10480 | EB3BFC11561E8FA182273D7468469A468735E8F73C8F9188E6228B9246185CD4 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/CommentThread-KSCgYNae.js | ?? | 7132 | F0D25B9EE32C6254650814606695FBB68525CCB38C7889AC65BAB4D0BB09B9BE | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/CommentThread-KSCgYNae.js.br | ?? | 2102 | 3F5F39C6E1EE9FFBD7D2D80D0FAC04FA30380C25E96A8E18374D2F0AFB4BD5EB | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/CommentThread-KSCgYNae.js.gz | ?? | 2308 | AA581664552BC3B83A084BBE3FC68EB6F1219AF569ECB80FF77522A10428A731 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/DraftTestPage-DRxN1s3g.js | ?? | 4527 | 307A19D98697F2264FD921BC7548B392AD3240677EA9CB03FF3F159E32768E52 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/DraftTestPage-DRxN1s3g.js.br | ?? | 1726 | F07D4B0F364337F3D848B4F16C15ADB01C5EE4F3631E0E2EFC9D2239FB10D48A | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/DraftTestPage-DRxN1s3g.js.gz | ?? | 1866 | 485228864BBB542B36863847907530430371ED12AF2EC57C27947136AE2D34EC | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/FileCenterView-SUO36QQ7.js | ?? | 12088 | F9E6AB09D3531A5BFC279C8861E4BA05BD42F2D6F5DAE834AF31ECD73B438CEE | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/FileCenterView-SUO36QQ7.js.br | ?? | 3662 | 3F34FF2A91ADD470A535813EA998FCF685FED2ABBA31CEBDC38A425A3ED30882 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/FileCenterView-SUO36QQ7.js.gz | ?? | 3961 | 31DB2E6ABC63B3A9B2CE16D32AEF55B2778682C26FC761EE42B7FBA04288E4B7 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/MineView-BFwcvAn7.js | ?? | 8026 | C339092A418CD2A4517A521578CDCB6F6D49DC020EB666BDB21B46C26337579D | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/MineView-BFwcvAn7.js.br | ?? | 2322 | EF498C37D91910F4246C3B9AA913FCD510C5BED12CA89D31F4544CC8C9F6EE39 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/MineView-BFwcvAn7.js.gz | ?? | 2576 | AA261813618D5D3A85DC0C56D1A934152AAEA77A1A1173CF39DB74297E41A051 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/ProgressView-B_U7SVdW.js | ?? | 9829 | D61FAAC427A0C9AA90CDE7BF31A6854440EB712F1B92D5C42D957D6994067CD2 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/ProgressView-B_U7SVdW.js.br | ?? | 2998 | CA8980094F994B0F2489DB6C5F0953EB39DDEC2EC587AF2EEE46407DFFF044AB | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/ProgressView-B_U7SVdW.js.gz | ?? | 3310 | 907C0A9D566456F0D8D2895BC108EBA63377824C638FF79264931198CA919A90 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/ProjectHome-BfDX-dpJ.js | ?? | 14659 | 91EE7A2245E4F6E489C506A251FA14A2D991A1944CDBDE1F446EEA9BD0136765 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/ProjectHome-BfDX-dpJ.js.br | ?? | 4098 | DAD19C553E9C18ED478B57922C237534A2BD46AAA7A20D5292F3AA81D3FC0804 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/ProjectHome-BfDX-dpJ.js.gz | ?? | 4477 | 1DA1E015E9111E4C723AC50EC89458D21D8653FB0C6A36C0BAEB2BA6C391EC29 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/ProjectsView-DxL2iuHf.js | ?? | 14079 | F76AEBACEC9793012F0344D3D1D58A5566320FF6C1CC913AB8DC382D45AE405E | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/ProjectsView-DxL2iuHf.js.br | ?? | 4265 | 846C2639CA61F1A36351216DE90508395F30B32352FAB2A879A11CA7230C6444 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/ProjectsView-DxL2iuHf.js.gz | ?? | 4659 | 45FFFB9DC937A5799024CA18F82CF01F195857D2A3657DED5D53AD8D0EDA3F1C | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/SettingsPage-CBWjLJaD.js | ?? | 12823 | F910725E579434BDD0305D858988425E4CCF6B544ADD4A41D9ADA5024F8EB137 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/SettingsPage-CBWjLJaD.js.br | ?? | 3554 | 5398FF127966A925A3396489A1F8D727DD3F632CC346A34A7075BBCA20CCB2F4 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/SettingsPage-CBWjLJaD.js.gz | ?? | 3858 | 9D0B472A8CF05D64A4293D5D41B88293693074240058FE1E7B685389BF5BEC90 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/TasksWorkspace-WGjlr7lS.js | ?? | 45175 | 059B3A5F11933394DC24A61C976C8254489289CB93A9F30C30E04A70DDA81F73 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/TasksWorkspace-WGjlr7lS.js.br | ?? | 9736 | E17B0B5A33615BBB74EE7CDFF3171E7FF7B52741D21520DBCCAA22BA9CCCC14A | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/TasksWorkspace-WGjlr7lS.js.gz | ?? | 10636 | 30B2F9642EA7266E31020C07627640E764BE71D5FCC2FF44EC4219272D85D76B | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/index-B7udK3uI.css | ?? | 4669 | 0CAB5DF1FDC31D7896BB26D6474135F3BC77FEDECFC29BDD42DFC2EA82E4452E | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/index-B7udK3uI.css.br | ?? | 1215 | 9848209B923A9CF374EB188BD21176CC9588865B86E1873EDAB611496C361DF6 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/index-B7udK3uI.css.gz | ?? | 1352 | 5355B899A84E0C426E57F1F2D4E15A496F37B0D381A47554749E9B4D47C5976A | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/index-DWUsovHD.js | ?? | 70441 | B00F7393C4C1A661DFB693BBFF2F9061C156B70E1DA11BD7C97E4BB9B816F4A5 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/index-DWUsovHD.js.br | ?? | 24273 | 776B2DF3E54F03176E5FABA37A97717DBA4ACB5BF464800399605A9BC63633C9 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/index-DWUsovHD.js.gz | ?? | 25267 | 984A324C8AB3FAB61FD34B02906B29925F1059A380CE21573A09F43B55F02F53 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/locale-en-CM6WFDUn.js | ?? | 21006 | F0294D7FAF06952FF375FED537DA28C6FC490C6F5AFBD089F9119637C3F7E6ED | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/locale-en-CM6WFDUn.js.br | ?? | 6014 | ECDE5ABF57DFFE780C7CC50799CB94C27CE187CBEF6F3374E4BF2B616C9F1FF2 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/locale-en-CM6WFDUn.js.gz | ?? | 6353 | 89A4A48B7D20157ADEB27769E93C1C9B111A7BE2FBE99EBF7010AB742629624E | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/locale-zh-CN-Dhgbpb5F.js | ?? | 20628 | 20305E8C3ED9E1503D14DCC7E94D3F4085F4D06C4EF080A543C84CBAA4C51B88 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/locale-zh-CN-Dhgbpb5F.js.br | ?? | 6283 | 5DA8FBEDE37D0EAA3CDE9831454F8D378A62904B497619C799ED8ECAE6C09C60 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/locale-zh-CN-Dhgbpb5F.js.gz | ?? | 7188 | 46B738A9A0B94A270FA58455FDD80E8E4F8291F6A33F766716FBAF5FF2C4D182 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/index.html | M | 394 | C570034CC3C2B748765882DDCA04D4B49B0267FBBEE74F1646C85E63275289D9 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/index.html.br | M | 178 | E7BA36FEABFA67210CA9EF726FABC289571F09D86E5AAB461BD6E6500BC19854 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/index.html.gz | M | 267 | 534B59AB138E4FA6E73EE75FEDD4BBA649938C0ED95075AD54D95D883C92BFB8 | — | 未登记变更目的 |
| app/crates/nookrel-web/src/activity_api.rs | ?? | 4490 | 2C0D8F0230F3CF78F07FA45544C377A3DDC15427FE06D00197595EAE88AE8E47 | — | 未登记变更目的 |
| app/crates/nookrel-web/src/auth_api.rs | ?? | 63671 | CAF7523072A87F0C29AA41967EE70F84918EB1F96690558D4AFB6B65843B33A1 | — | 未登记变更目的 |
| app/crates/nookrel-web/src/comment_api.rs | ?? | 10702 | 881C1EBF63C7E6F7C8FB2C08AD86F18BF6FC5CBB4B4F78C4BE0A46C2A4E417DA | — | 未登记变更目的 |
| app/crates/nookrel-web/src/events_api.rs | ?? | 17196 | E271B325852B08409FE8B9191F087B450250061F84553830D42D99C66011DDD9 | — | 未登记变更目的 |
| app/crates/nookrel-web/src/file_api.rs | ?? | 31080 | 53E9A7A2D1E7872CF73849A11A92345FF510FCC6FA16168E8B6F0B09AE8D4BA5 | — | 未登记变更目的 |
| app/crates/nookrel-web/src/generated_assets.rs | M | 10635 | 9098719D1615F89A79039BFDF65C5005CF43580AAFA1B704A1BD0D25A9156B5D | — | 未登记变更目的 |
| app/crates/nookrel-web/src/lib.rs | M | 19492 | 13787670919A8A474114BDEC25129F7F575014405DFC8DBB5F51EB12437D33F9 | — | 未登记变更目的 |
| app/crates/nookrel-web/src/mine_api.rs | ?? | 1656 | 3DD89772587DA585E2E879832C83261D38AB72E5B423AE45365693FDC900ED9C | — | 未登记变更目的 |
| app/crates/nookrel-web/src/offboarding_api.rs | ?? | 10253 | 4FCA4A2641471FCF68D3B402BB08209D3DFBDE3E90EF9A97F8C223AAFA84D6F0 | — | 未登记变更目的 |
| app/crates/nookrel-web/src/progress_api.rs | ?? | 5116 | D4099E5FCA31786505B79270F20260ACF39FC63A2F1EDCE57B765ED9C89A66D5 | — | 未登记变更目的 |
| app/crates/nookrel-web/src/project_api.rs | ?? | 25988 | 22A83234CBC0A6D21E7E251C0A7FAE948D1FC272984A7031E8DB59E76B0E81F8 | — | 未登记变更目的 |
| app/crates/nookrel-web/src/task_api.rs | ?? | 34609 | 74AF7F5F7F672C6ECA6BF6E6F95B07550A3DDD6231D134BE3293FDAAC8DF339E | — | 未登记变更目的 |
| app/crates/nookrel-web/tests/health.rs | M | 7120 | 66FA8B9B176753D94D6B9D278DDE794CE727784F077FB535C80C8ACCC38B1C87 | — | 未登记变更目的 |
| app/crates/nookrel-web/tests/t030_auth_web.rs | ?? | 16038 | E3AC24B328A792DB5551ABEB1CA51B4EB22F074146C2970F39CFDAC2E3872222 | — | 未登记变更目的 |
| app/crates/nookrel-web/tests/t031_nav_shell.rs | ?? | 5092 | 4B83B2F62C553CD1F8215C83590FF54E565C7492F3FE33CD51EF772C64176A48 | — | 未登记变更目的 |
| app/crates/nookrel-web/tests/t033_settings_roles.rs | ?? | 8177 | E4B20DE93F47B8FE1DB48409E70646B260249CB86550E8C0975D250F32DBCD59 | — | 未登记变更目的 |
| app/crates/nookrel-web/tests/t034_projects_rbac.rs | ?? | 11110 | C5EC995E9D134043E8D96C86E2644B097B07FCBC4493BCB5BE40A5104DA28320 | — | 未登记变更目的 |
| app/crates/nookrel-web/tests/t035_project_list.rs | ?? | 8624 | 36A5A9102942B47FB197DAD01FD27E8C9AB5946A37462E140EB069BDC56E304B | — | 未登记变更目的 |
| app/crates/nookrel-web/tests/t036_project_home.rs | ?? | 7597 | D291AB6D457DA7F91CEB849B76EB883BCE8870550A53E9F1A092569D0B9F3595 | — | 未登记变更目的 |
| app/crates/nookrel-web/tests/t037_project_lifecycle.rs | ?? | 9266 | E6C73CB60CC209BD57C12E91789BAF78DFA0E2A9D84A89244818059B3BDD414B | — | 未登记变更目的 |
| app/crates/nookrel-web/tests/t038_tasks_core.rs | ?? | 16508 | CBB521D0E24F158F6A9234269F86A9DD974357FB9EDD6910484290E77E92A58C | — | 未登记变更目的 |
| app/crates/nookrel-web/tests/t039_task_states_deps.rs | ?? | 13371 | 6AF2A799E7748B40417F3DFF6846FABDE88040111B5A82B5326BF8D0E9274333 | — | 未登记变更目的 |
| app/crates/nookrel-web/tests/t040_task_batch_undo.rs | ?? | 8931 | AEED2A5D839CCD085B94AA9008FAE1B9A119F8AC5C029F57F6F1ED6FCAFC2148 | — | 未登记变更目的 |
| app/crates/nookrel-web/tests/t042_task_recurrence.rs | ?? | 11338 | 79898F22BE0B4FA18C64D287864E6393EA5E44BBE5D0C061A6CA01EE761857FE | — | 未登记变更目的 |
| app/crates/nookrel-web/tests/t043_comments_anchors.rs | ?? | 11173 | 111E98D748804035126B8C142422C22D6F264F02430756F94A839781C40D1A4F | — | 未登记变更目的 |
| app/crates/nookrel-web/tests/t044_sse_notifications.rs | ?? | 14843 | 89BF3D3BD3DFBCAE9574CA361188B9B7C5110A45399A200A9C571FC95B6E1030 | — | 未登记变更目的 |
| app/crates/nookrel-web/tests/t045_progress_metrics.rs | ?? | 12544 | 22C61B3FB23DD4C028CC8DD30D4F726B38563E27E0B80B5CDB93AE18CB58F4FF | — | 未登记变更目的 |
| app/crates/nookrel-web/tests/t046_activity_audit.rs | ?? | 8557 | CD45CB484BA1348C7CE3C0B543A1E953BE78FAD96CD5763A325B2BDFFC350CC1 | — | 未登记变更目的 |
| app/crates/nookrel-web/tests/t047_mine_workspace.rs | ?? | 10411 | 3E7F55D0A08AC6EC07EA1B7CB7628D2CE36EBD1E401322E251FA8E6337A3B4D5 | — | 未登记变更目的 |
| app/crates/nookrel-web/tests/t048_offboarding_agents.rs | ?? | 10688 | 6A44AE1957C70C0668AFB2F48EC35769B4F891701A97D516A7EFD589FC828FFB | — | 未登记变更目的 |
| app/crates/nookrel-web/tests/t051_chunked_uploads_range.rs | ?? | 14283 | 024E0E477F1470F05E748F6DE5599F47A15E88288D32337DB7617BC1ECC7EC13 | — | 未登记变更目的 |
| app/crates/nookrel-web/tests/t052_file_center.rs | ?? | 12251 | A6CB699F3468A326D9A1D37860EEE4E1E662E3BB5E6FB304F12C5AF22C97C581 | — | 未登记变更目的 |
| app/crates/nookrel-web/tests/t053_safe_previews.rs | ?? | 11829 | 35E12FF0413B96C47EDEC5FB12072E57994E3C328D62E78600AA4386B64FB32B | — | 未登记变更目的 |
| app/docs/architecture/T003-架构与依赖决策.md | 已提交且未修改 | 106807 | E94E59BFD9CA12F1DBC687D29970B8469B74286010586AC3CBEB29D7336229A2 | — | 未登记变更目的 |
| app/docs/architecture/T005-依赖锁定与漂移登记.md | 已提交且未修改 | 2748 | BF65C5EF7DF3171669CC9DCBEF0ECF12D4D400784BB0BD8A2AA075A265FF99D3 | — | 未登记变更目的 |
| app/docs/architecture/boundaries.json | 已提交且未修改 | 5197 | 72E8A08AD26A9512117D5F2C647E195C3FAB7063D27430DA65D45F87DC21DC9D | T003 | 单体边界 10 条规则、13 类常驻依赖禁止清单与按需启用特性策略 |
| app/docs/architecture/dependencies.json | 已提交且未修改 | 76827 | B489D8A504215C2C5B39F831FFDBCB019B08DE28B30DF56E64A906E21DBEFC29 | T003 | 依赖登记 91 项：领域、PRD 选型片段、许可、观察到的版本、再分发条件、启用特性与说明、限制、替代候选与验证编号；版本与许可由 sync 从快照回填 |
| app/docs/architecture/distribution.json | 已提交且未修改 | 3905 | 67BA083DB3B119205F2F04B7358DEB7C3B6CD98B17F7A4A364B4F638785D4233 | T003 | AMD64 与 ARM64 的分发物、镜像、静态资源与 TLS 终止方式 |
| app/docs/architecture/glossary.json | 已提交且未修改 | 17737 | EA29D4C4B3AFB251B600CC8B2243847F57922E32553DAEE66F55C2DF84F80B81 | T003 | 术语表 194 条，英文由翻译子智能体生成 |
| app/docs/architecture/i18n.json | 已提交且未修改 | 3383 | CD9494A33D48174DB93342280D9C09C0F0A846896CD922854A99F342AE2F27C4 | T003 | 双语消息标识、参数、复数、回退顺序、跨语言稳定清单与格式规则 |
| app/docs/architecture/layers.json | 已提交且未修改 | 20375 | 77D946EEBB2AFDD47A0B36B8B4D3EAEF743FC8BB9BEA80F3A19F46F3F83D9641 | T003 | 13 个领域的选型与职责边界（取 PRD 原文）、依据、限制、替代候选与验证编号 |
| app/docs/architecture/licensing.json | 已提交且未修改 | 13961 | F1A919C910BB75D7D7A15CA18CC34E630088BE45B95E518EEA01F1B4E776CB8C | T003 | 仓库许可、四项授权交付物、12 个许可族与再分发条件、禁止清单、商业组件边界、字体与 Excel 参考环境授权 |
| app/docs/architecture/mcp.json | 已提交且未修改 | 3121 | D30FF3F09DE84948F4EAFF030F9ACDDF7C338BB4BB5362B460595288477BE24F | T003 | MCP SDK 版本、协议版本、传输特性与授权规范依据 |
| app/docs/architecture/references.json | 已提交且未修改 | 11192 | 5BF4F866A516764F72E09ACECA9246B781439360E5A53105A705A92534A6B1A5 | T003 | 第 16 节官方资料的核对结论、依据与不可达地址的替代来源 |
| app/docs/architecture/registry-snapshot.json | 已提交且未修改 | 130275 | 801105E4A7D79E197A479783363C993ED6BBD11CE53B02D3451B84D056847819 | T003 | 注册表与官方资料快照：抓取时间、66 个包的版本许可与完整特性展开、125 个来源的状态与摘要 |
| app/docs/architecture/sqlite.json | 已提交且未修改 | 6524 | 8381F7CDDFC88305DA2436241DFEA9BD45F319C2B298C682C7869C098C911EE8 | T003 | SQLite 候选版本、WAL 具名修复、FTS5、在线备份接口与 WebAssembly 目标支持 |
| app/docs/conditions/T004-外部条件与预算登记.md | 已提交且未修改 | 92468 | BD0E7D584A7C4E33F38AF23234F45E81C08CA0948D8C16FD0D76D4A7BC532D7C | — | 未登记变更目的 |
| app/docs/conditions/budget.json | 已提交且未修改 | 9989 | 032F401FA7B79C3504DA530EA639944B429277A5841C8C09E68F47D7128AC01E | T004 | 运行费用构成 19 项、容量预警配置与 6 项服务配额登记位置 |
| app/docs/conditions/build-machine.json | 已提交且未修改 | 27894 | E96B81AF07B49DF269C6D80457B37FBE5A14E98BB8E8169D063602E7D5BAA0BA | T004 | 构建机两次只读预检的 35 项事实、3 把主机公钥与指纹、预检记录与出站结果；由原始输出生成 |
| app/docs/conditions/ec05-precheck.txt | 已提交且未修改 | 465 | BA889A2AF569AA049557D577233DCCEBF48862A9438923B6FE9C5193334607A5 | — | 未登记变更目的 |
| app/docs/conditions/ec06-ec07-arm64-verify.txt | 已提交且未修改 | 527 | 30E0E030039CED9A2383D0F9CABEEE6E50E587FEF4BC0ED6A936A9AD761F5128 | — | 未登记变更目的 |
| app/docs/conditions/ec08-mailpit-precheck.txt | 已提交且未修改 | 750 | A7200ECDFAE1D6691DB5F42F9ADC25CD4C4408611849E5C3115638A00FB2B7F2 | — | 未登记变更目的 |
| app/docs/conditions/external-conditions.json | 已提交且未修改 | 57905 | A6010F51E0C4AB73C48A43AE7889B08FAAA86C8D67CEEE1DAE76EC91C891623B | T004 | 外部条件 25 项（计划任务行 12 类与公共注册表只读查询）与 25 条 PRD 条款依据；每项有首次使用点、无交互入口、限额、清理、缺失影响、授权、状态与解决时限 |
| app/packaging/Dockerfile | 已提交且未修改 | 1190 | 728FBC41EB4A13890410945174AA9F9F5571530B231CBE58AD191B1AC0197703 | — | 未登记变更目的 |
| app/packaging/build-image.Dockerfile | 已提交且未修改 | 1072 | 89DAD6DD8929E966162ABA178B2487BFDDA1AF9089A921434014AF84057D602D | — | 未登记变更目的 |
| app/packaging/cross-build-image.Dockerfile | 已提交且未修改 | 686 | 4A1A0F1B77D4F47FE3493A84B9D67298501FDFA028A981AEEAD7A1C670F68C19 | — | 未登记变更目的 |
| app/packaging/docker-compose.yml | 已提交且未修改 | 779 | BB9735F442592310AF3B2BD751FBB3F8A15F45FDA2379990F677FE8D5F2B152A | — | 未登记变更目的 |
| app/packaging/systemd/install.sh | 已提交且未修改 | 1666 | F432BDE9844C2F825AFF5FB265B87AA4C65E6DA8E0EB61D576CBBFA9406342E3 | — | 未登记变更目的 |
| app/packaging/systemd/nookrel.service | 已提交且未修改 | 650 | 6F666AD85A2C65778ACA8ED00AA3D8AAD3D4B83541926DFDA1A3735F605CBC06 | — | 未登记变更目的 |
| app/packaging/web-test-image.Dockerfile | 已提交且未修改 | 808 | C3E0BEB2AB9C517E305B43D8D454CCCE4A8F4C2FEFA1BD62FC6D4C2A311E0357 | — | 未登记变更目的 |
| app/rust-toolchain.toml | 已提交且未修改 | 126 | D7A3DF16E407A047D1D8DEFFC38F73475F31D708DF8D9BB80649E2DA38487475 | — | 未登记变更目的 |
| app/web/.nvmrc | 已提交且未修改 | 8 | E0A62E13470199467D2410D16633B0A3438DD08104B6718461419482E280B331 | — | 未登记变更目的 |
| app/web/e2e/a11y.spec.ts | M | 1473 | 6254CA9388A51A4F32B98495D2EC8F23F34E3D0A8A9ECE3C4315F25135AC839B | — | 未登记变更目的 |
| app/web/e2e/t029-drafts.spec.ts | 已提交且未修改 | 2014 | F7F89945E5760AE2003ADD9AFA63E03700FD00ED9C9E0EF4EC9492E59ED58AA1 | — | 未登记变更目的 |
| app/web/e2e/t030-auth.spec.ts | ?? | 7285 | 92EEF6EFD9C4AA5DACCA82C9923A1116AA82C0A67F7BE231B04CD2ECDD0E9DB3 | — | 未登记变更目的 |
| app/web/e2e/t031-nav-shell.spec.ts | ?? | 4793 | A70CB84CB8B0A4284DA7746ABD3DB974ADA594DC3204FDA3C6B1C648A78A2715 | — | 未登记变更目的 |
| app/web/e2e/t032-view-states.spec.ts | ?? | 5298 | CE0172EEEB2C96525C6DA125227BEB39C9C2FAB053A26C695D3D5B619C7FA209 | — | 未登记变更目的 |
| app/web/e2e/t033-settings.spec.ts | ?? | 5203 | 8BDDDD884199536B795CAC212F2CA8ECA235E852613CDA3E753C424FC1B01C96 | — | 未登记变更目的 |
| app/web/e2e/t034-projects.spec.ts | ?? | 4024 | 00310994AADCFE88383CF94808274CF3B53E085C935732C0CCFDADF844CD4853 | — | 未登记变更目的 |
| app/web/e2e/t035-project-list.spec.ts | ?? | 5739 | F87EF547D895486915CD3849BD9360A6BD97E6AC9EA48DF58D3A00F87449F93E | — | 未登记变更目的 |
| app/web/e2e/t036-project-home.spec.ts | ?? | 6156 | 0DC5666CF260A4895885FF7017E66C809351203D0039631A6FFC88C006FB1736 | — | 未登记变更目的 |
| app/web/e2e/t037-project-lifecycle.spec.ts | ?? | 3612 | 7BDC509DDE3F64BDE2D365CDAD5AD28322B6D2BF549E1B25DCA95E819ABBB098 | — | 未登记变更目的 |
| app/web/e2e/t038-tasks-core.spec.ts | ?? | 5388 | 6F7284898CE6DF71FBEC0DE9C635C18E82F45FC7FC83708B60646A0A9312C654 | — | 未登记变更目的 |
| app/web/e2e/t039-task-states.spec.ts | ?? | 5236 | 1C4BFFCD4EDE93B6FCEEF4A5CBBD12170660E734FB64283D3AD426F635B66F7F | — | 未登记变更目的 |
| app/web/e2e/t040-task-batch.spec.ts | ?? | 4788 | 297F0747C9725D5FB316FF2367B9452C2DBC76E29C231A72099C168747732AE4 | — | 未登记变更目的 |
| app/web/e2e/t041-task-views.spec.ts | ?? | 7320 | 46C915FA854C580660B3AF998B143BB61FC92BD744854DD8F80E9DEC16B701FF | — | 未登记变更目的 |
| app/web/e2e/t042-task-recurrence.spec.ts | ?? | 4107 | F40490EA75B05CE5C596E49244AB310F83A80CCC6A8BAB86A2E1D0D8D8A996AE | — | 未登记变更目的 |
| app/web/e2e/t043-comments-anchors.spec.ts | ?? | 5612 | FC325E2CFA3E3024A1ED118A3BA4DB14E55560B5D2CF78D929B97E2CF8E28A86 | — | 未登记变更目的 |
| app/web/e2e/t044-sse-notifications.spec.ts | ?? | 5232 | 125A6E181925EBAC91C461515CDC9E68C572F0B722BA4A62978A02089C2EE9DD | — | 未登记变更目的 |
| app/web/e2e/t045-progress.spec.ts | ?? | 5081 | 07EF52A46E97E63AF09A1DF8A16209B82B0D8D0E979081D45F8C94F15033DA1C | — | 未登记变更目的 |
| app/web/e2e/t046-activity-audit.spec.ts | ?? | 5586 | 6F12290A5A3DF42CA453A3964265F6366E50554BD1E2BB7B8A81817784CF3BD5 | — | 未登记变更目的 |
| app/web/e2e/t047-mine-workspace.spec.ts | ?? | 6703 | 59C3A4C29FD17F13EA90E4FA4A690D78AFF4B0401D51022E85FCDEAE809B5E8B | — | 未登记变更目的 |
| app/web/e2e/t048-offboarding-agents.spec.ts | ?? | 6892 | DDC5A000799E7931F734B95A63FD39310A7C17433A3D3145DA02E771862B8F00 | — | 未登记变更目的 |
| app/web/e2e/t052-file-center.spec.ts | ?? | 5167 | 532ABA10A96265D8A60D0E8AFFEFEF5635B93551B507B9465A15B69F6A73ED13 | — | 未登记变更目的 |
| app/web/e2e/t053-safe-previews.spec.ts | ?? | 5305 | DA4A49838654C30016E24F607B84AD02C486E95843F5EAA6DA7C3AB8109BA4BC | — | 未登记变更目的 |
| app/web/index.html | 已提交且未修改 | 295 | 84FB9C7ADA293A9804B5DA4791A6241C26E8EB405A99C2B39F69233E39307CA4 | — | 未登记变更目的 |
| app/web/package-lock.json | 已提交且未修改 | 49676 | 1E6D400A71D0812238177C7E5C203FE68143481B1FE5DDB0E39EF7D01578BD29 | — | 未登记变更目的 |
| app/web/package.json | 已提交且未修改 | 679 | AC7DEE0A62CAD926550B895F631C8F0FFEF2B2B3E4E26F6AA29FAEC4F3BC0C71 | — | 未登记变更目的 |
| app/web/playwright.config.ts | M | 562 | 327C597AADE5E4AA9D3495FE07A3F7DD029D555E7AA2BBDAAB830EED0E87B0F6 | — | 未登记变更目的 |
| app/web/src/App.svelte | M | 6696 | 44C7CE4A354FC148E39DC25C14E7DBCA8B37829CABBECFBBAF8FDA5DAEF98C35 | — | 未登记变更目的 |
| app/web/src/activity/ActivityView.svelte | ?? | 8363 | CC36EBE92BB2A48101620CC9EB4323F322CAFCE44B66927A142D351AAE458D56 | — | 未登记变更目的 |
| app/web/src/api/client.ts | ?? | 2546 | 32297D35A95CDC22B03193220B3E7F6E40C3242E015FCC9431704C07F890B071 | — | 未登记变更目的 |
| app/web/src/auth/AccountSecurityPanel.svelte | ?? | 12744 | 389A72F24C49E535659E66C81B57F73A8085B0C5FAD58D048C8DCD2E07C377CB | — | 未登记变更目的 |
| app/web/src/auth/AuthFlow.svelte | ?? | 15557 | C6456CE35D25B8DF7CC50749E970ECE068FB6827143E2E2BEE62B6CBC5301A4E | — | 未登记变更目的 |
| app/web/src/contracts/types.ts | 已提交且未修改 | 724 | 8B6BED230E5D9895A9D6DFDBD68C6CF369D1B903D1F6D6D69636967CF6910104 | — | 未登记变更目的 |
| app/web/src/drafts/DraftTestPage.svelte | 已提交且未修改 | 3933 | E0B6122AD16B080E3095719397780211BBAD837D481C733ED9D656F1439DECC0 | — | 未登记变更目的 |
| app/web/src/drafts/draftStore.test.ts | 已提交且未修改 | 3918 | 7DD864C0DB0505D20169018E557DAFF42CF6095584ADF10386BEB281A0C87739 | — | 未登记变更目的 |
| app/web/src/drafts/draftStore.ts | 已提交且未修改 | 4431 | 42BCE8C0E2C1454AA373BE701105FA0D6DCF42B6CFAE8ED84FFA66A3195B461C | — | 未登记变更目的 |
| app/web/src/files/FileCenterView.svelte | ?? | 17400 | 5007EC277AB4D5C9EB89984A5C29E23A62772B505F33C0EE910181512806E79C | — | 未登记变更目的 |
| app/web/src/i18n/index.test.ts | 已提交且未修改 | 2337 | FE19FA9C3AF35D8786753C489A34CA3E995B8BA4B26EC5EDCF8DDE360ABEADE6 | — | 未登记变更目的 |
| app/web/src/i18n/index.ts | 已提交且未修改 | 4028 | ABD5288E9184EEA5B818C2114984636A6998EFB3D2BAE42D8311300DB0BA9509 | — | 未登记变更目的 |
| app/web/src/i18n/locales/en.json | M | 22668 | A04C1F23B38E25F97891E26B28BF2191C02ADE98BE04BCB61D03F040B0042961 | — | 未登记变更目的 |
| app/web/src/i18n/locales/zh-CN.json | M | 22290 | DB3EC129466C6D21D4F6A2735D30C64B8BA1E075C57EFC5BD51D6967574C8C37 | — | 未登记变更目的 |
| app/web/src/main.ts | 已提交且未修改 | 235 | A2C2B41A97441673F8BA77B96AF0D4C9DBB8A3FA60E7B8C75EC586EBD8C8AF0E | — | 未登记变更目的 |
| app/web/src/mine/MineView.svelte | ?? | 11071 | E8821F113EE479B5F22E60593B8D6EE4DDC567920EBBEDE7334D2A308B7CF861 | — | 未登记变更目的 |
| app/web/src/progress/ProgressView.svelte | ?? | 12484 | D3E1DD8663BFBB21BA999F30ECED191C8A03A4B0CC0900E628BFF3DCC16CF747 | — | 未登记变更目的 |
| app/web/src/projects/ProjectHome.svelte | ?? | 18811 | A673B080CE8905C9A70D96E0402FBB92FF6C58911437D0B0124DA9F2C5668293 | — | 未登记变更目的 |
| app/web/src/projects/ProjectsView.svelte | ?? | 18291 | 6F805BADFBAC422D8D7878B4F85B6B1699097527442F55F4742CDAA4B70BFB15 | — | 未登记变更目的 |
| app/web/src/settings/SettingsPage.svelte | ?? | 18261 | 933E4514B039DD8A4E0DB74552B7582FCB274C84FEDB5F64077A365055413E56 | — | 未登记变更目的 |
| app/web/src/shell/AppShell.svelte | ?? | 29833 | 1348D8095981E29E393E3ED5F4517B45AD1C3560430503465CEA2F117F2F0626 | — | 未登记变更目的 |
| app/web/src/styles/tokens.css | M | 5633 | 32189B9822BD4C14BEB57208ECCC4BC23C30F246E6793C6CC69743390409DD62 | — | 未登记变更目的 |
| app/web/src/tasks/TasksWorkspace.svelte | ?? | 61304 | 5315A55609DCA366BC77DAB95A19B6F07E83C23C49B18967FBC1B209C9952790 | — | 未登记变更目的 |
| app/web/src/ui/CommentThread.svelte | ?? | 9844 | 06B7B0B29C87880A95A2CCFC33A397960B1FD18C87A1B9D3415B9D64FA6B39EE | — | 未登记变更目的 |
| app/web/src/ui/ViewStateBanner.svelte | ?? | 1744 | CDCF70EBD2645E5D545B03156F78DE55E40E8C0892911810A84507749A919AD7 | — | 未登记变更目的 |
| app/web/src/ui/eventStream.ts | ?? | 3113 | AFD042136CE927BC416BAB6DEA8F2F76630AACDEB7885BAB163082A43DEC78D2 | — | 未登记变更目的 |
| app/web/src/ui/requestGuard.test.ts | ?? | 3026 | CA2EA850F2638D84B63586EE85B57ABD710B54AB03FE0D4470B753026C06A163 | — | 未登记变更目的 |
| app/web/src/ui/requestGuard.ts | ?? | 3460 | BFBC0C2D07F7BF007B04724CDA891460C2B6B044FD0B75655913FFD2203544A5 | — | 未登记变更目的 |
| app/web/src/vite-env.d.ts | 已提交且未修改 | 38 | 65996936FBB042915F7B74A200FCDDE7E410F32A669B1AB9597CFAA4B0FADDB5 | — | 未登记变更目的 |
| app/web/svelte.config.js | 已提交且未修改 | 116 | 27B75E5640BB04CBBBDD131C7D7D0B27189D69080430F35D0EE9DAAD9CE99930 | — | 未登记变更目的 |
| app/web/tsconfig.json | 已提交且未修改 | 885 | C1E1388515163ECBD3FC021110A4AA0D38B4FF66AAEE45350C26D930A7862420 | — | 未登记变更目的 |
| app/web/vite.config.ts | 已提交且未修改 | 530 | DDFA8E7030F0B6EA5A8AAF0EB1A88FDAE0C9721852A6065E0A791D826D1031F3 | — | 未登记变更目的 |
| tools/feature-probes.json | 已提交且未修改 | 7029 | F86C3B7ADEC0ABBF8488BFE1B41F78A9C1996D7C97221B11CABF7CC746531884 | — | 未登记变更目的 |
| tools/nk-arch-fetch.mjs | 已提交且未修改 | 28005 | C50990731D6AC0B2120347044B6DFDCB713DD056880C42F8C6EFBF1ED3E8AF78 | T003 | 注册表与官方资料取证：fetch、sync、compare |
| tools/nk-arch-lib.mjs | 已提交且未修改 | 41452 | 8794C65A218C0AAEE489476C5CEE2E1F62335B7C0E59D885C2AA08352EF42115 | T003 | 架构与依赖决策核对：领域逐字比对、单体边界、依赖登记、快照一致性、许可族、商业边界、字体、SQLite、MCP、分发、双语规范与关联条款落点 |
| tools/nk-arch.mjs | 已提交且未修改 | 18655 | 4B97E6EFF1787FA88D18F6ED9BF933CFAB62CBCBDA57C02958783CF7497901EC | T003 | 决策记录的 check、render 与 verify：生成可读决策记录并从磁盘复核 |
| tools/nk-baseline.mjs | 已提交且未修改 | 2580 | 8BC41A9F43DAF1AAE0963427748EA58696BFEF3B4B5E77F8AF5A4581896575A8 | T001 | 基线核验：摘要、16 节、195 任务行、A01 至 A28 |
| tools/nk-ci.mjs | 已提交且未修改 | 3888 | DB961E17F1E33CD1A3C56A1F3DDA84B37463141347602B34E79991EA78BBEF65 | — | 未登记变更目的 |
| tools/nk-conditions.mjs | 已提交且未修改 | 46023 | EFC2EDF0C0BC91011543B9A232220606ABC8C7F85A927E2A808EB6DA1E9629FC | T004 | 外部条件与预算登记的核对、渲染、复核、到期核对与不含秘密的扫描：类别齐全、五项内容、任务编号、状态与验证记录、预检事实、条款原文与落点、费用覆盖、容量阈值、服务配额与 T003 一致 |
| tools/nk-contract-check.mjs | 已提交且未修改 | 3230 | 8F938F13708B40246112B12FD9E0285C4F1B224DA6E94E69CA8AC3F6E8DF0FD1 | — | 未登记变更目的 |
| tools/nk-gate.mjs | 已提交且未修改 | 4836 | 70B1D4EA5929B4EA81DD0C8E9CE1431A21E0768C3D3D1A2E15C9D1B08EE3BB26 | — | 未登记变更目的 |
| tools/nk-handoff.mjs | 已提交且未修改 | 23379 | 6F2F8B64F083F836196A6943D443A0FC1E51C6C0E25E2B63935C7E45462C5E19 | T003 | 交接文件写入与核验（会话计划第 3 节）；T002 登记之后建立，在此补记 |
| tools/nk-i18n-check.mjs | 已提交且未修改 | 7535 | 565C6EE523D6D7E081948A2C471775C0E0EA68B7BF1F0B11AC8AB59AEA065DCF | — | 未登记变更目的 |
| tools/nk-ledger.mjs | 已提交且未修改 | 19675 | 86B362716F88F7FC9806F2341A385D393A88AE8DFE1F1D6DB8F2C4413B0290D0 | T002 | 实施台账：导出读取与汇总函数供追踪表生成证据列，写入口径不变 |
| tools/nk-lib.mjs | 已提交且未修改 | 13392 | 7C1028694EF83B5BE42F311835CC5DDCF471C8A5B974E58CE908A1D2554996C2 | T001 | 基线、摘要、时间、锁状态、原子创建/替换/归档与互斥区、工作区摘要 |
| tools/nk-license-check.mjs | 已提交且未修改 | 7334 | F1E2AFBE22008BCE801CBFD7F88B7050B5D8EBE283F100961C8D9383488412B7 | — | 未登记变更目的 |
| tools/nk-lock.mjs | 已提交且未修改 | 10006 | 06A18DA4AA6C21D5AD1BCE7CA612328D2C40A47698FBBDC74092E04203766AF0 | T001 | 唯一执行锁：取得、核验、续期、心跳、换项、接管、释放 |
| tools/nk-precompress-web.mjs | 已提交且未修改 | 3565 | BF36E4D81616E72DE19660B345EE5A8D3948EA78005B5DF0B200DEB242FF2B1A | — | 未登记变更目的 |
| tools/nk-remote-e2e.mjs | ?? | 9469 | 2332E61C150A273136538B4866B975AAA02173122A503484BEC28EA46FC61C89 | — | 未登记变更目的 |
| tools/nk-remote-rust-test.mjs | 已提交且未修改 | 3297 | E289876E9EBBDA27E73DB7EAAFF57634E243486E1FE7781F5731059E5C7B16DF | — | 未登记变更目的 |
| tools/nk-secret-scan.mjs | 已提交且未修改 | 3268 | CC8B26331090535434918833674001A37FFDF3A5EC7AAF5E9020A3347A66FE75 | — | 未登记变更目的 |
| tools/nk-trace.mjs | 已提交且未修改 | 25941 | 8A0624BA6034EA5D3BCD82E883F14805D3F2A53C55B668AAAE0E57E49569BB3D | T002 | 需求追踪表核对与生成：PRD 切块、追踪行解析、零孤项零冲突核对、指定核对、语言登记、render 与 verify |
| tools/nk-workspace-check.mjs | 已提交且未修改 | 4445 | 9DD90886464E85FCDF8C9340CA7F8D10CFDD712A5B9A752D8369E74A81776975 | — | 未登记变更目的 |
| tools/test/arch-fetch-negatives.mjs | 已提交且未修改 | 6100 | 2E86CCDDA6C8A7C7F5AF3CDD19F612777F0A35B7A136AC8853A94A7D5EBAA03D | T003 | 抓取工具反例：查询失败不写快照并非零退出、compare 报出四类差异（需联网，只读公开元数据） |
| tools/test/arch-negatives.mjs | 已提交且未修改 | 16932 | 387DF37AD4059FBDC5AA8C51F6D875A9821530E3B2C4FB39F31E83ABEAE78F8E | T003 | 架构核对反例 48 类，在隔离副本上运行 |
| tools/test/conditions-negatives.mjs | 已提交且未修改 | 23185 | 295323DA84D3DC532B4C2B279097A7CEB51005748D8D0FC32A1F7EAFAF82D0C9 | T004 | 外部条件登记反例 63 类，在隔离副本上运行 |
| tools/test/gate-child.mjs | 已提交且未修改 | 658 | 18D64AAE79B682F53A18DE374148FF2B128B2C0AD2043575369E86F4F218D5AF | T001 | 并发闸门子进程 |
| tools/test/gate-negatives.mjs | 已提交且未修改 | 5166 | C6759724B38354459994E64CECF8A8F1AC777F507696C46456576657D1223C04 | — | 未登记变更目的 |
| tools/test/handoff.test.mjs | 已提交且未修改 | 9745 | 6C98222CAD82C763FDD466769D268FCC57C2868CC74232B39787C372C2EF0E05 | T003 | 交接工具协议测试 2 项，协议测试合计 12 项；在此补记 |
| tools/test/protocol.test.mjs | 已提交且未修改 | 23913 | 5631A95D2EF6A87209A3B355A7079BC7DD0267A731F57D2AAAFAC12D04363DD0 | T001 | T001 执行协议测试 10 项 |
| tools/test/t005-negatives.mjs | 已提交且未修改 | 6419 | FB85219588F5E767DF5849E656CB856BFFCCAEC64BA0A538B6E2DE70CF7C91E3 | — | 未登记变更目的 |
| tools/test/takeover-repro.mjs | 已提交且未修改 | 3280 | 66BCDE63DE6EB9F1168346CABFA904F6FED52F96E34F94EE7EABDC859CEC4C6D | T001 | 并发接管复现脚本 |
| tools/test/trace-negatives.mjs | 已提交且未修改 | 12072 | 906E20096ADE6879B5DE80712D6BCC93D7A4E1D258B2ADB7F92E06EDB9A7A320 | T002 | 追踪表核对器反例：隔离副本上 26 例偏差均被识别，恢复后通过 |
| tools/trace/i18n-surfaces.txt | 已提交且未修改 | 8838 | 6A2870D0598EA86716A8739B889F2F5B7CB65EAC7723C87FB31C83F9B4BBF3AA | T002 | PRD 2.3 语言与区域登记：表面 21、选择顺序 13、数据不变量 10 |
| tools/trace/requirements.txt | 已提交且未修改 | 142054 | 89479C280245ED691D2970A7CD17437C76D41B0EE8FC62E63DA5DD4FCE705D72 | T002 | 追踪表源：822 条追踪行，覆盖 346 个承载要求的 PRD 条款块 |

记录文件分别校验（内容随执行变化，不进入工作区摘要）：

- **执行锁**：持有中：NK-H-AGY-20261214-S02-AUDIT，任务 T053 尝试 1，心跳 2026-12-14T04:11:36.353Z
- **台账**：Nookrel-Progress.md：FCF1DF78109C02097C33493F2C85CB1CEACA055A7B5EB4FCC3E6FEA445EAC9C1，记录 342 条，末条 REC-T053-0342
- **追踪表**：Nookrel-Traceability.md：254287 字节，SHA-256 6E598DA60BB945AC10C2034E46831605A7EE98AC5484D1692050364477600264；verify 退出 0
- **证据目录**：evidence/baseline-2026-12-13/：424 个文件，索引摘要 1D52DA62B9174823A1AED63F757238E447FBDE3ABDB814DBCB832F688E2200ED

现有架构决策、接口契约、迁移与兼容限制：

- 数据库迁移演进至 V029（V022 任务、V023 状态依赖、V024 批量撤销、V025 重复任务、V026 评论锚点、V027 SSE 事件流与站内通知、V028 项目与全局动态、V029 本地私有文件存储/目录/版本/衍生依赖/引用与分片上传会话）。
- 所有重型业务视图（TasksWorkspace、ProgressView、ActivityView、MineView、SettingsPage、FileCenterView）均按需懒加载，确保登录首屏 Brotli 严格保持在 30 KiB 内（当前 30,556 B）。
- 文件存储采用私有暂存区 + 内容寻址不可变原件（BLAKE3+SHA-256 校验清单）+ 同卷原子重命名发布 + 跨项目物理去重零命中提示；存储状态（storage_status）与解析状态（parse_status）分离，失败或加密原件仍可校验且绝不伪造扫描页/压缩包正文。
- 按会话 02 边界严格不提前开发 T054+ ProseMirror 文档编辑器、结构化数据表或工作簿编辑器。

## 验证

| 测试入口 | 命令 | 预期 |
| --- | --- | --- |
| 本地 17 项综合门禁 | `node tools/nk-ci.mjs --task T053` | 17/17 PASS，0 警告 0 跳过 |
| 远程 Rust 全量格式化、Clippy 与测试 | `node tools/nk-remote-rust-test.mjs --fmt --out-dir .nk-work/T053/evidence --tag t053-c01` | fmt=OK, clippy=OK, 全工作区单元与集成测试（含 t030–t053）EXIT: 0 |
| 远程前端检查、预压缩同步与 Playwright 端到端实测 | `node tools/nk-remote-e2e.mjs --out-dir .nk-work/T053/evidence --tag t053-c03 --pull-dist --with-backend --spec e2e/t053-safe-previews.spec.ts` | svelte-check 0 err/warn, Vitest 9/9, zh-CN/en 0 axe-core violations, EXIT: 0 |
| 交接与台账核验 | `node tools/nk-handoff.mjs verify && node tools/nk-ledger.mjs verify && node tools/nk-trace.mjs verify` | 全部 ok: true |

- **环境版本**：Node v24.12.0，win32 x64
- 本地控制端：Windows（d:/codex/Nookrel）；远程构建测试机：debian@51.161.87.152（Debian 13 Linux，Rust + Playwright Chromium + SQLite 3.55+）。
- 会话 02 全程使用合成测试账号与临时目录，未连接任何外部付费服务，未发布生产。

数据集：

- 项目样本：prj_a / prj_b（T049 跨项目同内容物理去重与隔离）、MineProj（T047 个人工作台收藏与撤权）、OffboardProj（T048 离职移交与署名保留）、FilesProj / PreviewProj（T052–T053 文件中心与多格式预览）。
- 测试角色：root_admin（团队全局治理、独立安全审计与全局 Agent 凭据签发）、project_admin（项目级管理，禁止签发全局凭据 403）、editor（任务/评论/文件读写）、viewer（只读且禁写 403）、member（普通成员无安全审计与他项目可见性）、Agent（含归属人、暂停/恢复与主负责人接管）。
- SSE 事件位置：stream_events 单调递增提交序号 seq（有界通道容量 64，断线重连支持 cursor=0/历史游标回放，跨度 > 200 触发 resync，滞后断连与撤权立即终止流）。
- 上传批次样本：file_upload_sessions / file_upload_chunks（3 分片 30 字节重启仅补缺片 chunk 1、chunk 0 篡改替换返回 409、超额 413、过期 410 与临时目录回收、重复 complete 幂等仅生成 v1、撤权阻断续传/发布/下载、HTTP Range bytes=10-19 返回 206）。
- 不可变原件摘要机制：files_private/blobs/{p1}/{p2}/{blake3} 与 files_private/manifests/{p1}/{p2}/{blake3}.manifest.json 记录流式 BLAKE3 + SHA-256 双摘要与字节数；验证样本覆盖 notes.txt（30 B，BLAKE3 流式校验通过）、fake.png（扩展名错配但原件 stored 可校验）、secret.pdf（加密 parse_status=encrypted 但原件 stored 可校验）、bomb.zip（压缩比超预算拦截）、rotated.jpg（EXIF Orientation=6 -> 90°）、scan.pdf（第 2 页无文本扫描页 scanned_no_text=true 且 text=null）。

预期与实测：

- T030–T053 共 24 项全部一次或修复复测后通过，累计连续通过 T001–T053（53/53）。
- 核对通过：个人语言偏好隔离（zh-CN/en）、成员/Agent 实时撤权（会话/收藏/上传续传/发布/下载/旧版本链接即时失效）、断线草稿与 SSE 游标恢复、分片上传重试与防替换、不可变原件双摘要校验与扫描页零伪造正文。

证据位置及摘要：

- evidence/baseline-2026-12-13/T001/：18 个文件
- evidence/baseline-2026-12-13/T002/：11 个文件
- evidence/baseline-2026-12-13/T003/：21 个文件
- evidence/baseline-2026-12-13/T004/：32 个文件
- evidence/baseline-2026-12-13/T005/：45 个文件
- evidence/baseline-2026-12-13/T006/：14 个文件
- evidence/baseline-2026-12-13/T007/：9 个文件
- evidence/baseline-2026-12-13/T008/：12 个文件
- evidence/baseline-2026-12-13/T009/：5 个文件
- evidence/baseline-2026-12-13/T010/：11 个文件
- evidence/baseline-2026-12-13/T011/：6 个文件
- evidence/baseline-2026-12-13/T012/：5 个文件
- evidence/baseline-2026-12-13/T013/：5 个文件
- evidence/baseline-2026-12-13/T014/：5 个文件
- evidence/baseline-2026-12-13/T015/：5 个文件
- evidence/baseline-2026-12-13/T016/：5 个文件
- evidence/baseline-2026-12-13/T017/：5 个文件
- evidence/baseline-2026-12-13/T018/：5 个文件
- evidence/baseline-2026-12-13/T019/：6 个文件
- evidence/baseline-2026-12-13/T020/：5 个文件
- evidence/baseline-2026-12-13/T021/：5 个文件
- evidence/baseline-2026-12-13/T022/：5 个文件
- evidence/baseline-2026-12-13/T023/：5 个文件
- evidence/baseline-2026-12-13/T024/：5 个文件
- evidence/baseline-2026-12-13/T025/：5 个文件
- evidence/baseline-2026-12-13/T026/：5 个文件
- evidence/baseline-2026-12-13/T027/：5 个文件
- evidence/baseline-2026-12-13/T028/：5 个文件
- evidence/baseline-2026-12-13/T029/：6 个文件
- evidence/baseline-2026-12-13/T030/：9 个文件
- evidence/baseline-2026-12-13/T031/：7 个文件
- evidence/baseline-2026-12-13/T032/：7 个文件
- evidence/baseline-2026-12-13/T033/：7 个文件
- evidence/baseline-2026-12-13/T034/：8 个文件
- evidence/baseline-2026-12-13/T035/：7 个文件
- evidence/baseline-2026-12-13/T036/：7 个文件
- evidence/baseline-2026-12-13/T037/：7 个文件
- evidence/baseline-2026-12-13/T038/：7 个文件
- evidence/baseline-2026-12-13/T039/：7 个文件
- evidence/baseline-2026-12-13/T040/：7 个文件
- evidence/baseline-2026-12-13/T041/：6 个文件
- evidence/baseline-2026-12-13/T042/：7 个文件
- evidence/baseline-2026-12-13/T043/：7 个文件
- evidence/baseline-2026-12-13/T044/：7 个文件
- evidence/baseline-2026-12-13/T045/：7 个文件
- evidence/baseline-2026-12-13/T046/：5 个文件
- evidence/baseline-2026-12-13/T047/：5 个文件
- evidence/baseline-2026-12-13/T048/：5 个文件
- evidence/baseline-2026-12-13/T049/：3 个文件
- evidence/baseline-2026-12-13/T050/：3 个文件
- evidence/baseline-2026-12-13/T051/：3 个文件
- evidence/baseline-2026-12-13/T052/：5 个文件
- evidence/baseline-2026-12-13/T053/：5 个文件
总索引摘要 1D52DA62B9174823A1AED63F757238E447FBDE3ABDB814DBCB832F688E2200ED（424 个文件，4737479 字节）。

- **锁归档（governance，另计）**：7 个文件，摘要 C7C250F2576B17DB82DC8FC6E07DA8F05C5738D6E83FAE2441F822CA78239798
- **最新失败**：无

必须重跑的回归范围：

- 会话 03 新增编辑器或文件引用模块后，需继续跑全量 Rust 回归、nk-i18n-check --src、预压缩首屏体积核验（<= 30 KiB）及 nk-ci。

- **双语与部署覆盖**：覆盖简体中文（zh-CN）与英文（en）双语 UI、桌面与窄屏响应、键盘焦点、空态/重试及 0 axe-core 违规；预压缩 Brotli/gzip 嵌入单二进制在 Debian 13 Linux 构建机通过实时编译与 Playwright 端到端验证。

## 外部状态

| 项目 | 状态 |
| --- | --- |
| 服务与进程 | 无常驻生产服务；仅本地开发与远程 Debian 13 构建机临时测试进程（测试结束后均已退出）。 |
| 作业和租约标识 | 执行锁 NK-H-AGY-20261214-S02-01 将在交接核验完成后立即释放，心跳守护进程将同步停止。 |
| 已创建资源 | 所有测试数据库与 files_private 目录均建于临时目录并在测试结束清理；代码与证据归档于工作区与 evidence/baseline-2026-12-13/。 |
| 已提交副作用 | 仅本地工作区文件修改、台账追加（REC-T030 至 REC-T053-0342）、追踪表渲染与证据归档；无外部系统写入或生产发布。 |
| 幂等标识 | 分片上传完成（file_upload_sessions.status=completed 单版本幂等）、批量任务操作与活动流 batch_uid 唯一约束。 |
| 清理范围 | 上传取消与过期清理均已验证回收 staging/uploads/{session_uid} 目录；崩溃注入验证 staging 零残留。 |
| 暂停或恢复方式 | 从 T054 恢复；执行前重新获取唯一执行锁并核对 Nookrel-Handoff.md、Nookrel-Ledger.jsonl、Nookrel-Traceability.md。 |
| 凭据引用（只记引用，不记秘密） | 远程构建机 SSH 密钥仅通过环境变量 NOOKREL_SSH_KEY 引用本地路径，未写入仓库或交接正文。 |
| 非适用字段及原因 | 无生产部署与外部第三方 SaaS 联调。 |

## 待办与风险

待办：

- 待接入的真实模块编号（后续会话按计划补齐，本段未提前开发）：
- T054–T058：ProseMirror 富文本文档编辑器、块存储、稳定段落锚点、文档文件夹/模板/双向链接（接入项目主页 docs 模块与评论锚点）。
- T068 / T080：结构化数据表视图、记录详情、评论锚点与文件引用联动（接入项目主页 tables 模块）。
- T093 / T105：工作簿/电子表格计算、文件导入导出与引用联动。
- T114 / T119 / T121 / T128：个人工作台私人 AI 会话、待确认变更审批、动态流内置 AI 发起人与网页 Agent 通道标注、项目规划助手。
- T140–T142 / T145 / T147：外部 Agent 凭据向导/执行取消/成果审核、REST/MCP 接口身份动态与审计标注及全链路验收。

风险：

- 登录首屏 Brotli 体积当前为 30,556 B（预算上限 30,720 B，余量 164 B）。会话 03（T054+）新增大量编辑器/表格文案时，建议将非登录页词条拆分为按需加载分包或精简公共词条，防止超 30 KiB 预算。

下一项所需权限和环境：保持远程 Debian 13 构建机（51.161.87.152）SSH 可达与 Playwright/Rust 环境就绪，开启会话 03 执行 T054 起任务。


## 恢复核验

- Nookrel-PRD.md（SHA-256 12F21B9862AB9BB51E3B0C0FC993E642F5C7BC4FB441ACB967C62D30D9663A66）
- Nookrel-Implementation-Plan.md（SHA-256 F3EA38C49BB6D53EEDA9E975DE4087E75FCBF19DCC7D6A3CF83E9398B2C63D78）
- Nookrel-Session-Plan.md
- Nookrel-Handoff.md
- Nookrel-Ledger.jsonl
- Nookrel-Traceability.md

恢复当前检查项的步骤：

- 核验基线、台账、追踪表与交接一致（nk-handoff verify / nk-ledger verify / nk-trace verify）
- 申请会话 03 唯一执行锁并启动心跳
- 从唯一恢复位置 T054 开始领取并串行执行

连续业务样例：T030–T053 全量自动化 Rust 集成测试与 Playwright 端到端用例（app/crates/nookrel-web/tests/t030..t053 与 app/web/e2e/t030..t053）均已固化并可重复回放。

机器核对字段（verify 按此比对）：

```json
{
  "generated_at_utc": "2026-12-14T04:11:36.433Z",
  "reason": "会话 02（T030–T053）审查修复与全量回归通过，完成终版交接并放行 T054",
  "snapshot": "evidence/baseline-2026-12-13/handoff/handoff-20261214T041136Z-044.md",
  "session": "02",
  "task": "T053",
  "attempt": 1,
  "status": "通过",
  "contiguous_passed_through": "T053",
  "first_unpassed": "T054",
  "ledger_last_record_id": "REC-T053-0342",
  "ledger_sha256": "FCF1DF78109C02097C33493F2C85CB1CEACA055A7B5EB4FCC3E6FEA445EAC9C1",
  "traceability_sha256": "6E598DA60BB945AC10C2034E46831605A7EE98AC5484D1692050364477600264",
  "trace_verify": true,
  "evidence_digest": "1D52DA62B9174823A1AED63F757238E447FBDE3ABDB814DBCB832F688E2200ED",
  "evidence_files": 424,
  "workspace_digest": "576734AFD7AB05AC0DB18D8725A5AE06B6356A5F7EEE1E02CBB9484D472BB778",
  "workspace_file_count": 282,
  "git_head": "c3b2d882ab2de2d029bc78a0b8fa934d9a87bb2e",
  "dispatch": "接续下一段"
}
```

## 调度结果

| 项目 | 值 |
| --- | --- |
| 调度结果 | 接续下一段 |
| 判断依据 | 会话 02 范围内 T030–T053 共 24 项全部连续通过（累计连续通过 T001–T053 共 53 项），全量 Rust fmt/clippy/test、Playwright 双语（zh-CN/en）实测与 axe-core 0 违规、预压缩首屏体积 <= 30 KiB 及 nk-ci 17/17 全部通过，按会话边界在 T053 后停止且未领取 T054。 |
| 下一次启动 | T054 |

## 历次交接索引

| 时间 | 原因 | 快照副本 | 台账末条 | 连续通过至 | 当前项 | 调度结果 |
| --- | --- | --- | --- | --- | --- | --- |
| 2026-12-13T20:22:01+08:00 | 首次交接：T002 通过后建立，早于首次连接远程构建机 | evidence/baseline-2026-12-13/handoff/handoff-20261213T122201Z-001.md | REC-T002-0028 | T002 | T002 通过 | 续跑或回退 |
| 2026-12-13T20:22:44+08:00 | 首次交接：T002 通过后建立，早于首次连接远程构建机（修订排版后重写） | evidence/baseline-2026-12-13/handoff/handoff-20261213T122244Z-002.md | REC-T002-0028 | T002 | T002 通过 | 续跑或回退 |
| 2026-12-13T22:59:36+08:00 | 任务交接：T003 登记通过后更新，早于首次连接远程构建机 | evidence/baseline-2026-12-13/handoff/handoff-20261213T145936Z-003.md | REC-T003-0046 | T003 | T003 通过 | 续跑或回退 |
| 2026-12-13T23:03:08+08:00 | T004 领取后、首次连接远程开发机之前更新 | evidence/baseline-2026-12-13/handoff/handoff-20261213T150308Z-004.md | REC-T004-0047 | T003 | T004 进行中 | 续跑或回退 |
| 2026-12-13T23:35:58+08:00 | 任务交接：T004 的登记工具、登记源与证据已完成，登记台账之前更新 | evidence/baseline-2026-12-13/handoff/handoff-20261213T153558Z-005.md | REC-T004-0047 | T003 | T004 进行中 | 续跑或回退 |
| 2026-12-13T23:38:46+08:00 | 任务交接：T004 登记通过之后、T005 领取之前更新 | evidence/baseline-2026-12-13/handoff/handoff-20261213T153846Z-006.md | REC-T004-0058 | T004 | T004 通过 | 续跑或回退 |
| 2026-12-13T23:43:51+08:00 | 任务交接：T005 领取之后、首次在构建机取得编译环境之前更新 | evidence/baseline-2026-12-13/handoff/handoff-20261213T154351Z-007.md | REC-T005-0059 | T004 | T005 进行中 | 续跑或回退 |
| 2026-12-13T23:55:21+08:00 | T005 C01：变更 CH-01 已登记、尚未在构建机上执行 | evidence/baseline-2026-12-13/handoff/handoff-20261213T155521Z-008.md | REC-T005-0059 | T004 | T005 进行中 | 续跑或回退 |
| 2026-12-14T00:02:20+08:00 | T005 C01：变更 CH-01 第 1 步已完成并登记，派生构建镜像之前 | evidence/baseline-2026-12-13/handoff/handoff-20261213T160220Z-009.md | REC-T005-0059 | T004 | T005 进行中 | 续跑或回退 |
| 2026-12-14T01:08:33+08:00 | 用户要求停止：汇总进度并交接（T005 的 C01 进行中） | evidence/baseline-2026-12-13/handoff/handoff-20261213T170833Z-010.md | REC-T005-0059 | T004 | T005 进行中 | 续跑或回退 |
| 2026-12-14T01:10:02+08:00 | 用户要求停止：汇总进度并交接（T005 的 C01 进行中） | evidence/baseline-2026-12-13/handoff/handoff-20261213T171002Z-011.md | REC-T005-0059 | T004 | T005 进行中 | 续跑或回退 |
| 2026-12-14T01:10:33+08:00 | 用户要求停止：汇总进度并交接（T005 的 C01 进行中） | evidence/baseline-2026-12-13/handoff/handoff-20261213T171033Z-012.md | REC-T005-0059 | T004 | T005 进行中 | 续跑或回退 |
| 2026-12-14T01:10:46+08:00 | 用户要求停止：汇总进度并交接（T005 的 C01 进行中） | evidence/baseline-2026-12-13/handoff/handoff-20261213T171046Z-013.md | REC-T005-0059 | T004 | T005 进行中 | 续跑或回退 |
| 2026-12-14T01:36:14+08:00 | 任务交接：T005 登记通过之后、T006 领取之前更新 | evidence/baseline-2026-12-13/handoff/handoff-20261213T173614Z-014.md | REC-T005-0071 | T005 | T005 通过 | 续跑或回退 |
| 2026-12-14T01:45:18+08:00 | 任务交接：T006 登记通过之后、T007 领取之前更新 | evidence/baseline-2026-12-13/handoff/handoff-20261213T174518Z-015.md | REC-T006-0079 | T006 | T006 通过 | 续跑或回退 |
| 2026-12-14T01:50:16+08:00 | 触发实施计划阻塞条件：T001–T007 连续有效通过，T008 到期外部条件缺口（EC-05、EC-06、EC-07）需用户提供或授权，按第 3 节完成交接并释放锁 | evidence/baseline-2026-12-13/handoff/handoff-20261213T175016Z-016.md | REC-T007-0088 | T007 | T007 通过 | 等待解阻 |
| 2026-12-14T04:48:23+08:00 | 解阻复核未完全满足：EC-05（107.172.231.98，x86_64 Debian 11 systemd）已核验具备；但用户提供的 167.17.74.91 实测为 x86_64（Debian 13）且未安装 Docker，不满足 EC-06（ARM64 原生）与 EC-07（ARM64 容器运行时），继续停在 T008 等待解阻 | evidence/baseline-2026-12-13/handoff/handoff-20261213T204823Z-017.md | REC-T007-0088 | T007 | T008 未开始 | 等待解阻 |
| 2026-12-14T04:48:36+08:00 | 解阻复核未完全满足：EC-05（107.172.231.98，x86_64 Debian 11 systemd）已核验具备；但用户提供的 167.17.74.91 实测为 x86_64（Debian 13）且未安装 Docker，不满足 EC-06（ARM64 原生）与 EC-07（ARM64 容器运行时），继续停在 T008 等待解阻 | evidence/baseline-2026-12-13/handoff/handoff-20261213T204836Z-018.md | REC-T007-0088 | T007 | T008 未开始 | 等待解阻 |
| 2026-12-14T05:07:56+08:00 | 任务交接：T008 登记通过之后、T009 领取之前更新 | evidence/baseline-2026-12-13/handoff/handoff-20261213T210756Z-019.md | REC-T008-0095 | T008 | T008 通过 | 续跑或回退 |
| 2026-12-14T05:10:34+08:00 | 任务交接：T009 登记通过之后、T010 领取之前更新 | evidence/baseline-2026-12-13/handoff/handoff-20261213T211034Z-020.md | REC-T009-0101 | T009 | T009 通过 | 续跑或回退 |
| 2026-12-14T05:13:04+08:00 | 任务交接：T010 登记通过之后、T011 领取之前更新 | evidence/baseline-2026-12-13/handoff/handoff-20261213T211304Z-021.md | REC-T010-0108 | T010 | T010 通过 | 续跑或回退 |
| 2026-12-14T05:15:43+08:00 | 任务交接：T011 登记通过之后、T012 领取之前更新 | evidence/baseline-2026-12-13/handoff/handoff-20261213T211543Z-022.md | REC-T011-0110 | T011 | T011 通过 | 续跑或回退 |
| 2026-12-14T05:16:00+08:00 | 任务交接：T011 登记通过之后、T012 领取之前更新 | evidence/baseline-2026-12-13/handoff/handoff-20261213T211600Z-023.md | REC-T011-0113 | T011 | T011 通过 | 续跑或回退 |
| 2026-12-14T05:20:33+08:00 | 任务交接：T012 登记通过之后、T013 领取之前更新 | evidence/baseline-2026-12-13/handoff/handoff-20261213T212033Z-024.md | REC-T012-0118 | T012 | T012 通过 | 续跑或回退 |
| 2026-12-14T05:22:18+08:00 | 任务交接：T013 登记通过之后、T014 领取之前更新 | evidence/baseline-2026-12-13/handoff/handoff-20261213T212218Z-025.md | REC-T013-0123 | T013 | T013 通过 | 续跑或回退 |
| 2026-12-14T05:24:32+08:00 | 任务交接：T014 登记通过之后、T015 领取之前更新 | evidence/baseline-2026-12-13/handoff/handoff-20261213T212432Z-026.md | REC-T014-0128 | T014 | T014 通过 | 续跑或回退 |
| 2026-12-14T05:26:29+08:00 | 任务交接：T015 登记通过之后、T016 领取之前更新 | evidence/baseline-2026-12-13/handoff/handoff-20261213T212629Z-027.md | REC-T015-0133 | T015 | T015 通过 | 续跑或回退 |
| 2026-12-14T05:28:57+08:00 | 任务交接：T016 登记通过之后、T017 领取之前更新 | evidence/baseline-2026-12-13/handoff/handoff-20261213T212857Z-028.md | REC-T016-0138 | T016 | T016 通过 | 续跑或回退 |
| 2026-12-14T05:31:07+08:00 | 任务交接：T017 登记通过之后、T018 领取之前更新 | evidence/baseline-2026-12-13/handoff/handoff-20261213T213107Z-029.md | REC-T017-0143 | T017 | T017 通过 | 续跑或回退 |
| 2026-12-14T05:33:26+08:00 | 外部条件 EC-08 在 T019 到期缺失，按会话计划第 2.2.6 节与第 3 节于 T018 登记通过、T019 领取前停止并交接（等待解阻） | evidence/baseline-2026-12-13/handoff/handoff-20261213T213326Z-030.md | REC-T018-0148 | T018 | T018 通过 | 等待解阻 |
| 2026-12-14T06:20:54+08:00 | 任务交接：T019 登记通过之后、T020 领取之前更新 | evidence/baseline-2026-12-13/handoff/handoff-20261213T222054Z-031.md | REC-T019-0153 | T019 | T019 通过 | 续跑或回退 |
| 2026-12-14T06:23:20+08:00 | 任务交接：T020 登记通过之后、T021 领取之前更新 | evidence/baseline-2026-12-13/handoff/handoff-20261213T222320Z-032.md | REC-T020-0158 | T020 | T020 通过 | 续跑或回退 |
| 2026-12-14T06:25:57+08:00 | 任务交接：T021 登记通过之后、T022 领取之前更新 | evidence/baseline-2026-12-13/handoff/handoff-20261213T222557Z-033.md | REC-T021-0163 | T021 | T021 通过 | 续跑或回退 |
| 2026-12-14T06:28:10+08:00 | 任务交接：T022 登记通过之后、T023 领取之前更新 | evidence/baseline-2026-12-13/handoff/handoff-20261213T222810Z-034.md | REC-T022-0168 | T022 | T022 通过 | 续跑或回退 |
| 2026-12-14T06:30:34+08:00 | 任务交接：T023 登记通过之后、T024 领取之前更新 | evidence/baseline-2026-12-13/handoff/handoff-20261213T223034Z-035.md | REC-T023-0173 | T023 | T023 通过 | 续跑或回退 |
| 2026-12-14T06:33:12+08:00 | 任务交接：T024 登记通过之后、T025 领取之前更新 | evidence/baseline-2026-12-13/handoff/handoff-20261213T223312Z-036.md | REC-T024-0178 | T024 | T024 通过 | 续跑或回退 |
| 2026-12-14T06:35:33+08:00 | 任务交接：T025 登记通过之后、T026 领取之前更新 | evidence/baseline-2026-12-13/handoff/handoff-20261213T223533Z-037.md | REC-T025-0183 | T025 | T025 通过 | 续跑或回退 |
| 2026-12-14T06:38:02+08:00 | 任务交接：T026 登记通过之后、T027 领取之前更新 | evidence/baseline-2026-12-13/handoff/handoff-20261213T223802Z-038.md | REC-T026-0188 | T026 | T026 通过 | 续跑或回退 |
| 2026-12-14T06:40:38+08:00 | 任务交接：T027 登记通过之后、T028 领取之前更新 | evidence/baseline-2026-12-13/handoff/handoff-20261213T224038Z-039.md | REC-T027-0193 | T027 | T027 通过 | 续跑或回退 |
| 2026-12-14T06:43:14+08:00 | 任务交接：T028 登记通过之后、T029 领取之前更新 | evidence/baseline-2026-12-13/handoff/handoff-20261213T224314Z-040.md | REC-T028-0198 | T028 | T028 通过 | 续跑或回退 |
| 2026-12-14T06:45:20+08:00 | 会话 01（T001–T029）全部连续通过，按会话计划于 T029 通过后停止交接，不领取 T030 | evidence/baseline-2026-12-13/handoff/handoff-20261213T224520Z-041.md | REC-T029-0203 | T029 | T029 通过 | 续跑或回退 |
| 2026-12-14T07:48:13+08:00 | 会话 01（T001–T029）全量审查修复与回归通过，完成终版交接并放行下一段（T030） | evidence/baseline-2026-12-13/handoff/handoff-20261213T234813Z-042.md | REC-T029-0203 | T029 | T029 通过 | 接续下一段 |
| 2026-12-14T11:52:46+08:00 | 会话 02（T030–T053）全部实测通过，按边界停止并放行下一段（T054） | evidence/baseline-2026-12-13/handoff/handoff-20261214T035246Z-043.md | REC-T053-0342 | T053 | T046 通过 | 接续下一段 |
| 2026-12-14T12:11:36+08:00 | 会话 02（T030–T053）审查修复与全量回归通过，完成终版交接并放行 T054 | evidence/baseline-2026-12-13/handoff/handoff-20261214T041136Z-044.md | REC-T053-0342 | T053 | T053 通过 | 接续下一段 |

