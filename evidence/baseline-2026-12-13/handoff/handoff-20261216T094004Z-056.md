# Nookrel 交接记录

生成于 2026-12-16T17:40:04+08:00（UTC 2026-12-16T09:40:04.137Z）。原因：会话 06（T119–T138）全量审查加固修复与回归通过，终版交接放行下一段（T139）。本文件是当前唯一入口，历次副本保存在 evidence/baseline-2026-12-13/handoff/。

## 身份与版本

| 项目 | 值 |
| --- | --- |
| 会话号 / 尝试号 | 会话 06 / 当前任务 T138 尝试 1 |
| 时间与时区 | 2026-12-16T17:40:04+08:00；UTC 2026-12-16T09:40:04.137Z |
| 执行者 | Antigravity-Session06-Swarm |
| 根路径 | D:/codex/Nookrel |
| 分支 / 提交 | main / 02cc82ffddd696e3303bcd5c9498a73a569a8b08 |
| 基线摘要（PRD） | 12F21B9862AB9BB51E3B0C0FC993E642F5C7BC4FB441ACB967C62D30D9663A66 |
| 基线摘要（实施计划） | F3EA38C49BB6D53EEDA9E975DE4087E75FCBF19DCC7D6A3CF83E9398B2C63D78 |
| 基线日期 / 证据目录 | 2026-12-13 / evidence/baseline-2026-12-13/ |
| 当前构建 | nookrel 0.1.0 (Rust 1.100.1, SQLite Migration V057, rmcp =3.13.0 真实 wire 模型单端口零 chrono, OpenAPI 3.1.0 [71/71 路由与 utoipa::ToSchema 契约 1:1 校验], MCP 协议 2026-07-28..2024-11-05 [initialize 上限 2025-11-25], 71 个 MCP 工具, @modelcontextprotocol/sdk@1.32.2 MIT, Microsoft Excel 16.0.20625.20206, Web index-DIsIPEVq.js.br = 24,888 B <= 30,720 B) |
| 冻结候选标识 | 无（冻结候选在 T160 建立，尚未到达）；基线 Nookrel-PRD.md (12F21B9862AB9BB51E3B0C0FC993E642F5C7BC4FB441ACB967C62D30D9663A66)、Nookrel-Implementation-Plan.md (F3EA38C49BB6D53EEDA9E975DE4087E75FCBF19DCC7D6A3CF83E9398B2C63D78)、Nookrel-Session-Plan.md (40A37AEC9A0D8B8728C125292E486CA9A122D00ED6B5049C2F262AE57B09EC1B) |

## 进度边界

| 项目 | 值 |
| --- | --- |
| 连续通过至 | T138（共 138 项） |
| 当前编号与状态 | T138：通过（尝试 1） |
| 首个未通过项 | T139 |
| 首个待做动作 | 会话 06（T119–T138）已全部连续通过并完成全量深度审查修复与终版交接核验。下一会话（会话 07，T139–T156）须先执行 nk-handoff.mjs verify、nk-ledger.mjs verify、nk-trace.mjs verify 与 nk-gate.mjs --task T139，取得新执行锁后从 T139 开始顺序执行（本会话严格止于 T138，未领取 T139，未发布生产）。 |
| 允许的最后编号 | T138 |
| 应使用的提示词 | 同一执行权内继续用 Nookrel-Session-Plan.md 第 4 节“会话 会话 06”提示词（上限 T138）；中断或换执行者后用第 5 节通用续跑提示词 |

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
- T054：通过@1，检查项 4/4 通过
- T055：通过@1，检查项 4/4 通过
- T056：通过@1，检查项 4/4 通过
- T057：通过@1，检查项 4/4 通过
- T058：通过@1，检查项 4/4 通过
- T059：通过@1，检查项 4/4 通过
- T060：通过@1，检查项 4/4 通过
- T061：通过@1，检查项 4/4 通过
- T062：通过@1，检查项 4/4 通过
- T063：通过@1，检查项 4/4 通过
- T064：通过@1，检查项 4/4 通过
- T065：通过@1，检查项 3/3 通过
- T066：通过@1，检查项 3/3 通过
- T067：通过@1，检查项 3/3 通过
- T068：通过@1，检查项 3/3 通过
- T069：通过@1，检查项 3/3 通过
- T070：通过@1，检查项 3/3 通过
- T071：通过@1，检查项 3/3 通过
- T072：通过@1，检查项 3/3 通过
- T073：通过@1，检查项 3/3 通过
- T074：通过@1，检查项 3/3 通过
- T075：通过@1，检查项 3/3 通过
- T076：通过@1，检查项 3/3 通过
- T077：通过@1，检查项 3/3 通过
- T078：通过@1，检查项 3/3 通过
- T079：通过@1，检查项 3/3 通过
- T080：通过@1，检查项 3/3 通过
- T081：通过@1，检查项 3/3 通过
- T082：通过@1，检查项 4/4 通过
- T083：通过@1，检查项 3/3 通过
- T084：通过@1，检查项 3/3 通过
- T085：通过@1，检查项 3/3 通过
- T086：通过@1，检查项 3/3 通过
- T087：通过@1，检查项 3/3 通过
- T088：通过@1，检查项 3/3 通过
- T089：通过@1，检查项 3/3 通过
- T090：通过@1，检查项 3/3 通过
- T091：通过@1，检查项 3/3 通过
- T092：通过@1，检查项 3/3 通过
- T093：通过@1，检查项 3/3 通过
- T094：通过@1，检查项 3/3 通过
- T095：通过@1，检查项 3/3 通过
- T096：通过@1，检查项 3/3 通过
- T097：通过@1，检查项 3/3 通过
- T098：通过@1，检查项 3/3 通过
- T099：通过@1，检查项 3/3 通过
- T100：通过@1，检查项 3/3 通过
- T101：通过@1，检查项 3/3 通过
- T102：通过@1，检查项 3/3 通过
- T103：通过@1，检查项 2/2 通过
- T104：通过@1，检查项 3/3 通过
- T105：通过@1，检查项 3/3 通过
- T106：通过@1，检查项 3/3 通过
- T107：通过@1，检查项 2/2 通过
- T108：通过@1，检查项 2/2 通过
- T109：通过@1，检查项 2/2 通过
- T110：通过@1，检查项 3/3 通过
- T111：通过@1，检查项 3/3 通过
- T112：通过@1，检查项 2/2 通过
- T113：通过@1，检查项 2/2 通过
- T114：通过@1，检查项 3/3 通过
- T115：通过@1，检查项 2/2 通过
- T116：通过@1，检查项 2/2 通过
- T117：通过@1，检查项 2/2 通过
- T118：通过@1，检查项 3/3 通过
- T119：通过@1，检查项 3/3 通过
- T120：通过@1，检查项 3/3 通过
- T121：通过@1，检查项 3/3 通过
- T122：通过@1，检查项 3/3 通过
- T123：通过@1，检查项 3/3 通过
- T124：通过@1，检查项 3/3 通过
- T125：通过@1，检查项 3/3 通过
- T126：通过@1，检查项 3/3 通过
- T127：通过@1，检查项 3/3 通过
- T128：通过@1，检查项 3/3 通过
- T129：通过@1，检查项 3/3 通过
- T130：通过@1，检查项 3/3 通过
- T131：通过@1，检查项 3/3 通过
- T132：通过@1，检查项 3/3 通过
- T133：通过@1，检查项 3/3 通过
- T134：通过@1，检查项 3/3 通过
- T135：通过@1，检查项 3/3 通过
- T136：通过@1，检查项 3/3 通过
- T137：通过@1，检查项 3/3 通过
- T138：通过@1，检查项 3/3 通过

## 工作区

工作区摘要（排除锁、台账、追踪表、交接、证据、暂存与构建产物）：3BE410EE7A8716DEC604223AFF8106A71964AD45CB5BEC3E6400009EADCDFDB1，共 831 个文件。
Git 未提交变化 537 项（本次工作的文件均未提交）。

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
| app/THIRD-PARTY-LICENSES.json | 已提交且未修改 | 74020 | 0D472E7EC44D79DB684346D6BF4C3CEF67A4DBD8019DF2B50C8355C0718EC17C | — | 未登记变更目的 |
| app/THIRD-PARTY-NOTICES.md | 已提交且未修改 | 20108 | FCC0B9F056789783E4C5B004741BD233C620C7DD9BA5FADDFBF57F406A5877C3 | — | 未登记变更目的 |
| app/assets/fonts/FONT-MANIFEST.json | 已提交且未修改 | 593 | 51398A2FD36D34B3E8880721764FE7E0CC1C59DA51145A3A673F43DA70BF37D5 | — | 未登记变更目的 |
| app/assets/fonts/OFL-1.1-NOTICE.txt | 已提交且未修改 | 2796 | 6622B707460B5FADF48005A8B020DDD39F44451C30229590DF74498AE37391BA | — | 未登记变更目的 |
| app/assets/fonts/unifont.otf | 已提交且未修改 | 5105304 | 2498B80F9664FEF91E6988D7E082146A2082A7E7BB4A2DEB2FBF9A365AA2970C | — | 未登记变更目的 |
| app/contracts/api-contract.json | 已提交且未修改 | 520 | E8BAABCD6143AB05435FCD9F37A7B30B5EB8E8BC06C6C79344A8032A6BA02967 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/Cargo.toml | 已提交且未修改 | 858 | 3D0388DD85C761AD9B58064077326D22D3D83E437EF8CC43BD956ED9766E9C09 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/account_recovery.rs | 已提交且未修改 | 30291 | E5C9B9D27FAE776628E0F1BD11DCFD99CAB7BE8772762E867F6287B32316C79C | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/activity.rs | 已提交且未修改 | 15734 | 6F9E13DEA5EF7BE3417AF7CF96EDE9DDF8B137B6B56C3A9EDF2B5A711EF190C8 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/agent_identity.rs | 已提交且未修改 | 13045 | F677328D391E63B7E6BA99AA63F382782B9D11DFEAE69044A09E688E1271EBFC | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/ai_approvals.rs | ?? | 104398 | 32130131CE7B6DF72F29F3E9FBB066C38A658C02F24714F6210BBF56BAC41E4C | T120 | T120: single-use manual approval & preauth integration hooks |
| app/crates/nookrel-adapters/src/ai_autofill.rs | ?? | 85520 | 3D7EAD1326A22F977FE55FFB7C250A406A939E35D206B49CF700378471739EB3 | T132 | T132: fix agent write-permission check & JSON array grant parsing for autofill runs |
| app/crates/nookrel-adapters/src/ai_change_plans.rs | M | 107002 | 1C06C3B35F4643AB7D7E4139BAC16AB36B09930D27989CABF1DE9374FC9E566D | T119 | T119: pub(crate) helpers & repreview supersede of pending approvals |
| app/crates/nookrel-adapters/src/ai_context.rs | 已提交且未修改 | 44038 | 614742949D2D57EF9E7F70E565686BCB15228D33892D7DDD493CF329976DA679 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/ai_documents.rs | ?? | 93880 | 17140808E8F4B78C85C6F2E50E1F45E3CF9336AD64901EE4ADEB9DB680FAA918 | T123 | T123: AiDocumentService (selection edit, full-doc/report gen, data check, session-to-doc publish preview, source freshness & refresh) |
| app/crates/nookrel-adapters/src/ai_embeddings.rs | 已提交且未修改 | 61470 | E1233645E944A467E9996FAB1F3A492581E5AB4271B265AB5BB8C0C4269DCC8D | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/ai_execution.rs | ?? | 166033 | 3C946D16ECD6CE20A41166B64AAD29B4AB89E885384418E94C991A4A33764AC8 | T123 | T123: execute doc_document/patch_blocks, create_report & refresh_report preserving untouched blocks/refs/images |
| app/crates/nookrel-adapters/src/ai_file_analysis.rs | 已提交且未修改 | 81870 | 918EA09DBB1C27DF45EFCCF6438D541E6A6772886878E017052FC36762CC51BC | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/ai_insights.rs | ?? | 230814 | D311F789EBDE7D5AFC4B4A232DDCDF4BC7915C83E5C0E3B679D111D95A93F38B | T128 | T128: AiInsightsService (home summary, progress weekly report & risk analysis, 6-resource full-workspace planner) |
| app/crates/nookrel-adapters/src/ai_models.rs | 已提交且未修改 | 70737 | 77838413124F41AD93F6615A3D36C282E6A77A3F945C0D635588143B35637BBF | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/ai_policy.rs | ?? | 94152 | 4ECE40B46E7A1503B9182416140BA5BB01684FC17D6C0C5522A3833522D4CC8C | T120 | T120: AiPolicyService 4-level adjudication engine, project-admin low-risk pre-auths, split-request cumulative caps |
| app/crates/nookrel-adapters/src/ai_project_planning.rs | ?? | 77042 | 189887319D36A151E6B67D0E7E8A67D237C7C028AF8BB0399329B51A3CA73C74 | T122 | T122: AiProjectPlanningService (project plan preview/commit, idempotent retry, doc/session to tasks) |
| app/crates/nookrel-adapters/src/ai_providers.rs | 已提交且未修改 | 41315 | D6B93176E11B42C2C5B8BDA4D18C626082594F7C0B7E539726D262F9A52C3FE5 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/ai_runtime.rs | 已提交且未修改 | 72853 | 3DD8843C72FB4C69C1A9558E1EAF724029C8E77278B8366BF2E5C9EB5438CF13 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/ai_sessions.rs | 已提交且未修改 | 99174 | 9D5B0EF9225AB3B2415E6B3AFE089B7A7A87212806E9EE56494C3521C4AA0F87 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/ai_table_blueprints.rs | ?? | 115166 | C3D458DDC0D775695DF82C9C088D228C0F76E24619666E44F36B1148BC348494 | T124 | T124: AiTableBlueprintService (blueprint preview/commit, cycle check, idempotent replay, isolated sample records) |
| app/crates/nookrel-adapters/src/ai_table_ops.rs | ?? | 67251 | D654162E7C3235109BBB5615A12C7F0F9CBBBB067F02564E2BA499B9D6A5ACC6 | T125 | T125: AiTableOpsService (deterministic query/agg, frozen batch preview/commit, manual protection, retry-failed, errors.csv) |
| app/crates/nookrel-adapters/src/ai_tools.rs | 已提交且未修改 | 163875 | 322BB5CB4C17DC069253779813CBDD5568F402F369EBE3AC7E77511516A2F609 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/ai_workbooks.rs | ?? | 71497 | B0AD3307CA37F931464B9F137B5FE5E62DDFC6B6A9792C7F7B41CD676FD958F2 | T127 | T127: AiWorkbookService (preview/repreview/commit workbook ops, range isolation, recalc, headless XLSX/PDF export & readback) |
| app/crates/nookrel-adapters/src/auth.rs | 已提交且未修改 | 16839 | C517A5025B924BD37F46A6CA3CCAAA87C7EC8ED7B29384BB365420EFDD7FB025 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/authz.rs | 已提交且未修改 | 19219 | 8ABFA821911FED3912134488DAE33C497FD233930145086DC39C56D1C12A7764 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/bootstrap.rs | 已提交且未修改 | 9729 | F9E146FD4779B2773B69D33B64CEB80BB05B606205CD7E8DC956013B87209F04 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/comments.rs | 已提交且未修改 | 29520 | A4F8DD53AA56ABA1CCF00FDF2ED71015676C7A64B2FF7609556903A87C142D2E | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/config.rs | 已提交且未修改 | 21517 | 1EEA149028144617D472B6374E058DACF7751EA64DB76F7021602383F9F87922 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/credentials.rs | 已提交且未修改 | 23349 | BB47231D45A697E1E782329312F462FBA0285AA4B00F04E4F67D89AC6D999A74 | T129 | T129: differentiate REST vs MCP channel mismatch vs revoked/expired/invalid tokens |
| app/crates/nookrel-adapters/src/data_exchange.rs | 已提交且未修改 | 145155 | 2F548C8436F1527AABEEEA18DB15A5B22BA5DA04984017922E73DDDB276EE443 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/db.rs | M | 149400 | D2EEA4E528D0A5F3E6C1CF8EC0E7327B6AFBF844B258668655222FDD613A5CFA | T136 | T136: Migration V057 057_mcp_oauth21 (oauth_clients, oauth_auth_codes, oauth_delegations, oauth_tokens) |
| app/crates/nookrel-adapters/src/doc_exchange.rs | 已提交且未修改 | 37279 | 2EC4CE1F4FF3EAAEDFFC0305BCFB318693DB0ED3E08B3341957A2AA4390B3B3E | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/doc_org.rs | 已提交且未修改 | 41679 | C64D9E72C9DFC01B729027537114DEE550443A5FE9172DD8FC2157F165DBB294 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/doc_pdf.rs | 已提交且未修改 | 19174 | 91F2E6F5E58BF1466F77A75AD717E1D5BCE7FF1147F827C4915185019CBA0F30 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/doc_table_refs.rs | 已提交且未修改 | 97430 | A0BE30BADC675F5D3C8361443905EAA267CE90A9C46AAC635A72DE9FA534DE7E | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/documents.rs | 已提交且未修改 | 60033 | 1723CA7385565E629D20C1EBB30CF33932F9A95EB22D4F32B6B0437E86E6A860 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/edit_lock.rs | 已提交且未修改 | 13942 | 44D8B077DC085E2FF6E908B3157C91FEC0AD6CB62C005982386E6CE48D3472B3 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/external_ops.rs | ?? | 220160 | D32BDE1E4155F04A7BBFAEF7F55320518C6BD2B0F879B2721156668319142DD1 | T134 | T134: wire external_ops_files_exec helpers |
| app/crates/nookrel-adapters/src/external_ops_files_exec.rs | ?? | 111779 | 90D8ED6CB7ED1849A9A95171928F439FC2B6A6C34C508A771307E36408B16873 | T138 | T138: enforce live revocation on both oauth_tokens & agent_tokens during file downloads |
| app/crates/nookrel-adapters/src/external_ops_tables.rs | ?? | 154212 | 59F361D39ED5AE7E3C08AC69111E1D52313DBFDB3C968604959FF53AC9F7E017 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/external_ops_workbooks.rs | ?? | 94013 | F0509455A122B781CDB1BD3552E4D47BDCF2A105520E4C0FBBC5CFDF9272B8C3 | T133 | T133: channel-agnostic headless workbook ops on ExternalOpsService |
| app/crates/nookrel-adapters/src/file_center.rs | 已提交且未修改 | 28024 | 92186161DC9149A2DD14528EB064D9C73959FFA9FD4BBB41C13A9C0B919DB1A9 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/file_preview.rs | 已提交且未修改 | 12839 | 069F549E69847D8E92CCE78A89FCB1AC448C3D14C1564D7AA6E9F40B1FEF4263 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/file_security.rs | 已提交且未修改 | 20728 | 7B31D631BB0834E48A5AEBFE92105549A6EFE4E62AAB07F89F77E0432AEB05FF | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/file_store.rs | 已提交且未修改 | 32651 | 07FD29B98EFA4690B947046EC6AB19E5FF0EB84FF55D45BFC4CB2FBF72BE67E0 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/file_uploads.rs | 已提交且未修改 | 30051 | 0F0BE65AF12A841D67F43FF8C9A90C46E4294343A8B6C6CF13232E201175141D | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/governance.rs | 已提交且未修改 | 21170 | 851D3700678BE6A2B4C65EBBE82A1F864CB42A55B3CDCFEC51891A053EF87E86 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/idempotency.rs | 已提交且未修改 | 5024 | 7EE4BAD8F1947837810C3CC1107263867D60895DAD3C2EF10404CD4C0885D824 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/identity.rs | 已提交且未修改 | 15764 | 17ED654E3DD1296ECF3B1C2E523FEFB9386D48C5A43AD472942CA49C089BF8C0 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/import_infer.rs | 已提交且未修改 | 48461 | DABE2C9887D979ECC60D15996D50F9E21E0DD6BC6D4A3230065DEC98625AEA96 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/import_plan.rs | 已提交且未修改 | 26330 | 93CA1C47778DD78E11525120D69AAD66E6EE53DB9424F299C7E7DF77730357FD | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/import_publish.rs | 已提交且未修改 | 5088 | 375067A091D9CA30B840D650F7D69ACDEFC48B7BB418A5DE058CA3B25B0F4C3D | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/lib.rs | M | 4335 | DA9C266614265BF54C4748CC89C21AB6C54F4F248F72EE657A940EB2C261CD71 | T138 | T138: export mcp_tools_data_exec module |
| app/crates/nookrel-adapters/src/limits.rs | 已提交且未修改 | 19591 | 1FFFA0D4FF7641A86EAAA4AD3D6E20DC22B07320BBC3B5FF0B4953C89E845124 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/mcp_server.rs | ?? | 63013 | D1495D19A23CF5A71C46D3DA9C9498B8DC22F283074E228DCA0772C17AA0BE65 | T138 | T138: wire DATA_EXEC_MCP_TOOLS into McpServerService and raise default page limit to 100 |
| app/crates/nookrel-adapters/src/mcp_tools_collab.rs | ?? | 51169 | 71A94B1EFB36978E5FA6019E0AA64372298ECAAD27A49E9DC00BC7000F4A0BC8 | T137 | T137: 20 MCP collaboration tools (projects, search, tasks, comments, docs) delegating 1:1 to ExternalOpsService |
| app/crates/nookrel-adapters/src/mcp_tools_data_exec.rs | ?? | 118282 | A017FA876CABE2D2EFF4CFEEF7F763EA81DD9BAAD0D8E10726BE70EF2DB80F99 | T138 | T138: 45 MCP tools (tables, workbooks, files, execution/recovery) delegating 1:1 to ExternalOpsService |
| app/crates/nookrel-adapters/src/mine.rs | M | 29578 | 6E11E579065C489BA7D950E5411D5248340383A7B7C57549962AACC45854FEAC | T119 | T119: MinePendingApprovalItem & pending_approvals live-permission workbench query |
| app/crates/nookrel-adapters/src/notifications.rs | M | 29571 | E369C7D2555007B0C71350FF085B2EF9224A75779411E3E0D6ED5A9AC36C8186 | T119 | T119: notify_allow_self for solo-admin AI pending-approval notifications |
| app/crates/nookrel-adapters/src/oauth_service.rs | ?? | 94740 | 2402A2DB4F2FBBEC6100D4F2493946308F4A459077B8B9EEB5B3020840CD75A3 | T136 | T136: OAuthService (registration, consent, PKCE S256, rotating refresh & reuse family revocation, revoke, live delegator ceiling) |
| app/crates/nookrel-adapters/src/observability.rs | M | 9235 | A198C96E86095A474385F0BDEF49242A9457525EE27772535F1358964298E458 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/offboarding.rs | M | 42290 | 8DE4F64421ED34D5EB5474F2E0ED16303326EA2F4DAD901E445C4949E101749D | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/onboarding.rs | 已提交且未修改 | 18100 | 9DCA1106FFD2677D7A20B471CAB083300539909BDC4DD2A4BB85A1DE40213C9B | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/outbound.rs | 已提交且未修改 | 6278 | 9316A01488C78971B94694EFF5C4D532DECEBAB5BF3D773F2E720C6D8919B76B | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/progress.rs | 已提交且未修改 | 28794 | F5F6B7E353EA19E26720277CDA588294C078EE03B95E3A840728D93482712C09 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/project_templates.rs | 已提交且未修改 | 103450 | 728A085D68E1DF2F4A9E3C5329A0DB183FC72C50A367F096908EF4EAE9A267F1 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/projects.rs | 已提交且未修改 | 53983 | B3AE224F0F0C213BC0DB8F597535898BF5F4CAECBB18B740655FA9FC82D22F78 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/queue.rs | 已提交且未修改 | 29828 | E0CD9C15DF37E4E5DDE93201E45E399E9ACCDF977549E164B054C7140B8A7B51 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/recycle_bin.rs | 已提交且未修改 | 15452 | 846E34F6647A9BC9D507A823C8CF695FF788E37CA0DB5CB4807F93830E311D07 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/revocation_guard.rs | 已提交且未修改 | 10437 | 6428A87096A0EAC6A23F241143CE3BE8EA8CFD7641135EDCD7967F0B692EDE05 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/scope_guard.rs | 已提交且未修改 | 7707 | 5E06FBD4EF281CA15EE56D5F472511D3E6548F3014E40B663F4BFDA05EAA7B4B | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/search_index.rs | 已提交且未修改 | 66418 | A39935C271DCFC66D90A1F70E59D9BE3028D583DF2939F2578AA7828AEDEA4B9 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/session.rs | M | 41605 | 7B2915BBDEE65F2C41F086792E034B34AF367952FDE6D781508AEE85AA2B9A44 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/table_export.rs | 已提交且未修改 | 10210 | A19EB276E4EAAADE7DB014EE7907C4306171405EFA8F2163B336F99BBDA37B1C | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/table_fields.rs | 已提交且未修改 | 139675 | 4B3169CBCEFBD91A32D19268FE6AB9D16A611C57556F70871CA7D51FE8CE3223 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/table_formula.rs | 已提交且未修改 | 269188 | CB32875770972F67DFD959EE0A541A38EA3F8B8F754B71EBA8AAF1B52D8B85F9 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/table_relations.rs | 已提交且未修改 | 131887 | 7C7BE58D916DCBF89F3E8770B8EC624C2204E5613899DCB196CBD88D283B74BC | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/table_views.rs | 已提交且未修改 | 261975 | 30C482B005D960E9EC5521CCCBC9CB336F9C6B95B0C13870E290E3140A452DCB | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/tables.rs | M | 167825 | CB5EC6994A4F6DFAC1059349D3721464F967123C4B1B55C9E35187433480D3AF | T126 | T126: add ai_fill to ALLOWED_FIELD_TYPES |
| app/crates/nookrel-adapters/src/tasks.rs | 已提交且未修改 | 127587 | 905A57B58E02F4037870F68F8E8E731139A140933B5780304149128BA41A8CEB | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/tower_migration.rs | 已提交且未修改 | 141026 | D5DAE6C013DED1DBF9AAFEA065D4E2B40076535368875121ADEE3F1049E1E666 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/versioning.rs | 已提交且未修改 | 18225 | 3230E333FA88FA085C3ED3E034077B836BFF2717DD60F767CA6BD7ED151183DA | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/workbook_csv.rs | 已提交且未修改 | 22517 | 48DEAA8C3D2C26859F227D6D1901C07D4AA5ECA38DEB95CE006D4CF6F68A92B0 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/workbook_jobs.rs | 已提交且未修改 | 25523 | 3BC9D9FCC96597AE86922BD13425A00D31490223ED4CF4B631F2B59347E69B35 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/workbook_ops.rs | 已提交且未修改 | 49767 | 83FC8C26D2FD1C9A3561763B7B971854510D546E484561BB167C66789DA05D29 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/workbook_print.rs | 已提交且未修改 | 28962 | D648288177FA11EBB30CBCAB1F3E9FBA532A00B0D1BEDD774456F6FB49AA973C | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/workbook_xlsx_inspect.rs | 已提交且未修改 | 41159 | 2FE1048CA54ABE28427023F31718465DAC7BB958BE70285B12D0A38C16AD8717 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/workbook_xlsx_io.rs | 已提交且未修改 | 51043 | ACE75F5441B7A7245517E3038AE6D6B17DA69C7715D41160F91532831E4EDD37 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/workbooks.rs | 已提交且未修改 | 141179 | E9689D085B25A2FF141227370D04FD9D198AFE6E8ABA6EA09444F6568D1922F2 | — | 未登记变更目的 |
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
| app/crates/nookrel-adapters/tests/t049_immutable_file_store.rs | 已提交且未修改 | 8833 | E2D7C806554D11F27456988D220CCDD2430A2F00FE71E2B6FC17FDE174BD3A74 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/tests/t050_file_security.rs | 已提交且未修改 | 6453 | EC6C6194CA4EF58CCAA8A3A903F1A31878400D7E0F32F6948B9445EC37FFD0EB | — | 未登记变更目的 |
| app/crates/nookrel-adapters/tests/t119_ai_approvals_adapter.rs | ?? | 24980 | F16552616CDC65003EF426C4E36B02F99DD579A907AEEE819814F91CCC8E08AF | T119 | T119: adapter-layer approval engine unit/integration tests |
| app/crates/nookrel-adapters/tests/t120_ai_policy_adapter.rs | ?? | 21149 | 517DBFAE7D65A71C32E41B4CF17B1B041A87E3DCD50FC764C432D117933A2F63 | T120 | T120: adapter-layer policy adjudication & pre-auth unit/integration tests |
| app/crates/nookrel-adapters/tests/t121_ai_execution_adapter.rs | ?? | 24899 | BEF41C0D24637CD847A781EAAEC08E4D007704D9CAE4532316AFC6682CC2E08C | T121 | T121: adapter-layer execution runtime unit/integration tests |
| app/crates/nookrel-adapters/tests/t122_ai_project_planning_adapter.rs | ?? | 15652 | 3FBAADD3A3B421C440CEB94421CCA6637E2A545F7F83AB9C69AEDEDBD7E1F270 | T122 | T122: adapter-layer AI project planning & doc/session-to-tasks tests |
| app/crates/nookrel-adapters/tests/t123_ai_documents_adapter.rs | ?? | 27444 | 841D9A5255059B8BC66C07D598B74EEBA10278B6E8A546006F6F5DC734429EA6 | T123 | T123: adapter-layer AI document editing & report freshness tests |
| app/crates/nookrel-adapters/tests/t124_ai_table_blueprints_adapter.rs | ?? | 20095 | 9B0B0AE396DB374E1BF0D1F89FB1163E05D26F4F713F47BB8153111F8EEF9E2B | T124 | T124: adapter-layer AI table blueprint & sample record isolation tests |
| app/crates/nookrel-adapters/tests/t125_ai_table_ops_adapter.rs | ?? | 19138 | 0378CD4511E0A54B7DD63DD861AB2D5B27B1DB8F2CC74E6C7409A9A24FF8C94E | T125 | T125: adapter-layer AI query, batch update & manual-value protection tests |
| app/crates/nookrel-adapters/tests/t126_ai_autofill_adapter.rs | ?? | 15373 | 9F3FE8BD6D1869F1ADAD07D75B38E353FF62E46D3A75B522A8C2E9D3D082D4FC | T126 | T126: adapter-layer AI autofill unit/integration tests |
| app/crates/nookrel-adapters/tests/t127_ai_workbooks_adapter.rs | ?? | 16568 | 06622BCA8911C1812559069387B9E271B0566D65E334F2BE5ACC20359FCB2BC3 | T127 | T127: adapter-layer AI workbook ops & export readback tests |
| app/crates/nookrel-adapters/tests/t128_ai_insights_adapter.rs | ?? | 35461 | D81ABF7DBF2FD35F0A8CB1D2E4CD2B7F3B99010E2889BCCA11F53702333994F5 | T128 | T128: adapter-layer AI insights & full-workspace planner tests |
| app/crates/nookrel-adapters/tests/t129_external_rest_adapter.rs | ?? | 16411 | 4F4771227A8346AB9766A97373F1ADB12ED31878C044ED4B26AB1BD0533C73CC | T129 | T129: adapter-layer external REST auth, locale, cursor, rate-limit & idempotency tests |
| app/crates/nookrel-adapters/tests/t130_external_projects_adapter.rs | ?? | 22500 | E18EC6BD4D25DAACF4DA3B95F5FF3B5070C1ABB3431FEEE8B55A1139CF3C57B1 | T130 | T130: adapter-layer external projects/search/progress/activity & 3-case creation tests |
| app/crates/nookrel-adapters/tests/t131_external_tasks_docs_adapter.rs | ?? | 22592 | 75895DF048B1AF28EC71F423F8F6E73A644A04E2874C4FC0C8258A710A362DE4 | T131 | T131: adapter-layer external tasks/comments/docs tests |
| app/crates/nookrel-adapters/tests/t132_external_tables_adapter.rs | ?? | 42547 | 7F90235EEC09325DA160A6E16CA94CBDEAABB91519C87623EA1D8F12399BF332 | T132 | T132: adapter-layer external table schema/record/sensitive-redaction/autofill/export tests |
| app/crates/nookrel-adapters/tests/t133_external_workbooks_adapter.rs | ?? | 28432 | EA63F9200298F62F0BA8719673893D51D7DB3FAC9AA6CC8F145F621B14A75EC5 | T133 | T133: adapter-layer headless workbook ops tests |
| app/crates/nookrel-adapters/tests/t134_external_files_exec_adapter.rs | ?? | 32882 | 9779B629B9BD7D1C0654B300F17BDE00E0F0F0D7BC5D4764415CE4410B1C4955 | T134 | T134: adapter-layer external files & execution/recovery tests |
| app/crates/nookrel-adapters/tests/t135_mcp_core_adapter.rs | ?? | 15713 | 43206DBA5532B6B68092986655E0FD6B3B28B0F5E89CD832B00E6F7078C584E5 | T137 | T137: scale pagination upper bound with T137/T138 tool catalog growth |
| app/crates/nookrel-adapters/tests/t136_oauth_adapter.rs | ?? | 30777 | 83A2E7AB296673BCDB8EBDC06BE989BE2F537149C298910A518246788EA1950C | T136 | T136: adapter-layer OAuth 2.1 PKCE, audience, rotation, reuse & delegator downgrade tests |
| app/crates/nookrel-adapters/tests/t137_mcp_rest_parity_adapter.rs | ?? | 42799 | C90FE19C66E342C32E75EDF67DF2DFE5A0352077EEB78E94E8668100F9F35947 | T137 | T137: adapter-layer 20-tool REST vs MCP parity tests |
| app/crates/nookrel-adapters/tests/t138_mcp_rest_parity_adapter.rs | ?? | 67678 | 88E8FA9515E9F61231CC3674DA29F8657259B9A1F6774E298A9FC2B72C881107 | T138 | T138: adapter-layer 45-tool REST vs MCP parity tests |
| app/crates/nookrel-contracts/Cargo.toml | 已提交且未修改 | 350 | 1BC9B89A43430BE642AEC9ADBB34560B467F2B6936048D58EC20F66F4BE874C6 | — | 未登记变更目的 |
| app/crates/nookrel-contracts/src/api.rs | 已提交且未修改 | 5034 | 1126DE4D73F4FFF370FD617991CFD9C4EFCDF5CA46C9150F8A2144EFBD0FC2BE | — | 未登记变更目的 |
| app/crates/nookrel-contracts/src/lib.rs | 已提交且未修改 | 5403 | D890EF8CCAD220C8AA8335128E5954B104BD84CFF695D86A253718C26113A6F5 | — | 未登记变更目的 |
| app/crates/nookrel-domain/Cargo.toml | 已提交且未修改 | 487 | E6A65790A7C01ECF638E5C82DAC3B661534C5EFD1203C64FC2E9EA3D734CFAF8 | — | 未登记变更目的 |
| app/crates/nookrel-domain/src/lib.rs | 已提交且未修改 | 2201 | D3CCDEC04EE191C85F533C426EDDDC4A81CE642E8C5AD6D30ECA5B9B996EB12C | — | 未登记变更目的 |
| app/crates/nookrel-domain/src/workbook_calc.rs | 已提交且未修改 | 201408 | 7AFCD3479DBDAEED82C42B2FFE79BD0484F8A02A470873A25E1B35450FAD88B9 | — | 未登记变更目的 |
| app/crates/nookrel-server/Cargo.toml | 已提交且未修改 | 463 | 02284D138A859860604AE11B337CE00BD7EA29EC4AB7920936AAB32503AFB62F | — | 未登记变更目的 |
| app/crates/nookrel-server/src/main.rs | M | 9844 | 72C264573FE25F50EBF07F2E295659D5BE342801986C486967B6F10EC4947797 | — | 未登记变更目的 |
| app/crates/nookrel-web/Cargo.toml | M | 722 | DEF7F6A9C99CAC2CDF42C9F5AF911238CD7652B1A389999A2643924AACFB7B9E | T135 | T135: add locked workspace rmcp =3.13.0 dependency |
| app/crates/nookrel-web/embedded/assets/ActivityView-GXZnyJI4.js | ?? | 6465 | FDE09658D6E4EF846F178BC60D6A5E5274479F70B1CCBCA6F810344A4461101E | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/ActivityView-GXZnyJI4.js.br | ?? | 2207 | 3E5894E3815F3275F911FA51543DBF7C054EB79B09B81581E14FD0E0ECCF17F1 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/ActivityView-GXZnyJI4.js.gz | ?? | 2409 | 53882E9E46C7760F8FC1F5245F21DF8504D0FA47F92B95C8DAE113E5B3AB9347 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AiAutofillPanel-8Gv7lWRO.js | ?? | 19729 | 9C558F6E1FC1B8286FD213D6065FCC4AECD894E21883783A452E8F7C6A2A7FC9 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AiAutofillPanel-8Gv7lWRO.js.br | ?? | 5509 | E89BBE876599EE883FDE1ABDE27E7E6FB00448F1DCB7E5C677C3D4364922A779 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AiAutofillPanel-8Gv7lWRO.js.gz | ?? | 5947 | 32DB6DFFD07E28E53A59D23FAA4B19AA8BA12BD14B71DF262884343F6B7D07EA | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AiAutofillPanel-D4KSfJE1.css | ?? | 2439 | 66CE08E5344E64B1432EC0A94BF9E53853956C1A455F6C3499751429C92C1282 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AiAutofillPanel-D4KSfJE1.css.br | ?? | 669 | 0F98CE19F64EEB9640BF73A60CFA818B967A3724AF43A1749008E19C44EFE3AF | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AiAutofillPanel-D4KSfJE1.css.gz | ?? | 745 | BB38E308D4D2545B65651BFAE93A33B7B02370FCF06C8BE1E29E82BE6C73228C | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AiChangePlanDrawer-CmfA1Y6o.css | ?? | 6911 | 8D56F961A1EB3C22DCBC711D215F6FA31A004A14FBBFEB5A0E6991CDDA244BC8 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AiChangePlanDrawer-CmfA1Y6o.css.br | ?? | 1338 | 8E1A5BFCA1073F0DBD9701D424B8A699C775E5E5185F1B264DBC2DF93F7F0E31 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AiChangePlanDrawer-CmfA1Y6o.css.gz | ?? | 1455 | 09A7E285C425A8725FCDCDF115E34E09EE0A14B4B4154A824FAA975C844A7DE9 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AiChangePlanDrawer-DY9UNGrz.js | ?? | 37052 | 340EA0CB61491F8C85A89BFFEC9A11FC3375E93F3FD75D31EBC9B70C980B2C2E | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AiChangePlanDrawer-DY9UNGrz.js.br | ?? | 9223 | 6A567C320EA77B537F10437DF4CAFFDC8B8FEAF1C1E55B41D874559E575F7F4C | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AiChangePlanDrawer-DY9UNGrz.js.gz | ?? | 9960 | 808845D2FBA69E89617ADB3859B1956F4AD8AE1CC73F98449EDC73CFAE3D7C29 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AiDocToolsPanel-De9ZyMAy.css | ?? | 1222 | D671E018BC2FE1336926671E93ACC22A137DD57D36AC4EF52CD03BF3A0B8C40E | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AiDocToolsPanel-De9ZyMAy.css.br | ?? | 387 | 2788383C53ABCECBFBC0816F95B91EE2236C8BEEE8D849295315537FF51D17BF | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AiDocToolsPanel-De9ZyMAy.css.gz | ?? | 438 | 8572590718F3B583372CEB13C8D5D8A0D98FB15FAAA5475E4BA640ABE05D5EB8 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AiDocToolsPanel-Dn-WqgaK.js | ?? | 8929 | 7F09B7823C60793B788BB9BC2F84709B4C65BD9D5C24402325DCE785B004C7FA | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AiDocToolsPanel-Dn-WqgaK.js.br | ?? | 2914 | CB1D4ED800ED8E2EA835F8A98CCF0F549576D7B3CE59E01C655D7AEE83E7E6E9 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AiDocToolsPanel-Dn-WqgaK.js.gz | ?? | 3187 | 1D05DAF2668A04077AD34F7088E61381C13B880F5F66C676A5A6CA972FB2BA5C | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AiHomeSummaryCard-Bn-QrZIs.js | ?? | 8140 | C54942BA7D8F5802C143040B66D9C364099FDB0010AEFF556F0A216AF0301AA9 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AiHomeSummaryCard-Bn-QrZIs.js.br | ?? | 2129 | 028B691840C6B7977D8D9EFA417EE2C63FECA02FADC6C3A4035CA8548E1754BC | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AiHomeSummaryCard-Bn-QrZIs.js.gz | ?? | 2335 | 585F8F3704E8FB0243045483196EDB8E3615706DB3EB2F3EFECD417A7D2AE51D | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AiHomeSummaryCard-DEIdrJkU.css | ?? | 1261 | 1F83180956942A666C1E4881BC7AB03B507D260576A878735BF8131C35E9A6D5 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AiHomeSummaryCard-DEIdrJkU.css.br | ?? | 405 | FDD79373B810DBB690F2C267EA96F1A532FB6C326C8287F7893A3BED15474334 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AiHomeSummaryCard-DEIdrJkU.css.gz | ?? | 470 | 1BFEAD1B3AFF6C8BE661F38402864B4AFC5B5422AE68B2033ECA2605C6AA59AE | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AiModelsPanel-Bb5_mZCH.js | ?? | 20364 | 58FBA62BDF7F2CF19529A19627649672AA3F468334746770CFC8AF1301DF050A | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AiModelsPanel-Bb5_mZCH.js.br | ?? | 5332 | BBEB80B99DBC09ED2200BC906B9550A0A5E54A49AD42F056AB9C1CF12FDF73AB | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AiModelsPanel-Bb5_mZCH.js.gz | ?? | 5920 | 92EA63AA62FF524ED4BEE75D6065B9937D597395037B80B0BD7BE1412ECC05A5 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AiPreAuthPolicyPanel-C3KDwgwv.js | ?? | 20469 | 3DDF45A66E9FC9EBA0AE6C7CA4730993F73A4D5858CC3B333E5B33689751ED4C | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AiPreAuthPolicyPanel-C3KDwgwv.js.br | ?? | 5042 | A0D3F7BADF677C78C5FB0729D9EF552EF937ABAE8BC6445D3AD80955EA9E22AD | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AiPreAuthPolicyPanel-C3KDwgwv.js.gz | ?? | 5673 | A93C304BE2F30DD91A2F91D1D76DCE9C285135C55635764FB4DBDEE6594F4D56 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AiPreAuthPolicyPanel-CXUCa-db.css | ?? | 2730 | EF3835B2DD8460959C7F53E8D76E831F55AD99A6AEEE5490DC763BDAA38F12E1 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AiPreAuthPolicyPanel-CXUCa-db.css.br | ?? | 739 | D54007A6F2D3C8401AB3334F0948BA70013047CEB9143FAFAC5297ACBE44731F | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AiPreAuthPolicyPanel-CXUCa-db.css.gz | ?? | 822 | 2376C598B5FAB62B1352A1FD1041BDB7A1FCAA6C7208AB6E7BE04D7E7D33BFE8 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AiProgressInsightsPanel-BTD1uQAy.js | ?? | 9819 | 66D806FCA7EF3349223DAC44AC045C8E9628092903602535DE9DFC494CCBC794 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AiProgressInsightsPanel-BTD1uQAy.js.br | ?? | 2718 | A436C4E26953C20D756307557266DD52521C9E3890506514D657B63CE05E65F5 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AiProgressInsightsPanel-BTD1uQAy.js.gz | ?? | 2966 | F84D907BB6B14AB4A4372EE6B2A943C52CAAA5EBE153D3785B0A2FD275A1578F | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AiProgressInsightsPanel-Cz1X9Axp.css | ?? | 2151 | AC67837AE34756766EB0C1D9697454B19D1063E946321D7A8FB522294442204F | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AiProgressInsightsPanel-Cz1X9Axp.css.br | ?? | 593 | 3016CA74DE883E5DCC3B2F659C2750D884A93EB228A368E5D50108EA692CC355 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AiProgressInsightsPanel-Cz1X9Axp.css.gz | ?? | 665 | 7F9E918BAA55AD11E787C7ECE8F8A94A8B66D9877027DCB8A6333177B861BBFE | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AiProjectPlannerModal-BMjcve_G.css | ?? | 1915 | 94FFEC5768305CE96417BD23A67599BD93BD742CABFCDF5DF3D931BB0BB56A57 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AiProjectPlannerModal-BMjcve_G.css.br | ?? | 531 | E2E39C9E4D73E7B3CE5103B54F196629B378EE044422DFA31AFE9DBB26FE073D | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AiProjectPlannerModal-BMjcve_G.css.gz | ?? | 616 | 137E1DE74BBDF0C256A35639AD3077EC3BDF9A9A89803A1CE3A75DB44340A794 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AiProjectPlannerModal-DGhFR5o0.js | ?? | 18865 | A8252395BC3AB76454DD2B25F1B6C63CB2CC519D8D51098AFB32E936E39858C9 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AiProjectPlannerModal-DGhFR5o0.js.br | ?? | 4505 | 090199CFF1310AE407F4F75B387F2159D5EDB88CBC4274A1D260EAD5CB73BCCD | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AiProjectPlannerModal-DGhFR5o0.js.gz | ?? | 4958 | 36DDB6B945A7CA2CB66849375EB7789B39525867ADE515FA08A734AFB2879376 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AiRunStatusDrawer-CiNOCZOz.js | ?? | 15532 | CAF53038EBED30F6E7DB2BB0086FBE8C9D0A80C10C997CBA9392944119E54BBF | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AiRunStatusDrawer-CiNOCZOz.js.br | ?? | 4078 | E67E5E4BDC9263B9F4C4659BF1B2509FED14A1E6D1859F945BC26642E273D498 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AiRunStatusDrawer-CiNOCZOz.js.gz | ?? | 4450 | 0E9B2EB09DE934F01C3456EF57336E84A2080D03CF547A811EEFC5AE3D1240B1 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AiRunStatusDrawer-OY5lrO7q.css | ?? | 4068 | 35266174880F8157854F01E90FDCE96DE73270147B9EBC685874652CC35D40DB | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AiRunStatusDrawer-OY5lrO7q.css.br | ?? | 939 | C4EA7F572D5831F6DF0E7075B89FF496036C8CF310BD9304ADC109A332C7700F | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AiRunStatusDrawer-OY5lrO7q.css.gz | ?? | 1034 | 3A7795C0B3794C087D05EFF1453F0494FA8924B24D4E305CDEDC778D55A1CD80 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AiSidebar-Ce4Zq7Gs.js | ?? | 18256 | 74CAEE0D2D346E7DBC18E91675C0A2E38064AC01EE534663F6A8441E316C39FA | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AiSidebar-Ce4Zq7Gs.js.br | ?? | 4981 | 8B273BF3730C8903645873A20DD5C75579655671F6BCCD661100F0E24F91F4B0 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AiSidebar-Ce4Zq7Gs.js.gz | ?? | 5356 | 56A5624A8884801C96943573FDADBBCFB2BBD777BF5527DCE06EC7C197773349 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AiSidebar-pxyCeqyF.css | 已提交且未修改 | 2116 | F331A481465A81971F6FE3AE36270DDFC76AA809C31D58ACC4CE2544CBD9DFD5 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AiSidebar-pxyCeqyF.css.br | 已提交且未修改 | 621 | 207826A3BB3E7E15F12EF491346CC392C4B6292E28B9C99A1DB790404F3A32F2 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AiSidebar-pxyCeqyF.css.gz | 已提交且未修改 | 695 | CACFD4964C2D44259A3BE503ADBDC4041BE576EAB634EC54D4D3DC20DCD17FD4 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AiTableBlueprintModal-B7Rc4b3W.js | ?? | 7724 | 10B9674DC387ECAE28E46BF69CB5DCA0E7D8866C7572679C7E0B6CFB0B83132A | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AiTableBlueprintModal-B7Rc4b3W.js.br | ?? | 2650 | 2C8AECA08F4627B8618B1FA012DE6B2397F0A18305ABF89CDEE0D2A909597A4B | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AiTableBlueprintModal-B7Rc4b3W.js.gz | ?? | 2893 | 7F1A07C688EEE4BB6B9549496A21C332C7B2C17D16A82570FC3C28BEF60307FC | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AiTableBlueprintModal-CMVf4l3W.css | ?? | 1408 | 5A89FD055188657A5FB8373C7F72BC05288AF38B33FB0EF92C9080800D0DFBE2 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AiTableBlueprintModal-CMVf4l3W.css.br | ?? | 395 | C7B154E51EB978A63A3B3EA4F630B0568E12C9E81EACCBFC21DE7686E9402CA8 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AiTableBlueprintModal-CMVf4l3W.css.gz | ?? | 461 | 2CD53A23648E264CC68AA9A8919CCFD9C1E490704790DCAEA51A3A85A42F56EF | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AiTableOpsPanel-CzXXvz53.css | ?? | 3191 | 8E418D3FF9D2B50EBCE8DD74762F04926BA57858FB6CC9DD5950E405A2B2CBF4 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AiTableOpsPanel-CzXXvz53.css.br | ?? | 803 | 30C3A824CC7D719247BE4387503D778927D04481ADC2CB8F708BD10CDB36EADB | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AiTableOpsPanel-CzXXvz53.css.gz | ?? | 886 | 459BC2043317DFE34C75F908D54432F6E21CAAAFA3365A8B623145EEEE3A3D81 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AiTableOpsPanel-D1gek0WM.js | ?? | 23982 | 5EE1AFAA309F85006C30EA6C2175B3C3922B3AD2004CF6E73791EAB66A4A5111 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AiTableOpsPanel-D1gek0WM.js.br | ?? | 6252 | 40C5D99DF119E4EC64BDDC73208531C0A9DDD289EB1734EB173F6238DFB8F447 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AiTableOpsPanel-D1gek0WM.js.gz | ?? | 6712 | 67C8BF53AB2A8BDEB2B899067B3BF06E493BAA28AE74C2DDE4CFC64338170B28 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AiWorkbookOpsPanel-4modxJJL.js | ?? | 19801 | C9324F6EFB0176A34A0D743D220DFB4F8005652A5CCB49CC5DA8762895D68F6E | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AiWorkbookOpsPanel-4modxJJL.js.br | ?? | 5183 | B5CDBD081B852A2C2CC5471484CFEA1C39253945C5D962C1E8F400AA80917737 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AiWorkbookOpsPanel-4modxJJL.js.gz | ?? | 5564 | E710B0082F4D860F4A225E21E85AA329C3264626ABBF72AC04DFBC407510B1FE | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AiWorkbookOpsPanel-C52hXkEx.css | ?? | 2400 | 209FDC31DC6E39073B69AFE8C9279A233509BBB62F4E7C5EB95BE10D05B62907 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AiWorkbookOpsPanel-C52hXkEx.css.br | ?? | 662 | BCDFA208F174A4662A14CC0C28FAFC001945A19861269CA5FCDA267059F7FAAD | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AiWorkbookOpsPanel-C52hXkEx.css.gz | ?? | 738 | D336C63CA5729EC9040B1D157895549822A51974DBD601173165E215D80B73BC | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AppShell-yW1u6UV-.js | ?? | 40014 | AD0257E4B334A02D4AA90E667A2B0A7121E6281EB97B37636995DB458D8FBFDF | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AppShell-yW1u6UV-.js.br | ?? | 10254 | E250DFB32EFC6D77303E8C4588C63B959BD73943E12B244E5CAF8BB6D7323384 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AppShell-yW1u6UV-.js.gz | ?? | 11139 | E70913083A03AA4453610312C96CD9F001BC6F3CF29277E07D7EE82F45A63893 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/CommentThread-Br2DixCh.js | ?? | 7132 | EF0B96E2BDC23F9315B06223BD876420AAE68B78FEB0D8A11E5B18508832CE7B | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/CommentThread-Br2DixCh.js.br | ?? | 2057 | 6A9F7443AAE4069B4527053A86B0A71143DEA8180DF80C42DB6D0B1AD1A26024 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/CommentThread-Br2DixCh.js.gz | ?? | 2265 | 7543036BAADD6B5BA25C07C751613C381265BD5EFBEF61C1A8DF3D8DDC87D354 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/DocsWorkspace-CfrMSEsS.js | ?? | 48934 | BA447F57BEBE653431ACEF205AF2928B53A68716FC1ADD5DFFAE98F20C3A0789 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/DocsWorkspace-CfrMSEsS.js.br | ?? | 11799 | 4E9ED087C9423EC54C225A5DE3E4F37FBA6C2827B2C33592EC0D94E8C2977297 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/DocsWorkspace-CfrMSEsS.js.gz | ?? | 12570 | BBCD347F0C09F6463A7A7CB0D809C1463FC4F2121C7D55BA494581B86E2AAD1E | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/DocsWorkspace-ZYiBVi4R.css | ?? | 4365 | 0653CA66E2D87631283B2B8887AA112D7BC750F092D50789E67753CD73EA8A38 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/DocsWorkspace-ZYiBVi4R.css.br | ?? | 1005 | F9784389B78BE047B7CF433419F0E0518455B38ED2ED9A461CDADEAA5FE99FC8 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/DocsWorkspace-ZYiBVi4R.css.gz | ?? | 1115 | E3B7BA65CA92ED3A4C92C93D3972A06580CCBA110A9B3A6AC7F8E687CB8C96DF | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/DraftTestPage-Cek1WXMn.js | ?? | 2979 | 221F8185B6A07163154784BFAF90EBB2327AE8CE07D5374483F5224BD80A1B5F | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/DraftTestPage-Cek1WXMn.js.br | ?? | 1240 | A37CAB4B9A024A4F521D3C2130C83FCD9428420155945700AA2BCEB49EC7EE2D | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/DraftTestPage-Cek1WXMn.js.gz | ?? | 1368 | D9FEC4867521F21EF7DF55AF4FF137679C2C629F3ED51A44BBD024A4806B0016 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/FileCenterView-DwpQeN-J.js | ?? | 31822 | F98D5A119774E7CF8FEA02BFF9511AF320BCCCE25F5418169949A269BF7C7212 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/FileCenterView-DwpQeN-J.js.br | ?? | 7755 | EF0D0A7104813B8F49C7C4A9738666B68ACE6E0FDD4A15BF5F69C46D41969C9B | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/FileCenterView-DwpQeN-J.js.gz | ?? | 8331 | 54153B455C3A93A0C5B90F9380F8806AE752876AFF82C06FC8781644BE73B3ED | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/GlobalSearchPanel-TnwN2aOP.js | ?? | 8618 | 31A4B9B7F590AB960B8EF156A7F5B4AA4FA76360DC40372DBA769655F17AD988 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/GlobalSearchPanel-TnwN2aOP.js.br | ?? | 2839 | 2088C480A8DB80F1FCEF01FD5F1991139981B86BB09A7F45607207944CED3484 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/GlobalSearchPanel-TnwN2aOP.js.gz | ?? | 3145 | EC1EA87D657C521F747E381CA016EF11A460010CCA2B3FA66A623621E35B9953 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/MineView-BpxAcISO.js | ?? | 15605 | F827D370FF1310E729786983F61723A57F24E1B52C048A6381D9DBB3A495FCF2 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/MineView-BpxAcISO.js.br | ?? | 4097 | 9EBF8B5CC6F3366592091796C440666A19EC454A9695910D0B58C22B91844778 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/MineView-BpxAcISO.js.gz | ?? | 4507 | 622AFB961BFE76501DB0143304CDAA8890138E6963118D9CBA96B15573EF1C03 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/OAuthConsentView-CsmHwrmA.js | ?? | 11995 | 3813CA4B6C1888C0C45A69D5B337E117BCF38167904AC8A6B4674284AAFFBC2B | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/OAuthConsentView-CsmHwrmA.js.br | ?? | 3445 | 4DB3D7C0C7D1ECED82DC91D0AC1E9C222A3C79DD7E3BE5AB26E2B0C7608037C0 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/OAuthConsentView-CsmHwrmA.js.gz | ?? | 3705 | 2B61AC576A89ABC989F13B2933D890A2C79139D161E4219B863149A9A1CEF2A2 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/OAuthConsentView-CzFwQ7oU.css | ?? | 2884 | 7ACF715DA2F5D7528C1CA5846099F646D1AD0CDDF5A24C9572D9C5E9697FC01C | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/OAuthConsentView-CzFwQ7oU.css.br | ?? | 749 | 6A7EF5C5B00BC38F3EABDC718D7EF3FDAFDDD6A7F6B83C122B22960A16A550DB | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/OAuthConsentView-CzFwQ7oU.css.gz | ?? | 831 | 539962C22EFB6FD05D95B441EDE7AD2ECE53835AA7DEAC1229B19CD9556B2166 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/ProgressView-CmIXmBZZ.js | ?? | 11052 | 84AE2E279BB9AA39F2AE04E57A25B83AF4C471D9CA52E557799ED9331F89AE59 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/ProgressView-CmIXmBZZ.js.br | ?? | 3432 | 21B1CC29252F5552E3586F33645DC757731DA01D63D3A9A6373E1D31455A364C | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/ProgressView-CmIXmBZZ.js.gz | ?? | 3746 | 601FB6FAB40AD95ABE94F1D7A099BF3A65538563105A2FEA83638B175A50C6CB | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/ProjectAiConfigPanel-CHnGfqwH.js | ?? | 16412 | 0D1ADC2FA4681D759305A616459B76C78E8AC91447DCF790A1D3A05950EDBC7F | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/ProjectAiConfigPanel-CHnGfqwH.js.br | ?? | 4387 | BE0D85E8A319B44F5B48568DB1A35FD82F49B9887DA7CF9951B1C4682DA366D1 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/ProjectAiConfigPanel-CHnGfqwH.js.gz | ?? | 4827 | 295E0B088C639049CB4E03CA03C6E1330F0AC6F60FF5785CBFE698405394B08D | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/ProjectHome-ByjRztQm.js | ?? | 36526 | B0E3D35F4501978B3A1D4DBE7BB6365F8A9032BB83572317AF82A09810CA7A88 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/ProjectHome-ByjRztQm.js.br | ?? | 8822 | 803C7912CC09155E12B331499D54DBCA9BB933FE71F8A1E1ABF2C12302548EAF | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/ProjectHome-ByjRztQm.js.gz | ?? | 9547 | 15932F8E2FE97285D88D929DF9EA4F9CDDC382FD46DA84612999AE76386A5BA2 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/ProjectsView-J4hxcB0K.js | ?? | 17920 | 35FBF4F2676887AA5F7B4D946F38F49C0A0CDFFF5FD87130A77D01BE687199D4 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/ProjectsView-J4hxcB0K.js.br | ?? | 5372 | B7A0B89647D789E13B24E1073ECE4B9C35976453F2578515E9F20569C0CF95FF | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/ProjectsView-J4hxcB0K.js.gz | ?? | 5845 | 721A9C5802D2C5C83E7E64B3A96540EF368E5D105C41CB1053879B7A5B7E1F4A | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/ProseMirrorEditor-CNONYGob.js | ?? | 18229 | 05684FE7AE35BB2C49F30C14AE71498425EF884A59F4D6F7AFEE9269804FF338 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/ProseMirrorEditor-CNONYGob.js.br | ?? | 5796 | A1F27016CC0C6B94B504CA487464CB67872D4A7F7542DF1794CB613427309BEB | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/ProseMirrorEditor-CNONYGob.js.gz | ?? | 6141 | AE0D66A52471C8EB698D1AE3D9899F50E9BE12E207C2F7B71774C2F1A4DA6135 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/ProseMirrorEditor-EoabOCzU.css | 已提交且未修改 | 1833 | E6275B61D6A424359951D30B27377CD70D45E484B2DF19082D0B6A90A1036255 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/ProseMirrorEditor-EoabOCzU.css.br | 已提交且未修改 | 539 | 730139F890C7CF54A8234D13F53BC07309A3B0B646C9B15BBC7C4650C02EB788 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/ProseMirrorEditor-EoabOCzU.css.gz | 已提交且未修改 | 634 | 57B57629B504E1B97A84BB3149C371DA178CE1A40D89DCBAD83784F410235BDD | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/QuickCreatePanel-htrwP8P-.js | ?? | 5265 | BA14A496EDEA63E4AC375D28E40F9833B43803449C72C0D47552C5735656E3BD | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/QuickCreatePanel-htrwP8P-.js.br | ?? | 1826 | 90C26D55FBE64B3C6402ED916D990230086097F82007222D6A30F883C850D75C | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/QuickCreatePanel-htrwP8P-.js.gz | ?? | 2031 | ACE10B4DA485F2E852939B69EB725439397709925FA67388D4F3AC7E36047376 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/SettingsPage-BbWwxr5l.js | ?? | 13863 | E7CA51DDAC8EFBBEE22C89114A03E1909C4A84DAAFEE113213E47A7F2646304D | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/SettingsPage-BbWwxr5l.js.br | ?? | 3773 | 13B44DA6E7C6D780BC3C981F800D2881066419CF84C1879E112596482893521A | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/SettingsPage-BbWwxr5l.js.gz | ?? | 4090 | 6BCBF3857D8D3C1CAF702F6B829C12ADB836DCAC490536AB930D5422D812AD98 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/TableSampleRecordsDrawer-CULG79T2.css | ?? | 407 | B8A71B10C3DD01C89728032AB3E4FD1C4BD547AB576D951722D69F7A4BF8E174 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/TableSampleRecordsDrawer-CULG79T2.css.br | ?? | 209 | 72A130FE75E797AF2793B628227C791D7258CF606A4BF1E19553F5C026B27845 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/TableSampleRecordsDrawer-CULG79T2.css.gz | ?? | 256 | 28AA5AEC20EB82FA065545BF841333631820ABA6348157AFFC9C0085004A8778 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/TableSampleRecordsDrawer-DiM9HZnr.js | ?? | 4635 | D8BD3F8EF16EDBC567159890297EDE70E9E47414F9654484398E19E81167A25D | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/TableSampleRecordsDrawer-DiM9HZnr.js.br | ?? | 1523 | 8640CB7474646B894DC3B25B438D2BB8A1E64407CF97CD2B95482C4D024C8112 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/TableSampleRecordsDrawer-DiM9HZnr.js.gz | ?? | 1661 | A911EAAAA7F90A0D7BB73AE1311856F91594F74C1ED59808A0DE9010C47004D0 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/TablesWorkspace-CuzY12Ka.js | ?? | 331738 | 84A09B73F23FD2026C194BEF137BAF22A5350F382897C3A1A43AF97FC2C0C0E1 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/TablesWorkspace-CuzY12Ka.js.br | ?? | 67835 | FDB801E1EF40AD7748E0114ED5E261BB962E637F2EED2A291EF18FDFCF0D15C5 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/TablesWorkspace-CuzY12Ka.js.gz | ?? | 79554 | D2207BCDA25C0F83AA56890A06787E7615E89A42294C4D858EAF5C8F3BE9EBDE | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/TablesWorkspace-jM6xfTHr.css | 已提交且未修改 | 35774 | 4DE9CE1E1B1D930A9A6C98AEB141EC8E9DCCC7FEF795CEB0628758721993DF3B | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/TablesWorkspace-jM6xfTHr.css.br | 已提交且未修改 | 5407 | DE2CAE9D643DAC205B2DD820369FC861D01636C4A6126DCEF54EEEBE6C9A5CF1 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/TablesWorkspace-jM6xfTHr.css.gz | 已提交且未修改 | 5758 | D2696E7C62859FA47A9596284AACA2E55C5BEDE449D458AD84E9A3A5418BE85C | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/TasksWorkspace-M-KBLXTt.js | ?? | 47073 | 429B73AFF1C76793E9D591485A9E5A18DCFB4BB302EE919CD6E7A3B697BEE819 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/TasksWorkspace-M-KBLXTt.js.br | ?? | 10170 | CF13AFE94F4D44BE20097D2B0D93E54B48CED18526EBFB4E61EB16A34AEDB9CB | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/TasksWorkspace-M-KBLXTt.js.gz | ?? | 11133 | 12B06D0CFF14F79204FC42619585F507C1B061BA111C434B046C4AEA99BB4B50 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/WorkbookEditor-B9GBCMCt.css | 已提交且未修改 | 983 | 4952641AEDB555F8DF5A5F9F2307A88A10AAA7FDE54DB304BA3254E97EACE87C | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/WorkbookEditor-B9GBCMCt.css.br | 已提交且未修改 | 363 | 13A04B6E918C8FF9C8B4DA87F52C1E13A51A232126DA80801C0DB3B85980D323 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/WorkbookEditor-B9GBCMCt.css.gz | 已提交且未修改 | 443 | 7452AF496AC456FDA6141ABC492107AF87A7C9C7D5E63469691A0225025E92DF | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/WorkbookEditor-D1atPE63.js | ?? | 65552 | 7A15B31740A55BD3A11ED04775F971571931BA5ABC89149A4DDFB2B4C3E3CA4E | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/WorkbookEditor-D1atPE63.js.br | ?? | 15970 | A8E3CBEA65E7BB2BDA3AA32F19DC12582371D52B1ACB44EB26BA3719B882FDBF | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/WorkbookEditor-D1atPE63.js.gz | ?? | 17278 | AF1D368EC47538CABF35D185E7D07B296F595B4A021DA9BFB5822E53F1E515F0 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/approvalHelpers-CiOh77kQ.js | ?? | 2120 | 6BD66E907F0F6896544CA4D622CB5E0F58F0547A37052A25EA5DF7EA7E73263E | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/approvalHelpers-CiOh77kQ.js.br | ?? | 770 | 49CB4E09D9564C823FD89C85E5195A543CE7F91F6F2CA4D1545F53A515413F98 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/approvalHelpers-CiOh77kQ.js.gz | ?? | 833 | 3DC246BB705CA197945ED2D6BCAD96B1F892FBA7BBBD9C617098467291A205BE | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/csvPreview.worker-gCFWQ_lt.js | 已提交且未修改 | 1108 | E339CBB07CB8DBA221EB1966C2EFFDD4AEE888CCDBBC2C580F1F62FBF1D8B63C | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/csvPreview.worker-gCFWQ_lt.js.br | 已提交且未修改 | 560 | 60422C0867605D298618C3DCB4D18F4DBBDE9C6667A4EE4E192476BEBD75B8D9 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/csvPreview.worker-gCFWQ_lt.js.gz | 已提交且未修改 | 595 | 53B734FD961109518C6364818FB58B87C981E986E9B740D329C5D9A1C83EB237 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/dist-7A2QFgUL.js | 已提交且未修改 | 46321 | AB28839F7A2BE478BF5F704945101048F0089AF48F043121120804513245F448 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/dist-7A2QFgUL.js.br | 已提交且未修改 | 14164 | 3C6073F331DCA4CA365A2F9190A103DD774C024B915EB9439B017554FA107DB9 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/dist-7A2QFgUL.js.gz | 已提交且未修改 | 14555 | FCD8618BA0257B33D1968D0CC9C5EBBA6D8D0CDDEFE471BF8D59F1EE287B65D1 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/dist-BVTJwWXo.js | 已提交且未修改 | 45575 | DB561A363AA92080F4DF524CD9A5A51A2D29320A62718AD9BECC4E20CE905B9E | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/dist-BVTJwWXo.js.br | 已提交且未修改 | 13143 | 014F01E1CEBCE185A2EBA83ACFB64D18EE573BE0DB32DBEFA694785FB761E800 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/dist-BVTJwWXo.js.gz | 已提交且未修改 | 13503 | 0A44D4E9FECAC69314D0DD85704744AFBB492463AAD2DA0092E2F9A14D116FCF | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/dist-D8IC1Fqf.js | 已提交且未修改 | 9999 | 8D17DE9A4D7F64C8E1338F3E97D994050F093D842B823D79D45F283509856554 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/dist-D8IC1Fqf.js.br | 已提交且未修改 | 3257 | BAC7AC4945B3FB00DB7F1C15C958CDEE0E3CC42E5134601BF642F0D0EFF552FD | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/dist-D8IC1Fqf.js.gz | 已提交且未修改 | 3326 | 3A45883C51793863B432545B5E39A489FD198772F3B4537863FA9A8216F7DD23 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/dist-D8kIH5up.js | 已提交且未修改 | 2736 | 90A8F2D12AA852A3AF2487D47E6F23135E3DE11CB72E8B628FF6424D9B7188D1 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/dist-D8kIH5up.js.br | 已提交且未修改 | 1251 | 98DA9FD66E15B52A17C23F0F2989576807B7E47E887BBB3E1EBE9414389C3DB5 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/dist-D8kIH5up.js.gz | 已提交且未修改 | 1346 | FD4D24E367FA70654337E496722AAE3DFB34C4076D0D495BEE10C9B76A36A6A1 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/dist-DQkrx3H5.js | 已提交且未修改 | 99245 | 4805FA3AAB0F7F01E6A027EECEFE6B1C581729625CF5FFA6A3355959C8CD831D | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/dist-DQkrx3H5.js.br | 已提交且未修改 | 30425 | FED1F7D1AD4BF8388F221247A07D605371303F0BD5C62340689573D357A308B7 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/dist-DQkrx3H5.js.gz | 已提交且未修改 | 31899 | 278412DACFF4471B95BF811528AC3C75CBF2A8146562B3DD670739DF0727CE53 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/dist-DUUsLrcv.js | 已提交且未修改 | 3160 | CC9F3DAA8B35A4592A0AB729EA4989920A3E7D17DE0E229C5515F6D33670BDDE | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/dist-DUUsLrcv.js.br | 已提交且未修改 | 1456 | C9A0A59A5E1F98DEED0186E99BFD6254A25353831811FDD024A2ECC8C9EA8D66 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/dist-DUUsLrcv.js.gz | 已提交且未修改 | 1526 | 09590FE9A2EA7D524229DD1BFB50813586E2B4CA3EC4447FAE4FA850D5DD5A56 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/dist-Xh4J3TUr.js | 已提交且未修改 | 12577 | 706EA6F10853A57D34992EB3026675E92BAAAA1417AFD47A0479EC22A12FDD3D | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/dist-Xh4J3TUr.js.br | 已提交且未修改 | 4171 | AAB844E8E2AFA3954738E49BB1C0AAE298C91C69B01C5B56F3CFF6F4FCDC7356 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/dist-Xh4J3TUr.js.gz | 已提交且未修改 | 4346 | C8FFACECE7B5B6D589252873318DCFC01754A0EFE28E6365BA02AE71103D2CAD | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/docs-en-BOymt-jy.js | 已提交且未修改 | 6184 | A69A550D37175BCA832136C2E9F2A2DA9C1EF749727F518BBA55E1C9400250C2 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/docs-en-BOymt-jy.js.br | 已提交且未修改 | 1975 | 7FC30E0AEB1AD0BB9077FB66D06B10F81744DB6E4AC7C7B648953AE418AFC8DA | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/docs-en-BOymt-jy.js.gz | 已提交且未修改 | 2108 | BDC276800C708FD5171FB2DB1898A4FCA6CBDED9A2445272ECB3179BE91FA82F | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/docs-zh-CN-BlUtK6k9.js | 已提交且未修改 | 6241 | FB65B89508A11E36261753FEC22D5F596D170C75D26F6FCD6D5E66AC579CC80A | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/docs-zh-CN-BlUtK6k9.js.br | 已提交且未修改 | 2131 | E2502E83F4530AC74AC3E0297851591EC1C35C9B96EAE62E9B2EFABB996F3721 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/docs-zh-CN-BlUtK6k9.js.gz | 已提交且未修改 | 2493 | 691EBEA4B7F25FB8861DF20EC28683FAB3A05583BA64039DE21F17F590F54B27 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/draftStore-DAWfVoOt.js | 已提交且未修改 | 1589 | 50B0AE1A697A27A5DA98EE2216FD6379667191031C92CC5A75FA61A2659F6E67 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/draftStore-DAWfVoOt.js.br | 已提交且未修改 | 584 | C7C602F6CC29BF848232225387582C1EB37CB5F3C6C2CB23D2644E42A87432FC | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/draftStore-DAWfVoOt.js.gz | 已提交且未修改 | 629 | 9BD6F26EE6D3A9E449935AB22070E6BDCA7B102119FFBC8ED59FBDD910DCE18D | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/executionHelpers-BrIbiQFc.js | ?? | 2720 | A63F610AC487353C3F1D8C4E446C9BE78171AF3407FEB8BF56B52060B2931DA0 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/executionHelpers-BrIbiQFc.js.br | ?? | 906 | 2FA205A47259CBDADD882A9117491576520F86702920D2C3937C9FAB03B81115 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/executionHelpers-BrIbiQFc.js.gz | ?? | 948 | D81EA06CC5389CFEF25F1673D28F5A2E581F5D596DDDD9FB52B072EFBEB087E9 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/feature-DUbS_OyY.js | ?? | 611 | 1E90226F879C70047888676206BB9EAE17B14B2A058A07E0963824727CEAA027 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/feature-DUbS_OyY.js.br | ?? | 300 | 65A93081FC0CF0CF4613E0BFA1E7BF9D4ECB1F8933CB14345B6653EACB03828E | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/feature-DUbS_OyY.js.gz | ?? | 335 | 597122F68F1FB96B1A0EB8838B33F96739C9199E42E28705511D1A7234851372 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/index-C8DDskWU.css | 已提交且未修改 | 4679 | 47496D124A552A3CDF6759C99FB012E2937E7A66182BF68C480AE4887BF85A1D | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/index-C8DDskWU.css.br | 已提交且未修改 | 1214 | 04A2DC2C66F16C2CBAAB4BD84FDEBE3F2D70314D6789128A28F7B2BD889390A4 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/index-C8DDskWU.css.gz | 已提交且未修改 | 1351 | C2717CAF325A67734CB799D74CE4C6F2B1E7E38E65F015F051CB845E526BFA76 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/index-DIsIPEVq.js | ?? | 72485 | 3B2951855702C095267B5B8760E4EB49300D04B2AC8CD1EC3EC50499356A802D | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/index-DIsIPEVq.js.br | ?? | 24888 | D82C0D41CD425F9D6A4D9E10CCBF17BA78F8A46A8DF0AE541C28CAF6992E8430 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/index-DIsIPEVq.js.gz | ?? | 25876 | 593281843F5D5082BFC0470FF2568FB0E5B40DACF00999DF7634A57C2847A93C | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/insightsHelpers-VDZ0oJyS.js | ?? | 2287 | 9C282AF00E2706BEECF0D3B2EFA815E3C5601C9ADB41C8F7457FA139876A00D7 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/insightsHelpers-VDZ0oJyS.js.br | ?? | 845 | F6E6249A660F3F2D3DFB46C2A51BB67CD59A1D0EB5697DF990A62FB3C60EAEB8 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/insightsHelpers-VDZ0oJyS.js.gz | ?? | 912 | C55956452A6D3AE2ABADF52F7B7FD32E673547C9FDAAAD3633FB9EDED1674375 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/locale-en-Qf7kT5T6.js | ?? | 83259 | 8821963BB04E875BCF061BCF536FE5D7E3480533CF4A80D11B47A8FEADADACB9 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/locale-en-Qf7kT5T6.js.br | ?? | 21924 | F2463B4E4551C186A5BFECE288A0A39831AE08240BE6EED08C00163CA8E0A13F | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/locale-en-Qf7kT5T6.js.gz | ?? | 22998 | 10CC84208830D250B4837F6C60B7E953C75163E65EE8C1525B4065911FEDDE36 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/locale-zh-CN-DN7TqnFc.js | ?? | 83439 | EA9CD4336529FDE37A23578F903F84612A27EA8241F805D5F7C9247CAE5D10D3 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/locale-zh-CN-DN7TqnFc.js.br | ?? | 22700 | CF9EB204AD60B9D9274890241246F6C0E158BE57FEA9FEE54BDB714D8B56BA65 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/locale-zh-CN-DN7TqnFc.js.gz | ?? | 25304 | 8A840AF752E58E6AD32F871E09424A91190A8959265B01F59560AF3A9A508536 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/policyHelpers-DIEqDAus.js | ?? | 4686 | FDDC67E027C06DB95BD3B7DFF4A1A3C5491F507FF86430F857FFBEF754ED2E6A | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/policyHelpers-DIEqDAus.js.br | ?? | 1375 | 431BF58192991273D15F0287E5CFE9EDCFE330F0FACDA5F2FA09D70BCE3E4EFE | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/policyHelpers-DIEqDAus.js.gz | ?? | 1467 | CEC0E518BFA0C0C019954335B1E960B187A72DDEE38676DD28A7C6227E3B3850 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/rolldown-runtime-P3Pd_6ND.js | 已提交且未修改 | 220 | 2C55C133304E5E5F2CCCFDB0CF7DE66D8EE0F14725202FD1533084FE9F2F300E | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/rolldown-runtime-P3Pd_6ND.js.br | 已提交且未修改 | 164 | E6A096EA1956FC4AF0C4B41091517E1FF6C4A81AADF8FF81BB58C231B54F2B91 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/rolldown-runtime-P3Pd_6ND.js.gz | 已提交且未修改 | 196 | 4A0DCF77E9441AC98C59915D4E8E6194D368F2397AB0C8F52FE181FA5D52B27A | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/tableBlueprintHelpers-45SXFGa5.js | ?? | 1851 | D034FA012CD88EF121C52F20CF26EC4F3742A4EBB2597C100F49B81AA69C7C0A | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/tableBlueprintHelpers-45SXFGa5.js.br | ?? | 787 | 4459862D6A4BBE35CBF8422455D89F1415ED4F59515A2960719C7EB0C7B30970 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/tableBlueprintHelpers-45SXFGa5.js.gz | ?? | 855 | A2AC2F9885EB74FC20064F98A9FC205937749BDC9B48F508FE91F793E32803CE | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/tables-en-CZ2cnGEj.js | 已提交且未修改 | 36257 | AC5995BE858A7EAF1E48F9B5B4836D15DA59BF475D69A016A3EB9A06B77D77F3 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/tables-en-CZ2cnGEj.js.br | 已提交且未修改 | 8981 | 7F3ED7EE4438F2FFBAACF64EBC25BD9BC663E55325D306B75E58137435FE2175 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/tables-en-CZ2cnGEj.js.gz | 已提交且未修改 | 9358 | 43A637D014EB5F24B33C1234F200A263DBA9E91AD3EFD7D31F3E46E0FA73889D | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/tables-zh-CN-CCTbJuuW.js | 已提交且未修改 | 36634 | A93B39D7264916F98F60D1DF8CBDB90417C2C63BEDB7D42BE52D7D211830FF21 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/tables-zh-CN-CCTbJuuW.js.br | 已提交且未修改 | 9440 | D59706B172501DEFA52D3D29779A4BE50BC1B41F9E6ECFD1963A35614AB9D550 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/tables-zh-CN-CCTbJuuW.js.gz | 已提交且未修改 | 10584 | ABC67ED08F5E302B4D4E5CDFDF2CA6308A19DBF48053FED1E56BDD3840CFE51D | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/workbookCalc.worker-BTEg_xj7.js | 已提交且未修改 | 1072 | F8175536972AF2AF37A619C71663BF58661E742CC5CBE93B904C17612038CE4E | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/workbookCalc.worker-BTEg_xj7.js.br | 已提交且未修改 | 525 | B7D53B90627D43CDF578826FD0E5DE4811C29A7B0DD5242B84437613CD85D97D | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/workbookCalc.worker-BTEg_xj7.js.gz | 已提交且未修改 | 581 | 1A6BCF5CF6F390D7D62B7C5DFD88B72ADEFB6BC77AD8BF55F80C58E78610D7E4 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/workbooks-en-Dg6dk6IC.js | 已提交且未修改 | 6872 | 9390ECA3BE47E2FF1D2A7BC577FD4AE81094E495CFD54E79B4AE26BD9FB057F9 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/workbooks-en-Dg6dk6IC.js.br | 已提交且未修改 | 2079 | 44DBE75D77C3437376D75D685AAE2073F4FED307A54587371478D5ED3A0E4CF4 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/workbooks-en-Dg6dk6IC.js.gz | 已提交且未修改 | 2191 | 67E7984AD7C387716C38DCE45A0D38DC1ABE1A832C8B14AC553342A8B221D59A | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/workbooks-zh-CN-Bhk7_PSI.js | 已提交且未修改 | 7141 | 8BA38D053965C3226A3BA8BF128C8035819A27A8F89E6C55674CF39A12455EB0 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/workbooks-zh-CN-Bhk7_PSI.js.br | 已提交且未修改 | 2313 | A518C789B0832E43E505E8D8560768E0D808D9DBD3C55ADA496D5673B69EE99F | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/workbooks-zh-CN-Bhk7_PSI.js.gz | 已提交且未修改 | 2735 | EF3C67FF6694BB2DDCDF5CCDB6C805D9517657E87882A6E7DEEB9B31F38BB0BD | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/index.html | M | 394 | 20D0B8CE5FFD142999123A804E1375A3CB1CA8510DAAE3655B004FAC2BACD296 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/index.html.br | M | 176 | 75037B5E2259A89B537F079EF2398299D8F1CE93C04727A09ABFB88C6F5E48AD | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/index.html.gz | M | 267 | 8CC6C0300BCF27BBB48635B1050F4DC0C2BEFA238A9F473552C3C02D494A6F28 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/nookrel_domain.wasm | 已提交且未修改 | 509288 | E1FAC2741397000A07136D1E251B5B94250AC6D5EA5303244DC0DCF794F135D4 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/nookrel_domain.wasm.br | 已提交且未修改 | 143903 | 4BCC5EA2955B7AEF2869F79A9AB4B263844525788335A15E082C4C4E6AA89C44 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/nookrel_domain.wasm.gz | 已提交且未修改 | 161239 | 6FEF140AA3242A85102D0917935E3CDB888987FC1D5960B78432E2DCE4A2339F | — | 未登记变更目的 |
| app/crates/nookrel-web/src/activity_api.rs | 已提交且未修改 | 4490 | 2C0D8F0230F3CF78F07FA45544C377A3DDC15427FE06D00197595EAE88AE8E47 | — | 未登记变更目的 |
| app/crates/nookrel-web/src/ai_approvals_api.rs | ?? | 18871 | 8A152D52661126103915BC76698C82842600A39798154F0938AE96B0EAEFDDC6 | T119 | T119: Axum approval HTTP endpoints (list/get/approve/reject/revoke/verify-commit) |
| app/crates/nookrel-web/src/ai_autofill_api.rs | ?? | 10433 | 554308AD43913D902805C2FB959219220C5AAB5C2330AA445D1944ABD5EAF3F9 | T126 | T126: Axum autofill config/run/states endpoints |
| app/crates/nookrel-web/src/ai_change_plans_api.rs | M | 16903 | D1F0C701F1727F00FB1A0535DBAD788412D5C3DF19FDEAEA84DB016F064594AF | T119 | T119: submit-for-approval integration with AiApprovalService |
| app/crates/nookrel-web/src/ai_context_api.rs | 已提交且未修改 | 5795 | 02A6EF431233C6A504630781F2DC7ADE003DD7838DFC73BEE4BB7CDC9E25D579 | — | 未登记变更目的 |
| app/crates/nookrel-web/src/ai_documents_api.rs | ?? | 10318 | 68A741F2A56B83C3C3EF212E8B4E67EE2A209D2C2930687CF3EBEF70A7AAF898 | T123 | T123: Axum AI document edit/report/data-check/session-to-doc/freshness/refresh endpoints |
| app/crates/nookrel-web/src/ai_embeddings_api.rs | 已提交且未修改 | 10246 | 8887B9E4172009446540F08B76D39DF9BB7441294FFCA9D152546964B2E14E01 | — | 未登记变更目的 |
| app/crates/nookrel-web/src/ai_execution_api.rs | ?? | 10484 | C49E8F1B5FC180A7FA944E596D118F4BDB3CCFBCE61F75141D81B54EFF06A394 | T121 | T121: Axum execution run endpoints (list/create/get/cancel/retry/restore) |
| app/crates/nookrel-web/src/ai_file_analysis_api.rs | 已提交且未修改 | 11474 | 7393CBC02BCF4745AD64A29445A9B8A2C4ADBC3EBF373E7C1B7CEEAA9B09F45E | — | 未登记变更目的 |
| app/crates/nookrel-web/src/ai_insights_api.rs | ?? | 21300 | 3BF744C10F10B3417215815D83B773E64CBEE1104C7E81F6BEEC48C4723907C1 | T128 | T128: Axum home summary, weekly report, risk analysis & full-workspace planner endpoints |
| app/crates/nookrel-web/src/ai_model_api.rs | 已提交且未修改 | 33088 | A935B19138051025CC88413B44492B3EBF0ACB180AE0B479D4B2E2CF6CA4BE0B | — | 未登记变更目的 |
| app/crates/nookrel-web/src/ai_planning_api.rs | ?? | 12475 | 69992E2791B96A2CACEE2BB29C3DE09002AA793FB2DAF726C2CCC913CF728062 | T122 | T122: Axum AI project-plan preview/items/commit & doc/session to-tasks endpoints |
| app/crates/nookrel-web/src/ai_policy_api.rs | ?? | 9322 | 3518BACD6BF271D3B90D2B9E360D69610B6EB6E9FBAA81BCA2E3B2916066657A | T120 | T120: Axum pre-authorization & policy adjudication HTTP routes |
| app/crates/nookrel-web/src/ai_sessions_api.rs | 已提交且未修改 | 21553 | 7292D316A00AC6D1368FA40661FC96FB118E38FEEC05BFA80915CE744FF1608C | — | 未登记变更目的 |
| app/crates/nookrel-web/src/ai_table_blueprints_api.rs | ?? | 15794 | 39BC534F9C2EC59E1A1BEC7FA1EB3249DC8081775C8D38694FA70487DE0C3D0D | T124 | T124: Axum blueprint preview/get/commit & sample-records list/promote/delete endpoints |
| app/crates/nookrel-web/src/ai_table_ops_api.rs | ?? | 13428 | 5FB241D11C9F5F95D432D54AD211A6431B33A1490DE341E3F12EDB1B37371C39 | T125 | T125: Axum AI table query, batch preview/get/commit/retry-failed & errors.csv endpoints |
| app/crates/nookrel-web/src/ai_tools_api.rs | 已提交且未修改 | 9535 | B9CCF23F89EE0ED794118D2ECF3C9029D518C655F5131EA3C16AE7FF09C103F4 | — | 未登记变更目的 |
| app/crates/nookrel-web/src/ai_workbooks_api.rs | ?? | 13758 | 1BE94BEBC9DF3BDB978AE2144251B3E4639BED58451099F2ED5A10D4E82F340B | T127 | T127: Axum AI workbook ops preview/get/repreview/commit & export endpoints |
| app/crates/nookrel-web/src/auth_api.rs | M | 74356 | 37F940B46B505CCC91A1DE48685D99E18C49D7A5045C736F815B52EA95038364 | T136 | T136: wire OAuthService into AppServices |
| app/crates/nookrel-web/src/comment_api.rs | 已提交且未修改 | 10702 | 881C1EBF63C7E6F7C8FB2C08AD86F18BF6FC5CBB4B4F78C4BE0A46C2A4E417DA | — | 未登记变更目的 |
| app/crates/nookrel-web/src/doc_api.rs | 已提交且未修改 | 61202 | 82B49B42D585A0D0CEA649882AF7E8A8A1161CF253E38152A723157CC1065635 | — | 未登记变更目的 |
| app/crates/nookrel-web/src/events_api.rs | 已提交且未修改 | 17196 | E271B325852B08409FE8B9191F087B450250061F84553830D42D99C66011DDD9 | — | 未登记变更目的 |
| app/crates/nookrel-web/src/exchange_api.rs | 已提交且未修改 | 27886 | 1B4303624BB83B517E427620ED068FAFE0F1AC0E063B927A40F4F5AE9AEDEB79 | — | 未登记变更目的 |
| app/crates/nookrel-web/src/file_api.rs | 已提交且未修改 | 31768 | D6F7681447C7C548C18BDBB17F9D3725447D3243D55AB76B77D2A3B9400C106D | — | 未登记变更目的 |
| app/crates/nookrel-web/src/generated_assets.rs | M | 53043 | F9ACF7C70535D8DA16993DFFBBDD1B7D13EE9608689D4CF2463F0DE007E12F6A | T136 | T136: synced precompressed embedded web asset manifest |
| app/crates/nookrel-web/src/lib.rs | M | 25476 | 8CD4A11298D02F2664EA064510821282AC8852390FF4DD30ADB7C9A4AD2E215F | T136 | T136: mount oauth_routes in Axum router |
| app/crates/nookrel-web/src/mcp_api.rs | ?? | 20856 | 5689DF0EB6A3433EE8B6E2D1A60F3614D242E4E96FAEE2B2B85F233CC518FA9E | T136 | T136: accept both dedicated MCP tokens & OAuth 2.1 access tokens with audience enforcement |
| app/crates/nookrel-web/src/mine_api.rs | 已提交且未修改 | 1656 | 3DD89772587DA585E2E879832C83261D38AB72E5B423AE45365693FDC900ED9C | — | 未登记变更目的 |
| app/crates/nookrel-web/src/oauth_api.rs | ?? | 21178 | 3FBC650A706B718D1C17B4A21AAAC766AD6720535AD325ECEC712356C2FF5003 | T136 | T136: Axum OAuth 2.1 discovery, register, authorize context/decision, token, revoke & delegations routes |
| app/crates/nookrel-web/src/offboarding_api.rs | M | 11712 | E3114538DB365C71E5078120EA294AC01EA3CC553AF4A953CDB46D91DAA4F8AE | — | 未登记变更目的 |
| app/crates/nookrel-web/src/progress_api.rs | 已提交且未修改 | 5116 | D4099E5FCA31786505B79270F20260ACF39FC63A2F1EDCE57B765ED9C89A66D5 | — | 未登记变更目的 |
| app/crates/nookrel-web/src/project_api.rs | 已提交且未修改 | 25988 | 22A83234CBC0A6D21E7E251C0A7FAE948D1FC272984A7031E8DB59E76B0E81F8 | — | 未登记变更目的 |
| app/crates/nookrel-web/src/project_template_api.rs | 已提交且未修改 | 9849 | DCDC9549CA8C7C598039FB7157703384F7F519004A476B241772F4CA19B3DAC2 | — | 未登记变更目的 |
| app/crates/nookrel-web/src/rest_ext_api.rs | ?? | 81652 | F8EA95514645ACF272881404325FEAA6433F9B5DE5AABFB6C9F37DC85605293B | T134 | T134: merge rest_ext_files_exec_api & insert_files_exec_openapi_paths into OpenAPI 3.1.0 |
| app/crates/nookrel-web/src/rest_ext_files_exec_api.rs | ?? | 22920 | E28EA0FCBC6DD7A58CCD478E9E3049117E0D5FD6FBB599AB7195DCFAF34B1CE4 | T134 | T134: 15 REST files & execution/recovery endpoints |
| app/crates/nookrel-web/src/rest_ext_tables_api.rs | ?? | 22838 | 9D2A955B67334AA1705CABFC132A5E486A91BC708BF5DA2B368415B64E063BC1 | — | 未登记变更目的 |
| app/crates/nookrel-web/src/rest_ext_workbooks_api.rs | ?? | 21543 | B47425EF63596ED617703DFC3FE22CBE9625F7B5444867BD2227A28E72ED31E3 | T133 | T133: 11 REST headless workbook endpoints |
| app/crates/nookrel-web/src/search_api.rs | 已提交且未修改 | 5886 | 2930D98A443EAFFD592CC7E20A4D8765088B44726270C8AE8CDB3F6D464181E8 | — | 未登记变更目的 |
| app/crates/nookrel-web/src/table_api.rs | 已提交且未修改 | 144042 | D7CA5133509C7EA8D8BC8E64648505C574D4575EA414023A70E89E6F0B0E4471 | — | 未登记变更目的 |
| app/crates/nookrel-web/src/task_api.rs | 已提交且未修改 | 35891 | EFFFE37FDFF7679F9EDF26E56FF96451F5BBBF0B91CE4ACEEB538DC1BA3C3209 | — | 未登记变更目的 |
| app/crates/nookrel-web/src/tower_migration_api.rs | 已提交且未修改 | 12794 | AD3D01C06CB72E1B67DC9D13A9F647263E76ECB73707EB4329FC1D2AB19D4C10 | — | 未登记变更目的 |
| app/crates/nookrel-web/src/workbook_api.rs | 已提交且未修改 | 113521 | D315E43E5BBC638436A30E8498041CE6383740E63A72C19340EC7F30628B0B6F | — | 未登记变更目的 |
| app/crates/nookrel-web/tests/health.rs | M | 7206 | EDAB0BF4082D0D7AD2E0F508DFD70AEF1EC0C1A784B3818A900521CFECB45653 | — | 未登记变更目的 |
| app/crates/nookrel-web/tests/t030_auth_web.rs | 已提交且未修改 | 16038 | E3AC24B328A792DB5551ABEB1CA51B4EB22F074146C2970F39CFDAC2E3872222 | — | 未登记变更目的 |
| app/crates/nookrel-web/tests/t031_nav_shell.rs | 已提交且未修改 | 5092 | 4B83B2F62C553CD1F8215C83590FF54E565C7492F3FE33CD51EF772C64176A48 | — | 未登记变更目的 |
| app/crates/nookrel-web/tests/t033_settings_roles.rs | 已提交且未修改 | 8177 | E4B20DE93F47B8FE1DB48409E70646B260249CB86550E8C0975D250F32DBCD59 | — | 未登记变更目的 |
| app/crates/nookrel-web/tests/t034_projects_rbac.rs | 已提交且未修改 | 11110 | C5EC995E9D134043E8D96C86E2644B097B07FCBC4493BCB5BE40A5104DA28320 | — | 未登记变更目的 |
| app/crates/nookrel-web/tests/t035_project_list.rs | 已提交且未修改 | 8624 | 36A5A9102942B47FB197DAD01FD27E8C9AB5946A37462E140EB069BDC56E304B | — | 未登记变更目的 |
| app/crates/nookrel-web/tests/t036_project_home.rs | 已提交且未修改 | 7597 | D291AB6D457DA7F91CEB849B76EB883BCE8870550A53E9F1A092569D0B9F3595 | — | 未登记变更目的 |
| app/crates/nookrel-web/tests/t037_project_lifecycle.rs | 已提交且未修改 | 9266 | E6C73CB60CC209BD57C12E91789BAF78DFA0E2A9D84A89244818059B3BDD414B | — | 未登记变更目的 |
| app/crates/nookrel-web/tests/t038_tasks_core.rs | 已提交且未修改 | 16508 | CBB521D0E24F158F6A9234269F86A9DD974357FB9EDD6910484290E77E92A58C | — | 未登记变更目的 |
| app/crates/nookrel-web/tests/t039_task_states_deps.rs | 已提交且未修改 | 13371 | 6AF2A799E7748B40417F3DFF6846FABDE88040111B5A82B5326BF8D0E9274333 | — | 未登记变更目的 |
| app/crates/nookrel-web/tests/t040_task_batch_undo.rs | 已提交且未修改 | 8931 | AEED2A5D839CCD085B94AA9008FAE1B9A119F8AC5C029F57F6F1ED6FCAFC2148 | — | 未登记变更目的 |
| app/crates/nookrel-web/tests/t042_task_recurrence.rs | 已提交且未修改 | 11338 | 79898F22BE0B4FA18C64D287864E6393EA5E44BBE5D0C061A6CA01EE761857FE | — | 未登记变更目的 |
| app/crates/nookrel-web/tests/t043_comments_anchors.rs | 已提交且未修改 | 11173 | 111E98D748804035126B8C142422C22D6F264F02430756F94A839781C40D1A4F | — | 未登记变更目的 |
| app/crates/nookrel-web/tests/t044_sse_notifications.rs | 已提交且未修改 | 14843 | 89BF3D3BD3DFBCAE9574CA361188B9B7C5110A45399A200A9C571FC95B6E1030 | — | 未登记变更目的 |
| app/crates/nookrel-web/tests/t045_progress_metrics.rs | 已提交且未修改 | 12544 | 22C61B3FB23DD4C028CC8DD30D4F726B38563E27E0B80B5CDB93AE18CB58F4FF | — | 未登记变更目的 |
| app/crates/nookrel-web/tests/t046_activity_audit.rs | 已提交且未修改 | 8557 | CD45CB484BA1348C7CE3C0B543A1E953BE78FAD96CD5763A325B2BDFFC350CC1 | — | 未登记变更目的 |
| app/crates/nookrel-web/tests/t047_mine_workspace.rs | 已提交且未修改 | 10411 | 3E7F55D0A08AC6EC07EA1B7CB7628D2CE36EBD1E401322E251FA8E6337A3B4D5 | — | 未登记变更目的 |
| app/crates/nookrel-web/tests/t048_offboarding_agents.rs | 已提交且未修改 | 10688 | 6A44AE1957C70C0668AFB2F48EC35769B4F891701A97D516A7EFD589FC828FFB | — | 未登记变更目的 |
| app/crates/nookrel-web/tests/t051_chunked_uploads_range.rs | 已提交且未修改 | 14283 | 024E0E477F1470F05E748F6DE5599F47A15E88288D32337DB7617BC1ECC7EC13 | — | 未登记变更目的 |
| app/crates/nookrel-web/tests/t052_file_center.rs | 已提交且未修改 | 12251 | A6CB699F3468A326D9A1D37860EEE4E1E662E3BB5E6FB304F12C5AF22C97C581 | — | 未登记变更目的 |
| app/crates/nookrel-web/tests/t053_safe_previews.rs | 已提交且未修改 | 11829 | 35E12FF0413B96C47EDEC5FB12072E57994E3C328D62E78600AA4386B64FB32B | — | 未登记变更目的 |
| app/crates/nookrel-web/tests/t054_documents_core.rs | 已提交且未修改 | 18912 | ECC505E9EE3BF93196ACD889F925EA0BDBD4685ABF7C90A768AA1A0B07F27224 | — | 未登记变更目的 |
| app/crates/nookrel-web/tests/t055_document_blocks.rs | 已提交且未修改 | 7558 | 1195CCA8FD839717A2BA6A5B0EC33EDF3055A0DDDBC9D89C2C5CC847AD726AE7 | — | 未登记变更目的 |
| app/crates/nookrel-web/tests/t056_doc_org_links_comments.rs | 已提交且未修改 | 14511 | A049389A4D4E9B05B919CCE6CEA58AB7D59280F600E6C23271B1F0CCC0D4358E | — | 未登记变更目的 |
| app/crates/nookrel-web/tests/t057_doc_exchange.rs | 已提交且未修改 | 12925 | 0F6E4E294A281781F3EDCFE7AC8128D3074AD3EF3C12DC2693AF5677AD193288 | — | 未登记变更目的 |
| app/crates/nookrel-web/tests/t058_doc_pdf_typeset.rs | 已提交且未修改 | 10477 | 71C4A4B5FD954E7F1615CC01B8951BB93EACB780F489648C19108635BCFE4822 | — | 未登记变更目的 |
| app/crates/nookrel-web/tests/t059_tables_core.rs | 已提交且未修改 | 12607 | 1EB2657EC02618DC2E95E18D3D556982CF8A86E985D8C32291C246A4E2EA9EC6 | — | 未登记变更目的 |
| app/crates/nookrel-web/tests/t060_table_leases_batch.rs | 已提交且未修改 | 15788 | 10B2144B851D738CFBE464A8694D7EEAA9D296D204777170815F7D7686C538AD | — | 未登记变更目的 |
| app/crates/nookrel-web/tests/t061_field_types_text_numeric.rs | 已提交且未修改 | 10500 | E96B291709850F760270BA3C5A8EF233060E04C8333A796EB89F9FEF3C29141D | — | 未登记变更目的 |
| app/crates/nookrel-web/tests/t062_table_temporal_select_fields.rs | 已提交且未修改 | 23770 | 30DDECE296D13122CE25F0D6EB32F7539E6792735CAB31D3FB0D90FB99F14335 | — | 未登记变更目的 |
| app/crates/nookrel-web/tests/t063_table_refs_system_fields.rs | 已提交且未修改 | 30164 | 8241A4D73AE8D7D57FC04B3459A5E056747DE422D9766DE58991408DB71DEF7A | — | 未登记变更目的 |
| app/crates/nookrel-web/tests/t064_table_constraints_deps_sensitive.rs | 已提交且未修改 | 38202 | DBAC4F597CAE089C161C02695C7A1A4F02C6CA6A5B23B536D8E1937E882AACDD | — | 未登记变更目的 |
| app/crates/nookrel-web/tests/t066_grid_batch_clipboard.rs | 已提交且未修改 | 28301 | 100098D6297D3A617EF3807F461218E52DDAE787BA6E0BD712F311CD07950E8F | — | 未登记变更目的 |
| app/crates/nookrel-web/tests/t067_grid_layout_reorder.rs | 已提交且未修改 | 24792 | 9D10A178F874B68B8BF7445C4087011B93272E828B6045AB8AB7281BF180C993 | — | 未登记变更目的 |
| app/crates/nookrel-web/tests/t068_record_detail_task_links.rs | 已提交且未修改 | 24834 | 162437365DC5E848B6563E3FDCD704DEA8D87FA737C915974D0B90364A59B245 | — | 未登记变更目的 |
| app/crates/nookrel-web/tests/t069_filter_sort_group.rs | 已提交且未修改 | 36855 | D745FE327DAFE62894C532DBAFAD18DB656E71AC1E088E474FCA59BA9BB8C88C | — | 未登记变更目的 |
| app/crates/nookrel-web/tests/t070_batch_update_jobs.rs | 已提交且未修改 | 35991 | F9061A7F2A1D8E3BB98882330695E4590B85D3CEE6106164AC9C50D1CABC1C36 | — | 未登记变更目的 |
| app/crates/nookrel-web/tests/t071_saved_views.rs | 已提交且未修改 | 34445 | 5D305DB1B85835461E3A67515C9EEC84030C73573377E1E738BA512D44C17620 | — | 未登记变更目的 |
| app/crates/nookrel-web/tests/t072_kanban_view.rs | 已提交且未修改 | 40502 | C68B4E1401B96FF1ACF421E360BA12B1A066B7DA4E4489F03003EE3ABD50D5E8 | — | 未登记变更目的 |
| app/crates/nookrel-web/tests/t073_calendar_view.rs | 已提交且未修改 | 52072 | FB2822741CCE93201545CB803DE7AF14AD624D02C4A95ECF93CAF5BD202F27F6 | — | 未登记变更目的 |
| app/crates/nookrel-web/tests/t074_gallery_form_views.rs | 已提交且未修改 | 49068 | E60C0532F8BD0C92994262904906A9FB2F189E9862F76DD725D63651F9F6A5BE | — | 未登记变更目的 |
| app/crates/nookrel-web/tests/t075_cross_table_relations.rs | 已提交且未修改 | 36941 | F07FD5FDDB4ADADE05A7EF9664ABAF40667F0250B1356DE27EACEDFBBD70BDB1 | — | 未登记变更目的 |
| app/crates/nookrel-web/tests/t076_lookup_rollup.rs | 已提交且未修改 | 32766 | B0958A1FE20EC1088B49CB093E4AA4FD940580CEBD206BCF04180C4DB75DAB5C | — | 未登记变更目的 |
| app/crates/nookrel-web/tests/t077_formula_ast_deps.rs | 已提交且未修改 | 29354 | D1E5E02C47F0B2C54AF13D28B4AFC3860F8B61A26387771E3CC054979C56BBE5 | — | 未登记变更目的 |
| app/crates/nookrel-web/tests/t078_formula_functions.rs | 已提交且未修改 | 66332 | B71EB708C8D0740037BE3CBD9D0CD69FECACD8FDA31EC0C9E58E4ED5D6D58D0B | — | 未登记变更目的 |
| app/crates/nookrel-web/tests/t079_recalc_seq_recovery_deps.rs | 已提交且未修改 | 50292 | C7B6C7148CD4849F9F030C15E83C626868D6D1787D07C315E8FAEFBE45D5A3F9 | — | 未登记变更目的 |
| app/crates/nookrel-web/tests/t080_doc_table_refs.rs | 已提交且未修改 | 35346 | BCEF6911983A32974B7F56C38EA9E1D25AB330F466B2B539873F878846B480A0 | — | 未登记变更目的 |
| app/crates/nookrel-web/tests/t082_workbooks_core.rs | 已提交且未修改 | 10977 | A8BD149B1BFD02DF7886020F47D2AB270E4F3FF4E1F04D8AAF9996486C16B00E | — | 未登记变更目的 |
| app/crates/nookrel-web/tests/t083_workbook_sheets.rs | 已提交且未修改 | 12021 | 849319C47804A905ECC6591D7EA5BC26841F8FB5E265B517B7A5B854181F3D0D | — | 未登记变更目的 |
| app/crates/nookrel-web/tests/t084_workbook_edit_ops.rs | 已提交且未修改 | 12045 | 8A2B69AA0EE29F7585CDE46C58E10E8FAE37D1FA834FD027B70A60DCA67D9207 | — | 未登记变更目的 |
| app/crates/nookrel-web/tests/t085_workbook_format_protect.rs | 已提交且未修改 | 12407 | 4E307995BE88F7CAA2F6575419468D67831CDAED3487CFA8A680F51CA4869B6A | — | 未登记变更目的 |
| app/crates/nookrel-web/tests/t086_workbook_refs_deps.rs | 已提交且未修改 | 13582 | 1EA55E8BE0528456E1B61EB24BC206D219E07C66E0C60A2A8273B4C5AAC7970C | — | 未登记变更目的 |
| app/crates/nookrel-web/tests/t087_workbook_cond_stats.rs | 已提交且未修改 | 12163 | 4D48B4F71395CC5B606C0C95E48CBA7812FB923706128D1CDF78BAC6D410C105 | — | 未登记变更目的 |
| app/crates/nookrel-web/tests/t088_workbook_lookup_dynarray.rs | 已提交且未修改 | 12193 | 6B3D5384D10FBBF56A8579C9718D404A8E78D59915DFEA164464823179F6F3B9 | — | 未登记变更目的 |
| app/crates/nookrel-web/tests/t089_workbook_text_date.rs | 已提交且未修改 | 10158 | 828FD61EDA3FE093766D24592640F6CE4B33F5A55E7C37CBEA5A2E79FD242B5A | — | 未登记变更目的 |
| app/crates/nookrel-web/tests/t090_workbook_financial_let.rs | 已提交且未修改 | 10524 | B9C7BCAAE494793412F872237D1D925486D0388357787287AF4C8B8E1D207F60 | — | 未登记变更目的 |
| app/crates/nookrel-web/tests/t091_workbook_charts_images.rs | 已提交且未修改 | 11451 | 85D1EB25C036A83402F660995A2C48147AAD34023E7543B98817CE974E6B590E | — | 未登记变更目的 |
| app/crates/nookrel-web/tests/t092_workbook_pivots.rs | 已提交且未修改 | 11425 | 54944AF31322E399374F4BCE818BEBE8B359A44F28C04640887D78A5328C1E81 | — | 未登记变更目的 |
| app/crates/nookrel-web/tests/t093_workbook_print_refs.rs | 已提交且未修改 | 13089 | CA258E1F21CF14A4FEA946B4AEC0880502FFCE746F163CFB4A5CD5E8EA182F9C | — | 未登记变更目的 |
| app/crates/nookrel-web/tests/t094_workbook_csv.rs | 已提交且未修改 | 7941 | B16A9B5826BC01E9F5A37EF74BD13221CDD2AD387374B24E8DED056309B4FAA8 | — | 未登记变更目的 |
| app/crates/nookrel-web/tests/t095_workbook_xlsx_inspect.rs | 已提交且未修改 | 10869 | 3930F939942BF9BE44F59F752F0495E1496E94F26540567D16C0BCB14D808B36 | — | 未登记变更目的 |
| app/crates/nookrel-web/tests/t096_workbook_xlsx_roundtrip.rs | 已提交且未修改 | 11029 | 8B6E1EE6CF28CA73F29344533A630B7A04D1E175BEB11CB391956941FE16821A | — | 未登记变更目的 |
| app/crates/nookrel-web/tests/t097_workbook_bg_jobs.rs | 已提交且未修改 | 11305 | 7350D31B032F6E624D9508A5E6A91983875E542F3EC529DEAC8BCB12CF9DE027 | — | 未登记变更目的 |
| app/crates/nookrel-web/tests/t098_exchange_paths_authz.rs | 已提交且未修改 | 20163 | 6D8C1E2EB9B4F934ED0D0BE0C765B20D6469E299B69AD1330579DFB4F1855B86 | — | 未登记变更目的 |
| app/crates/nookrel-web/tests/t099_import_infer_mapping.rs | 已提交且未修改 | 18446 | 261DBF447A01354AEC245BFEB976326438B4FD3D30F3E29AE1268080A5974D00 | — | 未登记变更目的 |
| app/crates/nookrel-web/tests/t100_import_change_plan.rs | 已提交且未修改 | 15040 | 25EFA8E7AEDF7FDC8B3044FC53604C5D493E8392D8A9379E6A456BB628A125E5 | — | 未登记变更目的 |
| app/crates/nookrel-web/tests/t101_import_publish_retry_rollback.rs | 已提交且未修改 | 18412 | 6DCA93A047A2CC7074C0135E4636D37D2F8294BF0E6D0D8B45BC80C9F7C2EBC7 | — | 未登记变更目的 |
| app/crates/nookrel-web/tests/t102_export_and_permission_linkage.rs | 已提交且未修改 | 24242 | B8B6B214410F90285BEA95A91DCF7D255AC8B23EEA91376B2BB892BD18503AED | — | 未登记变更目的 |
| app/crates/nookrel-web/tests/t103_fts5_search_index.rs | 已提交且未修改 | 21695 | 0D8CA71B43F120CD305CBA77B89FD2E1B71ADA424820C137DE7EAF7C73EB8E70 | — | 未登记变更目的 |
| app/crates/nookrel-web/tests/t104_search_authz_revocation.rs | 已提交且未修改 | 16123 | 74C228E7C705B30287A3C3EFEB9967A093F73E19E4AEAAC5B01A82C4557BFC19 | — | 未登记变更目的 |
| app/crates/nookrel-web/tests/t105_home_integration_and_quick_create.rs | 已提交且未修改 | 11265 | 52FD58E94822F0613C70F65B1ACDB9EFA75AA6C594CDE4F854053D6B972EBDDE | — | 未登记变更目的 |
| app/crates/nookrel-web/tests/t106_templates_project_copy.rs | 已提交且未修改 | 29222 | 66A2E9CD183C96C570F370DD4A41CB5D4CA3B036F2153C214211F38689E45939 | — | 未登记变更目的 |
| app/crates/nookrel-web/tests/t107_tower_connection_revoke_local_inventory.rs | 已提交且未修改 | 14632 | A409D675961D473DFE728097A9852E314755A3B74D18DD965291FC30CC26B3A6 | — | 未登记变更目的 |
| app/crates/nookrel-web/tests/t108_tower_dry_run_mapping_conflicts.rs | 已提交且未修改 | 14809 | D388E397F54D76879A63364A30296EFD0F9EAB50305A22F93B7C03B8E1F3EE0F | — | 未登记变更目的 |
| app/crates/nookrel-web/tests/t109_tower_import_resume_supplement_rollback.rs | 已提交且未修改 | 19577 | 771D58BE5E47BD5F97BAD453D6B51898E190CD7CB5D75959497BDA1617924432 | — | 未登记变更目的 |
| app/crates/nookrel-web/tests/t110_ai_models_outbound_credentials.rs | 已提交且未修改 | 21658 | B222C4655D4983695AF0C04F0002CEA313D1996C1DBAAD48F0F57948DA0FB9BD | — | 未登记变更目的 |
| app/crates/nookrel-web/tests/t111_model_adapters_and_capability_probing.rs | 已提交且未修改 | 30353 | C1199872833147D27A33719D2149AE331CC31C540A65B56EFFE8A10E9FD470EF | — | 未登记变更目的 |
| app/crates/nookrel-web/tests/t112_ai_streaming_runtime_backpressure_metering.rs | 已提交且未修改 | 32327 | D472E3D55E3DBC3A46F599E7A2B5E03D47B173DE88966005C2742FE22F3105D0 | — | 未登记变更目的 |
| app/crates/nookrel-web/tests/t113_project_ai_context_policy_and_scope.rs | 已提交且未修改 | 24295 | 8D215E12DD75F6F8BABF5199665DE5544D22A97C1579AD92D2BDD010F5531D11 | — | 未登记变更目的 |
| app/crates/nookrel-web/tests/t114_ai_sessions_disclosure_privacy_revocation.rs | 已提交且未修改 | 27567 | 5B1E5C633F3E35A0154D47BD2B060C61F86DADF39C7480BEA30BEEA8C1D95602 | — | 未登记变更目的 |
| app/crates/nookrel-web/tests/t115_embeddings_hybrid_search_isolation_revocation.rs | 已提交且未修改 | 31973 | 747E0D87B82BA1C8CA1BF08CC2522698C4EA20CEDEA0D61DED0AD90D1B677F2F | — | 未登记变更目的 |
| app/crates/nookrel-web/tests/t116_file_to_ai_vision_ocr_and_authz_linkage.rs | 已提交且未修改 | 29421 | BF1FFA69A16ED5C9BA8A2D3B9516F9248F63F7893856C056518E40D73F3E9822 | — | 未登记变更目的 |
| app/crates/nookrel-web/tests/t117_ai_tool_catalog_policy_injection.rs | 已提交且未修改 | 44556 | F6DBA4517F325FE1D7217DD33EFCB2F42CC0FC5D3244240C43BAC8470A6E1E70 | — | 未登记变更目的 |
| app/crates/nookrel-web/tests/t118_ai_change_plans_preview_conflict_recalc.rs | 已提交且未修改 | 39793 | C451DFCA6D9F9053B0CBEB9EA4B0B4A4B1D0230B14DBD3CAD3C54705DDC5BB27 | — | 未登记变更目的 |
| app/crates/nookrel-web/tests/t119_ai_approvals.rs | ?? | 58797 | 42EDA341B9ACB603719B3E9DA3E4149208FDD3EE881DA6F9E5CA05289C41F73B | T119 | T119: 10-scenario HTTP integration tests with BusinessTablesSnapshot zero-write assertions |
| app/crates/nookrel-web/tests/t120_ai_policy_preauth.rs | ?? | 39915 | CDDD44E08A648A3A4F605E750184B966670B3410255031DD3BE49F84A1693DF2 | T120 | T120: HTTP integration tests for precedence, split caps, unset overwrite limit, forbidden rules & zero-write invariant |
| app/crates/nookrel-web/tests/t121_ai_execution_browser_agent.rs | ?? | 39956 | 73138E87EB987F11EF05B3AD205A9F94522B2103FDC7524DC0B476ADE58D7C0A | T121 | T121: HTTP integration tests for browser-Agent write gate, readback, partial failure retry, batch restore & Activity attribution |
| app/crates/nookrel-web/tests/t122_ai_project_planning.rs | ?? | 25986 | A9FF09D8A4623075788F4DB4205A0C5C45634EB65211A69AA837D2F642B9AA1F | T122 | T122: HTTP integration tests for project planning, partial cancel, assignee guard, idempotent retry & doc/session-to-tasks |
| app/crates/nookrel-web/tests/t123_ai_documents.rs | ?? | 30243 | FE4FC25AC0BDC79966BFBA0ADAF9DBA490E8D5683E6485487658506663E62169 | T123 | T123: HTTP integration tests for block isolation, source staleness conflict/refresh, unconfirmed inferences & cancel zero-publish |
| app/crates/nookrel-web/tests/t124_ai_table_blueprints.rs | ?? | 21330 | D0874E966F1464F55489DE1A1A54166708516B814F1D6FCFDF6C61B664CA3927 | T124 | T124: HTTP integration tests for blueprint preview/commit, cycle error, sample isolation, idempotency & rollups |
| app/crates/nookrel-web/tests/t125_ai_table_ops.rs | ?? | 25810 | C8C2D40F464CEA52879B53BC11386C731FDD42F92CA344DE2917BF39C6F28B84 | T125 | T125: HTTP integration tests for deterministic aggregates, frozen targets, manual protection & retry-failed |
| app/crates/nookrel-web/tests/t126_ai_autofill.rs | ?? | 25209 | 151A08156D63040C8BCFBBEB417867BD386C42ED4A5166D4CB167AF2406F01AB | T126 | T126: HTTP integration tests for autofill config, manual protection, dedup, invalid type, quota & agent approval |
| app/crates/nookrel-web/tests/t127_ai_workbooks.rs | ?? | 24195 | 2E74F5A969328A3909B098C26031EBBBE5BCF89A3AC63909DB3FF4890954E255 | T127 | T127: HTTP integration tests for workbook ops, conflict/repreview, range isolation, recalc & XLSX export |
| app/crates/nookrel-web/tests/t128_ai_insights.rs | ?? | 30756 | 98810724860254C0872F3F3A9148F2B4A358A1B211FA29B830E262CE4AC9F3B8 | T128 | T128: HTTP integration tests for home summary, weekly report, risk analysis & 6-resource workspace planner |
| app/crates/nookrel-web/tests/t129_rest_gateway.rs | ?? | 28296 | 9520CA3A4D078ACCBAD313A67048625D98A68FBE422BBFF24DDF5AB7736361BE | T129 | T129: HTTP integration tests for REST gateway auth, channel isolation, bilingual errors, pagination, idempotency & rate limits |
| app/crates/nookrel-web/tests/t130_rest_projects_search_progress_activity.rs | ?? | 31586 | E3A9D53160573255B4A6C2C917AD694C34BC28AE8B80323895C08C7CC87FA1A6 | T130 | T130: HTTP integration tests for REST T130 endpoints & Agent project creation governance |
| app/crates/nookrel-web/tests/t131_rest_tasks_comments_docs.rs | ?? | 25171 | F0D56266BCDC8BA10071992A2B7ADD6214D96A81AC80555635EA456FE1234087 | T131 | T131: HTTP integration tests for REST tasks/comments/docs, version conflict, approval zero-write & agent-task complete 409 |
| app/crates/nookrel-web/tests/t132_rest_tables.rs | ?? | 30949 | BBCD17F462ACC8334950C71A28A3BCED1BB4A300F193F2916D1A3718A937039E | T132 | T132: HTTP integration tests for REST tables allow/deny matrix, web sensitive-redaction parity, formulas, autofill & export |
| app/crates/nookrel-web/tests/t133_rest_workbooks.rs | ?? | 22992 | 76F36035116660D058316CC9DC394DEA5AC2038BC01813D4EC7F392F80CF9902 | T133 | T133: HTTP integration tests for headless REST workbooks, conflict, approval, recalc & XLSX/PDF export |
| app/crates/nookrel-web/tests/t134_rest_files_exec.rs | ?? | 29561 | 4ECB14CB9BF38B9F0F912A5FD9885D69D174EB7970F221D95FC88F5CC1239314 | T134 | T134: HTTP integration tests for REST files, revoked download, paginated runs, expiring refs, cancel/retry & restore-request |
| app/crates/nookrel-web/tests/t135_mcp_streamable_http.rs | ?? | 30968 | D8B8B0D9CBF5582C251C0B3F2D9E925564DD1ABE75D4907CB3C6752E57782BD2 | T137 | T137: scale pagination assertion with T137/T138 tool catalog growth |
| app/crates/nookrel-web/tests/t136_mcp_oauth21.rs | ?? | 39601 | 739C14292EFAA9477C37730FF668B9B11F4B5559105AB91FF3AA655DE8376B99 | T136 | T136: HTTP integration tests for full MCP OAuth 2.1 + PKCE + delegator downgrade matrix |
| app/crates/nookrel-web/tests/t137_mcp_rest_parity_collab.rs | ?? | 39807 | AF8F8FA8CE9D781ECEAA06CE166D922CCCFDACF927888E453C2E18834343FD02 | T137 | T137: live single-port dual-channel REST vs MCP (Bearer + OAuth) parity tests |
| app/crates/nookrel-web/tests/t138_audit_hardening.rs | ?? | 31258 | 1A0A99CAAB292CD5D7CDAE43E3783B6BDC55981D7A469720E0692A04A2B6BACD | — | 未登记变更目的 |
| app/crates/nookrel-web/tests/t138_mcp_rest_parity_data_exec.rs | ?? | 55316 | 90529AB4226C9EF3B53BCE2EBCC24CCF16F35FBF6E9508E711B879D817C9F197 | T138 | T138: live single-port dual-channel REST vs MCP (Bearer + OAuth) parity tests across tables, workbooks, files & execution/recovery |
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
| app/docs/conditions/T004-外部条件与预算登记.md | M | 94112 | B28385DB73D6D43A0B9774D880306B51CEFB74B36020EEDE1C553F012EBD48FA | T136 | T136/EC-18: rendered external conditions registry |
| app/docs/conditions/budget.json | 已提交且未修改 | 9989 | 032F401FA7B79C3504DA530EA639944B429277A5841C8C09E68F47D7128AC01E | T004 | 运行费用构成 19 项、容量预警配置与 6 项服务配额登记位置 |
| app/docs/conditions/build-machine.json | 已提交且未修改 | 27894 | E96B81AF07B49DF269C6D80457B37FBE5A14E98BB8E8169D063602E7D5BAA0BA | T004 | 构建机两次只读预检的 35 项事实、3 把主机公钥与指纹、预检记录与出站结果；由原始输出生成 |
| app/docs/conditions/ec05-precheck.txt | 已提交且未修改 | 465 | BA889A2AF569AA049557D577233DCCEBF48862A9438923B6FE9C5193334607A5 | — | 未登记变更目的 |
| app/docs/conditions/ec06-ec07-arm64-verify.txt | 已提交且未修改 | 527 | 30E0E030039CED9A2383D0F9CABEEE6E50E587FEF4BC0ED6A936A9AD761F5128 | — | 未登记变更目的 |
| app/docs/conditions/ec08-mailpit-precheck.txt | 已提交且未修改 | 750 | A7200ECDFAE1D6691DB5F42F9ADC25CD4C4408611849E5C3115638A00FB2B7F2 | — | 未登记变更目的 |
| app/docs/conditions/ec09-font-verify.txt | 已提交且未修改 | 471 | 207F049E452950E52007FD6C56D344666370A7E97969D49C7598C6D64B5E2D54 | — | 未登记变更目的 |
| app/docs/conditions/ec10-excel-precheck.txt | 已提交且未修改 | 1023 | 5550E38C5E31EE46C26316C2FD8C2B0ABF176D38A5D08D76714CEC5F23B14468 | — | 未登记变更目的 |
| app/docs/conditions/ec11-local-mock-precheck.txt | 已提交且未修改 | 785 | 3DD8B1E1AB80FBBCFF6B356B5BA870CD5617C71FD6DC194CF224A2717A02E14F | — | 未登记变更目的 |
| app/docs/conditions/ec12-model-precheck.txt | 已提交且未修改 | 536 | 230A86F3C2FD6D98B1FA4B6F05ECBE284DDE21D8D7F79AA3EDE95673291178E7 | — | 未登记变更目的 |
| app/docs/conditions/ec13-loopback-receiver-precheck.txt | 已提交且未修改 | 569 | 03D0454DE231A396C6523A25AC94099B8BFF47EB8868BB6EA5CE102A5D133BA9 | — | 未登记变更目的 |
| app/docs/conditions/ec14-embedding-precheck.txt | 已提交且未修改 | 507 | A26EF1260FC99D8F452FBFF7325AB318759A8908703F2EB97DBE713EC1D55818 | — | 未登记变更目的 |
| app/docs/conditions/ec15-vision-precheck.txt | 已提交且未修改 | 580 | 5AFEA8220443AE78E20D652403E55C363BDF25C769B4AA6DE067FAFE54E354C1 | — | 未登记变更目的 |
| app/docs/conditions/ec17-mcp-client-precheck.txt | ?? | 1497 | 9F59C0A25522AE963395DCBDD7AD283A96AC2BAE9AFE1627D96FE163EAA14E3D | T135 | T135/EC-17: precheck evidence for MIT @modelcontextprotocol/sdk 1.32.2 & locked rmcp 3.13.0 |
| app/docs/conditions/ec18-oauth-mcp-client-precheck.txt | ?? | 1651 | C81025C83B75A30CEA48ECF599284776740F03ABC61692A52351456598861B95 | T136 | T136/EC-18: user authorization & precheck evidence for MIT @modelcontextprotocol/sdk 1.32.2 OAuth + Playwright |
| app/docs/conditions/external-conditions.json | M | 62640 | 6FF8F555CCC42F87040FFD5CD2A307933EC02BE15F64B986EE25CF1CBC0DB450 | T136 | T136/EC-18: mark EC-18 ready with user authorization metadata |
| app/fixtures/excel-reference/README.md | 已提交且未修改 | 2800 | A94A01E5D73D9F0F88690F8C91724610929F4C30BB938D610CD2B7F975FE2291 | — | 未登记变更目的 |
| app/fixtures/excel-reference/expected-cells.json | 已提交且未修改 | 67364 | A904BB20DE2D46A267D316C2FB8F5F8E04A27E5F92C858CF58DC115F09A73FB3 | — | 未登记变更目的 |
| app/fixtures/excel-reference/manifest.json | 已提交且未修改 | 6852 | D84DF67D428F990A026832692387498ADBE432694DA6E4C3C33879EF7B9C91EC | — | 未登记变更目的 |
| app/fixtures/excel-reference/ref_01_conditional_stats.xlsx | 已提交且未修改 | 11104 | 542AA34F6516DF9B35434DBF6CF33BF22D4B77DCF05D08DB7F53192E9E2A8548 | — | 未登记变更目的 |
| app/fixtures/excel-reference/ref_02_lookup_dynarray.xlsx | 已提交且未修改 | 13150 | 410F74FDC9AB102B334E3952A048FA55145B6EA642946E60FE1B434BB63787F7 | — | 未登记变更目的 |
| app/fixtures/excel-reference/ref_03_text_date_1900.xlsx | 已提交且未修改 | 10169 | 52BE2B728BCFEB164E689C431FB323E050891705DA9B3BFA7DD057A1C9E5FFCD | — | 未登记变更目的 |
| app/fixtures/excel-reference/ref_04_date_1904.xlsx | 已提交且未修改 | 9730 | 10F660C313CFB6423982FA0563A41574987AB3ADA70BE72C0ECB2448562794BD | — | 未登记变更目的 |
| app/fixtures/excel-reference/ref_05_numeric_financial_composite.xlsx | 已提交且未修改 | 14407 | B0303146997144955ACBAF2C7EBA1018894048C1D35131E83CC7AB1BA350ADBD | — | 未登记变更目的 |
| app/fixtures/excel-reference/ref_06_charts_pivot.xlsx | 已提交且未修改 | 19799 | 3018379E508B29EC8A39FC6959C217AD2452D74DD6DC3C8F0D8B746DE98701E5 | — | 未登记变更目的 |
| app/packaging/Dockerfile | 已提交且未修改 | 1190 | 728FBC41EB4A13890410945174AA9F9F5571530B231CBE58AD191B1AC0197703 | — | 未登记变更目的 |
| app/packaging/build-image.Dockerfile | 已提交且未修改 | 1072 | 89DAD6DD8929E966162ABA178B2487BFDDA1AF9089A921434014AF84057D602D | — | 未登记变更目的 |
| app/packaging/cross-build-image.Dockerfile | 已提交且未修改 | 686 | 4A1A0F1B77D4F47FE3493A84B9D67298501FDFA028A981AEEAD7A1C670F68C19 | — | 未登记变更目的 |
| app/packaging/docker-compose.yml | 已提交且未修改 | 779 | BB9735F442592310AF3B2BD751FBB3F8A15F45FDA2379990F677FE8D5F2B152A | — | 未登记变更目的 |
| app/packaging/systemd/install.sh | 已提交且未修改 | 1666 | F432BDE9844C2F825AFF5FB265B87AA4C65E6DA8E0EB61D576CBBFA9406342E3 | — | 未登记变更目的 |
| app/packaging/systemd/nookrel.service | 已提交且未修改 | 650 | 6F666AD85A2C65778ACA8ED00AA3D8AAD3D4B83541926DFDA1A3735F605CBC06 | — | 未登记变更目的 |
| app/packaging/web-test-image.Dockerfile | 已提交且未修改 | 808 | C3E0BEB2AB9C517E305B43D8D454CCCE4A8F4C2FEFA1BD62FC6D4C2A311E0357 | — | 未登记变更目的 |
| app/rust-toolchain.toml | 已提交且未修改 | 126 | D7A3DF16E407A047D1D8DEFFC38F73475F31D708DF8D9BB80649E2DA38487475 | — | 未登记变更目的 |
| app/web/.nvmrc | 已提交且未修改 | 8 | E0A62E13470199467D2410D16633B0A3438DD08104B6718461419482E280B331 | — | 未登记变更目的 |
| app/web/e2e/a11y.spec.ts | 已提交且未修改 | 1473 | 6254CA9388A51A4F32B98495D2EC8F23F34E3D0A8A9ECE3C4315F25135AC839B | — | 未登记变更目的 |
| app/web/e2e/t029-drafts.spec.ts | 已提交且未修改 | 2014 | F7F89945E5760AE2003ADD9AFA63E03700FD00ED9C9E0EF4EC9492E59ED58AA1 | — | 未登记变更目的 |
| app/web/e2e/t030-auth.spec.ts | 已提交且未修改 | 7285 | 92EEF6EFD9C4AA5DACCA82C9923A1116AA82C0A67F7BE231B04CD2ECDD0E9DB3 | — | 未登记变更目的 |
| app/web/e2e/t031-nav-shell.spec.ts | 已提交且未修改 | 4793 | A70CB84CB8B0A4284DA7746ABD3DB974ADA594DC3204FDA3C6B1C648A78A2715 | — | 未登记变更目的 |
| app/web/e2e/t032-view-states.spec.ts | 已提交且未修改 | 5298 | CE0172EEEB2C96525C6DA125227BEB39C9C2FAB053A26C695D3D5B619C7FA209 | — | 未登记变更目的 |
| app/web/e2e/t033-settings.spec.ts | 已提交且未修改 | 5203 | 8BDDDD884199536B795CAC212F2CA8ECA235E852613CDA3E753C424FC1B01C96 | — | 未登记变更目的 |
| app/web/e2e/t034-projects.spec.ts | 已提交且未修改 | 4024 | 00310994AADCFE88383CF94808274CF3B53E085C935732C0CCFDADF844CD4853 | — | 未登记变更目的 |
| app/web/e2e/t035-project-list.spec.ts | 已提交且未修改 | 5739 | F87EF547D895486915CD3849BD9360A6BD97E6AC9EA48DF58D3A00F87449F93E | — | 未登记变更目的 |
| app/web/e2e/t036-project-home.spec.ts | 已提交且未修改 | 6156 | 0DC5666CF260A4895885FF7017E66C809351203D0039631A6FFC88C006FB1736 | — | 未登记变更目的 |
| app/web/e2e/t037-project-lifecycle.spec.ts | 已提交且未修改 | 3612 | 7BDC509DDE3F64BDE2D365CDAD5AD28322B6D2BF549E1B25DCA95E819ABBB098 | — | 未登记变更目的 |
| app/web/e2e/t038-tasks-core.spec.ts | 已提交且未修改 | 5388 | 6F7284898CE6DF71FBEC0DE9C635C18E82F45FC7FC83708B60646A0A9312C654 | — | 未登记变更目的 |
| app/web/e2e/t039-task-states.spec.ts | 已提交且未修改 | 5236 | 1C4BFFCD4EDE93B6FCEEF4A5CBBD12170660E734FB64283D3AD426F635B66F7F | — | 未登记变更目的 |
| app/web/e2e/t040-task-batch.spec.ts | 已提交且未修改 | 4788 | 297F0747C9725D5FB316FF2367B9452C2DBC76E29C231A72099C168747732AE4 | — | 未登记变更目的 |
| app/web/e2e/t041-task-views.spec.ts | 已提交且未修改 | 7320 | 46C915FA854C580660B3AF998B143BB61FC92BD744854DD8F80E9DEC16B701FF | — | 未登记变更目的 |
| app/web/e2e/t042-task-recurrence.spec.ts | 已提交且未修改 | 4107 | F40490EA75B05CE5C596E49244AB310F83A80CCC6A8BAB86A2E1D0D8D8A996AE | — | 未登记变更目的 |
| app/web/e2e/t043-comments-anchors.spec.ts | 已提交且未修改 | 5612 | FC325E2CFA3E3024A1ED118A3BA4DB14E55560B5D2CF78D929B97E2CF8E28A86 | — | 未登记变更目的 |
| app/web/e2e/t044-sse-notifications.spec.ts | 已提交且未修改 | 5232 | 125A6E181925EBAC91C461515CDC9E68C572F0B722BA4A62978A02089C2EE9DD | — | 未登记变更目的 |
| app/web/e2e/t045-progress.spec.ts | 已提交且未修改 | 5081 | 07EF52A46E97E63AF09A1DF8A16209B82B0D8D0E979081D45F8C94F15033DA1C | — | 未登记变更目的 |
| app/web/e2e/t046-activity-audit.spec.ts | 已提交且未修改 | 5586 | 6F12290A5A3DF42CA453A3964265F6366E50554BD1E2BB7B8A81817784CF3BD5 | — | 未登记变更目的 |
| app/web/e2e/t047-mine-workspace.spec.ts | 已提交且未修改 | 6703 | 59C3A4C29FD17F13EA90E4FA4A690D78AFF4B0401D51022E85FCDEAE809B5E8B | — | 未登记变更目的 |
| app/web/e2e/t048-offboarding-agents.spec.ts | 已提交且未修改 | 6892 | DDC5A000799E7931F734B95A63FD39310A7C17433A3D3145DA02E771862B8F00 | — | 未登记变更目的 |
| app/web/e2e/t052-file-center.spec.ts | 已提交且未修改 | 5167 | 532ABA10A96265D8A60D0E8AFFEFEF5635B93551B507B9465A15B69F6A73ED13 | — | 未登记变更目的 |
| app/web/e2e/t053-safe-previews.spec.ts | 已提交且未修改 | 5305 | DA4A49838654C30016E24F607B84AD02C486E95843F5EAA6DA7C3AB8109BA4BC | — | 未登记变更目的 |
| app/web/e2e/t054-documents-core.spec.ts | 已提交且未修改 | 7715 | 692DCBC92F1AC09D30930D212FAA1243C1A692D5D6DBCAFAB046AE5E7A9F7395 | — | 未登记变更目的 |
| app/web/e2e/t055-editor-controls.spec.ts | 已提交且未修改 | 5564 | AAE4E9B9CE07170F19338E7A6618C8C8A34F5638680F228CBA02D928D7408B76 | — | 未登记变更目的 |
| app/web/e2e/t056-doc-org-links.spec.ts | 已提交且未修改 | 4601 | FDA2CB93C4329F9893111D5A01180D0C6D797A11FB369DA260EC21E6A09817F6 | — | 未登记变更目的 |
| app/web/e2e/t057-doc-exchange.spec.ts | 已提交且未修改 | 3403 | 99B9205546AF28C5C7E0C6B7BDC885AF05A717E8E3C3DB1410A31BBA21634BF2 | — | 未登记变更目的 |
| app/web/e2e/t058-doc-pdf.spec.ts | 已提交且未修改 | 3528 | 4D1DE8011CBAF4E224525320E959C261659C6F583F30BE0416A87E683A3A5B16 | — | 未登记变更目的 |
| app/web/e2e/t059-tables-core.spec.ts | 已提交且未修改 | 5164 | 9B5F45188AEEF2911D992F42730BD31A83FE1C443A400A681E3D21566FC5EF45 | — | 未登记变更目的 |
| app/web/e2e/t060-table-leases.spec.ts | 已提交且未修改 | 7255 | AEF0FE8E494F63C263713C99078CFA46D0A65FE7C211F7B0A8032D1FF1D96607 | — | 未登记变更目的 |
| app/web/e2e/t061-fields-numeric.spec.ts | 已提交且未修改 | 8314 | 8737C79AEBA18BA61C708DA46934C40F12BE9BF8BBC1533C10E6E86AEF39198E | — | 未登记变更目的 |
| app/web/e2e/t062-table-temporal-select.spec.ts | 已提交且未修改 | 10698 | CD55A5B0050B52CCDE4FA70F1EF00032FD51FB9FB216B19E8DDFCAE3A85DF0D5 | — | 未登记变更目的 |
| app/web/e2e/t063-table-refs-system.spec.ts | 已提交且未修改 | 8648 | 13F7157A29F0BCC0A031C4D82BA51EE1FA7319C02FC2F4AF655DF47F4D8B20AE | — | 未登记变更目的 |
| app/web/e2e/t064-table-constraints-sensitive.spec.ts | 已提交且未修改 | 10533 | E77ECCFA527D99F8899C2228598B7242D8887074801EC3E6069449906980BE92 | — | 未登记变更目的 |
| app/web/e2e/t065-virtual-grid.spec.ts | 已提交且未修改 | 16750 | B6FB523897BE8FB47FF4F15A9604E363B7CCBA525C7846B0F3157FA8210B4A44 | — | 未登记变更目的 |
| app/web/e2e/t066-grid-clipboard-undo.spec.ts | 已提交且未修改 | 22510 | 04CA1ACE546D7F055721E15FC0ACBC100E49EAE6586CCE371D210534C7BD46B1 | — | 未登记变更目的 |
| app/web/e2e/t067-grid-ops-format-summary.spec.ts | 已提交且未修改 | 33411 | CFF440CF23150C14DF122674CD84B724D81ED3994D6362D360112CAEAD4538D2 | — | 未登记变更目的 |
| app/web/e2e/t068-record-detail-links.spec.ts | 已提交且未修改 | 14056 | 62DD66343C2623B64E4C803D1442CF05A27BB7B81636067DD0CC42307243794F | — | 未登记变更目的 |
| app/web/e2e/t069-filter-sort-group-paste.spec.ts | 已提交且未修改 | 23892 | FF621E2461F26C1878119AF14171C2759367FB32476F68AA6CD776EFCD6233C6 | — | 未登记变更目的 |
| app/web/e2e/t070-batch-update-jobs.spec.ts | 已提交且未修改 | 22251 | E6AD0E4EF81A41AB3AFF70BA598E62E768E1CD7D2FDBBD3C6C7EC798C429283C | — | 未登记变更目的 |
| app/web/e2e/t071-saved-views.spec.ts | 已提交且未修改 | 26772 | 1F09AB5C4D376456AB710167558B00BE5246B259688FD5AF2C69F713130050E7 | — | 未登记变更目的 |
| app/web/e2e/t072-kanban-view.spec.ts | 已提交且未修改 | 21450 | E713FD5D4A644D112920C80F71588F1EAA9AEBA730C4E3BF7D5CB0DB03D82D4F | — | 未登记变更目的 |
| app/web/e2e/t073-calendar-view.spec.ts | 已提交且未修改 | 24507 | 24C6D887FFA9656E7C461BF58A6FE3887F063CFED0AE83B9B3C18CD40ADF215C | — | 未登记变更目的 |
| app/web/e2e/t074-gallery-form-views.spec.ts | 已提交且未修改 | 27031 | 4D69E16628348494B29406A694DA55D942C28C19B1E5A99669A42523ADF71627 | — | 未登记变更目的 |
| app/web/e2e/t075-cross-table-relations.spec.ts | 已提交且未修改 | 20029 | A205074D3776F5B7CBD4F72EADE078F851C7F87368342C3B4E5EF767C815015E | — | 未登记变更目的 |
| app/web/e2e/t076-lookup-rollup.spec.ts | 已提交且未修改 | 23338 | 8D13CBD059F1CB7C4D915EDBEBC75721430CEA0B98B33D6AFA350C307BC73982 | — | 未登记变更目的 |
| app/web/e2e/t077-formula-editor.spec.ts | 已提交且未修改 | 13241 | 9EF7C53C8E3609A8AFECA49E648C0C1CCEE945B64470C1C529E02F59577C8AB1 | — | 未登记变更目的 |
| app/web/e2e/t078-formula-eval-ui.spec.ts | 已提交且未修改 | 26426 | E768D22B77451E70EEBE777A7D3A893427559B098882C725EFE444F352A111CB | — | 未登记变更目的 |
| app/web/e2e/t079-recalc-recovery-deps.spec.ts | 已提交且未修改 | 31588 | FE12C0AD17ACAD57905E369D7E36C6CF6C31B8F4D51695022FB36732555D4D54 | — | 未登记变更目的 |
| app/web/e2e/t080-doc-table-refs.spec.ts | 已提交且未修改 | 20294 | 165E2D7212371992C3C5388DBE05E2EAB0BF7B60EE7F669BDB79583BE17D5503 | — | 未登记变更目的 |
| app/web/e2e/t082-workbooks-core.spec.ts | 已提交且未修改 | 6548 | 19C6A7931E251A197AE0FED86B4C2D6F19A274B164445D1D938302DFDCB15E4C | — | 未登记变更目的 |
| app/web/e2e/t083-workbook-sheets.spec.ts | 已提交且未修改 | 5441 | 9E1BA2EAC2457661500AB17D9CAE3C4501050212DF87F52811FDF9727510B3C2 | — | 未登记变更目的 |
| app/web/e2e/t084-workbook-edit-ops.spec.ts | 已提交且未修改 | 5057 | B68B976564C35EC23C823D0C9F72C950170B160712014AF82C4122D7A5FBB9ED | — | 未登记变更目的 |
| app/web/e2e/t085-workbook-format-protect.spec.ts | 已提交且未修改 | 4919 | 484C594ABC17244D0274690808B9AE07288384C70B568BBCCF8DD454AA2145F3 | — | 未登记变更目的 |
| app/web/e2e/t086-workbook-refs-deps.spec.ts | 已提交且未修改 | 4710 | C4F0FAA66568BEA6BE9EA0FB8354B4491B480897CED6CEDD1B05C62FB9DC556B | — | 未登记变更目的 |
| app/web/e2e/t087-workbook-cond-stats.spec.ts | 已提交且未修改 | 4005 | F07820F47483219B50D3B509B78208B7B2B96474BA9F9C723341815103858F2A | — | 未登记变更目的 |
| app/web/e2e/t088-workbook-lookup-dynarray.spec.ts | 已提交且未修改 | 3933 | 1A001006DF220C2B9C2B965EFC369D65F5E519E7741C676FD05FF1CB3EEE164D | — | 未登记变更目的 |
| app/web/e2e/t089-workbook-text-date.spec.ts | 已提交且未修改 | 4036 | 19E4AB3DBD2D483220C3765F9B657B80475D5731E68EF2B06A7B15C19E0FEA7C | — | 未登记变更目的 |
| app/web/e2e/t090-workbook-financial-let.spec.ts | 已提交且未修改 | 3832 | 1495A7B816D458C2B160D55EFD6C34050B27177F409F538F6D5E9A30C997813E | — | 未登记变更目的 |
| app/web/e2e/t091-workbook-charts-images.spec.ts | 已提交且未修改 | 4944 | 8D7CAE1DAD0823365200E6106A3EFF7349DADB8AD09CE7263A0F06139AFE322D | — | 未登记变更目的 |
| app/web/e2e/t092-workbook-pivots.spec.ts | 已提交且未修改 | 4836 | 720B71919A6886C87479ACEA52E41B1D31D8F0B5578DD80436652D3B2DB7471E | — | 未登记变更目的 |
| app/web/e2e/t093-workbook-print-refs.spec.ts | 已提交且未修改 | 4286 | 4D4096CD35303C0C78D7483EECA5A0159A4593E9B86D7624AB75A490BD816665 | — | 未登记变更目的 |
| app/web/e2e/t094-workbook-csv.spec.ts | 已提交且未修改 | 4289 | 31675E7418CC1902C2FBE47E45EADB8307FB2C3568D9932BBC3E9DD30A27ACEF | — | 未登记变更目的 |
| app/web/e2e/t095-workbook-xlsx-inspect.spec.ts | 已提交且未修改 | 8209 | F9AAFFE7649AFE653FBA6A67A6B9459481E5DE95047CFDFFF0F555D336121920 | — | 未登记变更目的 |
| app/web/e2e/t096-workbook-xlsx-roundtrip.spec.ts | 已提交且未修改 | 6859 | 0BD8A84C771BD05AF31552588B4864F90711D1A21E1E968FDA49244C1B0D17CC | — | 未登记变更目的 |
| app/web/e2e/t097-workbook-bg-jobs.spec.ts | 已提交且未修改 | 5379 | DCC6538FFC7BCD58F5BF950C5603F63107F967B41FF90683519E25EDDC8D2310 | — | 未登记变更目的 |
| app/web/e2e/t098-exchange-paths.spec.ts | 已提交且未修改 | 6688 | 69DC5C0A97A1B7E1E7F5BBAD699FDCC8ACD20C1030B8F5F8D03E6D2571A27491 | — | 未登记变更目的 |
| app/web/e2e/t099-import-infer.spec.ts | 已提交且未修改 | 3948 | 22F027AD3AA19952ED9A9E1CDE99FA75FB46EBCDB89ACBCDF609CDD91E17BA8C | — | 未登记变更目的 |
| app/web/e2e/t100-import-plan.spec.ts | 已提交且未修改 | 4266 | 4331200C497106D39171342E37AC9AF514BFEED4017D1B55F1D1B912F624D4BF | — | 未登记变更目的 |
| app/web/e2e/t101-import-publish.spec.ts | 已提交且未修改 | 3842 | 79F1DBB7F074D27574F127A8A48C5AEE71ACF6AA27A1238A3587EFEEADCE665E | — | 未登记变更目的 |
| app/web/e2e/t102-export-linkage.spec.ts | 已提交且未修改 | 4144 | 9A57DA146C55DF213421B5CAF6D3D46BDA6DE0E7466BB94D069E5E1431177A74 | — | 未登记变更目的 |
| app/web/e2e/t104-search.spec.ts | 已提交且未修改 | 5201 | 1ED9A7A57E7B85CF63B030F8942E97437BF98B7613E2CFCB6635CF2E50C4749A | — | 未登记变更目的 |
| app/web/e2e/t105-home-integration.spec.ts | 已提交且未修改 | 7430 | 4F68ECD1A38B8900AB2C0AA4DB9C69682DBA89B9477BF5D4495E4995FB3B284E | — | 未登记变更目的 |
| app/web/e2e/t106-templates-copy.spec.ts | 已提交且未修改 | 4401 | 0192BF8369286D7A6FF60A6C2D5E84496DF88D87E0F117FF859971668EFFDF44 | — | 未登记变更目的 |
| app/web/e2e/t110-ai-models.spec.ts | 已提交且未修改 | 8692 | 94F262984615CDAEF6A927EB6042D0AB10B14CB013F98425A8208FEF16FEBC9E | — | 未登记变更目的 |
| app/web/e2e/t111-model-probes.spec.ts | 已提交且未修改 | 13569 | 430014B4246EE83E24B68F91625315C9EF6C74A5D4DB69B42B6D57C56E1741A6 | — | 未登记变更目的 |
| app/web/e2e/t114-ai-sidebar.spec.ts | 已提交且未修改 | 15139 | 2E4EBAAE1C1A23E01BA66D8712D732BEC0585BF52B82468D0D41F5D0E3B3E498 | — | 未登记变更目的 |
| app/web/e2e/t118-change-plans.spec.ts | 已提交且未修改 | 22343 | A8DF06C4957AD7B5B6607E269AB975BFFF57DB14018DE902C2487DC1E6ECE576 | — | 未登记变更目的 |
| app/web/e2e/t119-approvals.spec.ts | ?? | 19640 | ABEE897C53DDBF3017BA02E23FEE55D32836A9ED2C8734AD310F1D01492ADF20 | T119 | T119: bilingual Playwright + axe-core full-stack E2E suite |
| app/web/e2e/t120-preauth-policy.spec.ts | ?? | 14707 | 1C902791B0ADF91F0C0116239EABC01E1DFE7EB3C45E80B08EB2447234FF1E61 | T120 | T120: hermetic bilingual Playwright + axe-core E2E suite |
| app/web/e2e/t121-execution-and-browser-agent.spec.ts | ?? | 21278 | 5E9F536B0F1E45DC1DC3C96C909640D436BC642BE491672EA6FC1A85F76F14F8 | T121 | T121: hermetic 3-context bilingual Playwright + axe-core E2E with real Browser Agent |
| app/web/e2e/t122-ai-project-planning.spec.ts | ?? | 12090 | E41C0AFBCB1DB503ADE26F6CDCA828EF6445770A969AF8A0D415E5422142436D | T122 | T122: hermetic bilingual Playwright + axe-core E2E suite |
| app/web/e2e/t123-ai-documents.spec.ts | ?? | 15318 | 8A2D0FBDE935D2C1F80091A17064D7104F97D38BDBDD2F4D4DBDEFDF22348568 | T123 | T123: hermetic bilingual Playwright + axe-core E2E suite |
| app/web/e2e/t124-ai-table-blueprints.spec.ts | ?? | 13029 | EFF2140F9B957BD1A777790C1C5C4FCBBC385F2161AAE848F1B82BFE9FB9A442 | T124 | T124: hermetic bilingual Playwright + axe-core E2E suite |
| app/web/e2e/t125-ai-table-ops.spec.ts | ?? | 16649 | 156BDE18C982B1896195C578304371771382F5C9D3321F97FD1EBD4278E5A3DA | T125 | T125: hermetic bilingual Playwright + axe-core E2E suite |
| app/web/e2e/t126-ai-autofill.spec.ts | ?? | 15868 | 1A264D58DF5E855AAA6CB51B591050C57FA36E9ED11B96881557F862A4721C1C | T126 | T126: hermetic bilingual Playwright + axe-core E2E suite |
| app/web/e2e/t127-ai-workbooks.spec.ts | ?? | 13820 | 160648ED7E8A0F40B946DD78A62621BB779090FCDB4DB42132085E14EE84B4C3 | T127 | T127: hermetic bilingual Playwright + axe-core E2E suite |
| app/web/e2e/t128-ai-insights-and-planner.spec.ts | ?? | 12081 | EE546B91C5C91B084499387E4912E02C14DE51EAA7AC6BACE85AFA3B8E83A488 | T128 | T128: hermetic bilingual Playwright + axe-core E2E suite |
| app/web/e2e/t136-oauth-consent.spec.ts | ?? | 14530 | 5C8EE822A807EF6A2159D53BA3AF258D27D36A32C6862BCF53754D1F1CDD1557 | T136 | T136: hermetic bilingual Playwright + axe-core OAuth consent E2E |
| app/web/index.html | 已提交且未修改 | 295 | 84FB9C7ADA293A9804B5DA4791A6241C26E8EB405A99C2B39F69233E39307CA4 | — | 未登记变更目的 |
| app/web/package-lock.json | 已提交且未修改 | 54085 | 756D6AF6F5E069441230B9657727781EE01293C1FD6D6E9C2E94925282520F07 | — | 未登记变更目的 |
| app/web/package.json | 已提交且未修改 | 969 | A73697239C76AFB0C7A7596BD49087DAF5EAA33B152E591441ACE7A8C346E2B3 | — | 未登记变更目的 |
| app/web/playwright.config.ts | 已提交且未修改 | 562 | 327C597AADE5E4AA9D3495FE07A3F7DD029D555E7AA2BBDAAB830EED0E87B0F6 | — | 未登记变更目的 |
| app/web/public/nookrel_domain.wasm | 已提交且未修改 | 509288 | E1FAC2741397000A07136D1E251B5B94250AC6D5EA5303244DC0DCF794F135D4 | — | 未登记变更目的 |
| app/web/src/App.svelte | M | 8476 | 9BA39755895BD8968059D2EFFA7CEBC5347ED4CF345B38BB6985915FB9B494FA | T136 | T136: lazy-mount OAuthConsentView on /oauth/authorize preserving query params |
| app/web/src/activity/ActivityView.svelte | M | 8936 | 12650ED904049C55F19368DEAC99FC0E59492DC8885630DCF96ACFF2757F05E3 | T121 | T121: open AI run details/restore from consolidated activity batch |
| app/web/src/ai/AiAutofillPanel.svelte | ?? | 24861 | 3AA6FD60311551EF9B41A4580D6DCB750F5A0084C6764A96447B120F9113392F | T126 | T126: lazy-loaded bilingual AI auto-fill config, run & cell state panel |
| app/web/src/ai/AiChangePlanDrawer.svelte | M | 60099 | 5BCAD243CF15B4675A1099A2EF8C2BFDC834B77FB7E9E40EF6E3CD6BB824F06A | T121 | T121: execute approved plan & open AiRunStatusDrawer |
| app/web/src/ai/AiDocToolsPanel.svelte | ?? | 13138 | 782E4835362BE85C711A23C6840CCB9790507FF1D1664623F06EC25F9A90381E | T123 | T123: lazy-loaded bilingual AI document actions & report freshness panel |
| app/web/src/ai/AiHomeSummaryCard.svelte | ?? | 11388 | 24DD045669AF00218D0C48954DC5EFBE2448A9B0B1A4F12B59560245C9F927FC | T128 | T128: lazy-loaded bilingual Project Home AI summary module card |
| app/web/src/ai/AiPreAuthPolicyPanel.svelte | ?? | 27848 | 809D10BC64F7A5D95235B4462E59F60683AFFEE962907A344A778502BA03BF3D | T120 | T120: lazy-loaded bilingual project-admin pre-authorization management panel |
| app/web/src/ai/AiProgressInsightsPanel.svelte | ?? | 13571 | 6EA6AF55CBE1947B246E733352641F7F98BC5721392FDBB3F97023EE27596A02 | T128 | T128: lazy-loaded bilingual Progress weekly report & risk analysis panel |
| app/web/src/ai/AiProjectPlannerModal.svelte | ?? | 24758 | 2D0FDFBFD2B6B0127A1A4707ECCB78BC7E50806ED0EF6379AA06BCB056B29EF4 | T128 | T128: extend planner modal for consolidated 6-resource workspace planning |
| app/web/src/ai/AiRunStatusDrawer.svelte | ?? | 20785 | B70F8FCCE18BCFBE2D861640449470B0CDF71AFEF00EA58E72125FDD37CB20EB | T121 | T121: lazy-loaded bilingual AI run status drawer (8 states, provenance, readback, cancel/retry/restore) |
| app/web/src/ai/AiSidebar.svelte | M | 29152 | 6E83A91AD2D57EF033BCFBE20C06AEF21EC8C574BA14E57D6EB2A9E5638D286C | T123 | T123: save session as document (publish preview) action |
| app/web/src/ai/AiTableBlueprintModal.svelte | ?? | 10840 | B3DF1E6183F258EA8E2A6864B66F7C520635862C8F6620B061010A8FBF174C56 | T124 | T124: lazy-loaded bilingual AI table blueprint creation modal |
| app/web/src/ai/AiTableOpsPanel.svelte | ?? | 31366 | 5AEFCEF426E0213E701CAF866DF084BF9194111C99ECF67E2F5EE77C6AF8110E | T125 | T125: lazy-loaded bilingual AI query & batch update panel |
| app/web/src/ai/AiWorkbookOpsPanel.svelte | ?? | 23628 | 1E7C839C28A301A89D513B249A267131BC264ECA410300DA56E1E8262F191A17 | T127 | T127: lazy-loaded bilingual AI workbook operations panel |
| app/web/src/ai/ProjectAiConfigPanel.svelte | M | 22219 | FA223898AD1EDB979E60DC4999AA87DFB4A5D8DEDF60268E3B715FFA99A52B5E | T120 | T120: mount lazy-loaded AiPreAuthPolicyPanel |
| app/web/src/ai/TableSampleRecordsDrawer.svelte | ?? | 6546 | 3E3A88FCE476AEDC87FCE6DC3C1D736557918BE05345FDF58579F567E32B7E64 | T124 | T124: lazy-loaded isolated sample-records drawer (list/promote/delete) |
| app/web/src/ai/approvalHelpers.test.ts | ?? | 4105 | F28A5235B491662C32BBE8DE4670AC211C8DEF699534BC3AA89025AC6C3ADF4B | T119 | T119: Vitest unit tests for approval helpers |
| app/web/src/ai/approvalHelpers.ts | ?? | 4511 | 3E2B225C5675625DB9235EA932A8769B3B38F7AF02F739A934D4CA64D9AD2A8C | T119 | T119: approval UI state helpers |
| app/web/src/ai/autofillHelpers.test.ts | ?? | 3596 | 2A109FCE3E837232A04DB65E2A54EC9C9FAD8E3121EE38B645B0D70AA48C5DBB | T126 | T126: Vitest unit tests for autofill helpers |
| app/web/src/ai/autofillHelpers.ts | ?? | 7122 | 67AEAF7499D9BE68D06523695DAA6C790A660AFAF01286F277DBF63C7C285889 | T126 | T126: AI autofill UI helpers |
| app/web/src/ai/docAiHelpers.test.ts | ?? | 2949 | 56223EA0D9DE9A48737C4F86107BD6B5CCB2426DBB417C82DAE20B7CA29C42D8 | T123 | T123: Vitest unit tests for doc AI helpers |
| app/web/src/ai/docAiHelpers.ts | ?? | 4430 | E3A1D6F696F4C399E50C9F15647D9D5A04667FB0F2381B7DA8B7E58017E51721 | T123 | T123: AI document UI helpers |
| app/web/src/ai/executionHelpers.test.ts | ?? | 4155 | FE567D1A2D7000D3D4F0D0A6255874B9B9450260F3BC8A2250BC6D04A14EE337 | T121 | T121: Vitest unit tests for run status helpers |
| app/web/src/ai/executionHelpers.ts | ?? | 6679 | E25B44E7A10AC9D72DAC0A100B069D9C441EC96543BBF6040C1E978BFF9BCFCB | T121 | T121: run status UI helpers |
| app/web/src/ai/insightsHelpers.test.ts | ?? | 3754 | 75DA86E998EAE260F3A594EB2E2FB90B821287DBE4E9948042901E6E7249DB12 | T128 | T128: Vitest unit tests for insights helpers |
| app/web/src/ai/insightsHelpers.ts | ?? | 7621 | A3F058DF1B4482E79458B05EE0280B9EB7E03F8EBAE933949F143D1FBF41858C | T128 | T128: AI insights UI helpers |
| app/web/src/ai/planningHelpers.test.ts | ?? | 2628 | AD336550D2E9FA90A7731BC26F2C2FE9AFF9FAA00044C5905C80DC16A8CFEE67 | T122 | T122: Vitest unit tests for planning helpers |
| app/web/src/ai/planningHelpers.ts | ?? | 3301 | 9F8170184A4BE27DCC84A9ECB07978E7E3865B8F387F22968C9E15915F359DA7 | T122 | T122: AI project planning UI helpers |
| app/web/src/ai/policyHelpers.test.ts | ?? | 5851 | DE5FA7C7C31A800ACA279B72BCC291C586C44288EB79A514847040C57D3148A7 | T120 | T120: Vitest unit tests for policy helpers |
| app/web/src/ai/policyHelpers.ts | ?? | 9054 | 2DA9F1F4F03A411B9D9D8E39F2679CD4860506446CBA3D85266908D37159198A | T120 | T120: policy UI helpers & numeric input coercion |
| app/web/src/ai/tableBlueprintHelpers.test.ts | ?? | 3101 | D843079CEE4C0B8752D3E406334CA174D694B9A3F3726107C871A72DF1D3060D | T124 | T124: Vitest unit tests for blueprint helpers |
| app/web/src/ai/tableBlueprintHelpers.ts | ?? | 5301 | 0920DD247F01286A67A0199AB3811CBC37F24171A3CCEC9E9892EE69821C9A59 | T124 | T124: AI table blueprint UI helpers |
| app/web/src/ai/tableOpsHelpers.test.ts | ?? | 4906 | E2982ED9332B2259D75645DB4658ED5D4D9010CC41CE46A0A2BC11D967EFBCBA | T125 | T125: Vitest unit tests for table ops helpers |
| app/web/src/ai/tableOpsHelpers.ts | ?? | 9409 | EDF74DD6CDE708D8513B952D90D99F110EF9B6AB88F8936A7437A0BCC0C883A8 | T125 | T125: AI table ops UI helpers |
| app/web/src/ai/workbookOpsHelpers.test.ts | ?? | 3005 | 1022DBFB2DEAE2E14CAFBC908632C723F3EA9389C1FF5C44B9A07C1624585AC4 | T127 | T127: Vitest unit tests for workbook ops helpers |
| app/web/src/ai/workbookOpsHelpers.ts | ?? | 8624 | 0751728242C6234745C729352FE6820AF25A7129B4D1DD02B0474AC2C2B98FF5 | T127 | T127: AI workbook ops UI helpers |
| app/web/src/api/client.ts | M | 2606 | F30D360959D8804BB4DF237D723DA40EE46F16C1722232918C83B03C7011701F | T136 | T136: OAuth consent API client helpers |
| app/web/src/auth/AccountSecurityPanel.svelte | 已提交且未修改 | 12744 | 389A72F24C49E535659E66C81B57F73A8085B0C5FAD58D048C8DCD2E07C377CB | — | 未登记变更目的 |
| app/web/src/auth/AuthFlow.svelte | 已提交且未修改 | 15557 | C6456CE35D25B8DF7CC50749E970ECE068FB6827143E2E2BEE62B6CBC5301A4E | — | 未登记变更目的 |
| app/web/src/contracts/types.ts | 已提交且未修改 | 724 | 8B6BED230E5D9895A9D6DFDBD68C6CF369D1B903D1F6D6D69636967CF6910104 | — | 未登记变更目的 |
| app/web/src/docs/DocTableRefsPanel.svelte | 已提交且未修改 | 27457 | 117202B2FBD054EBEBD9107DAB72EBF7A0A2039D4CFA948B585A2A66C3330C59 | — | 未登记变更目的 |
| app/web/src/docs/DocsWorkspace.svelte | M | 49678 | 7E29C8851945FE5226F5251C1C785673818716DECF7403EFC929AACF73275692 | T123 | T123: mount lazy-loaded AiDocToolsPanel and report freshness warnings |
| app/web/src/docs/ProseMirrorEditor.svelte | 已提交且未修改 | 31863 | 419021DC11C58648034B8BE4168637D9659D8CF6B0241DE7EFB2A99E42E2FBD6 | — | 未登记变更目的 |
| app/web/src/drafts/DraftTestPage.svelte | 已提交且未修改 | 3933 | E0B6122AD16B080E3095719397780211BBAD837D481C733ED9D656F1439DECC0 | — | 未登记变更目的 |
| app/web/src/drafts/draftStore.test.ts | 已提交且未修改 | 3918 | 7DD864C0DB0505D20169018E557DAFF42CF6095584ADF10386BEB281A0C87739 | — | 未登记变更目的 |
| app/web/src/drafts/draftStore.ts | 已提交且未修改 | 4431 | 42BCE8C0E2C1454AA373BE701105FA0D6DCF42B6CFAE8ED84FFA66A3195B461C | — | 未登记变更目的 |
| app/web/src/files/FileCenterView.svelte | 已提交且未修改 | 46818 | 18F75154BEA1ED403273C15E91D52724CB3C67204C05F48A4D21EC1A72D88032 | — | 未登记变更目的 |
| app/web/src/i18n/feature.ts | 已提交且未修改 | 1357 | C4DDD443A1D5A5704D6BC545CBD666A8E445D71FC3E122230B6C321C62E05042 | — | 未登记变更目的 |
| app/web/src/i18n/index.test.ts | 已提交且未修改 | 2337 | FE19FA9C3AF35D8786753C489A34CA3E995B8BA4B26EC5EDCF8DDE360ABEADE6 | — | 未登记变更目的 |
| app/web/src/i18n/index.ts | 已提交且未修改 | 4028 | ABD5288E9184EEA5B818C2114984636A6998EFB3D2BAE42D8311300DB0BA9509 | — | 未登记变更目的 |
| app/web/src/i18n/locales/en.json | M | 89056 | 0777A5D8D8DDD6798EB564D941D2071ED5903CC88896B07956114301390B13D6 | T136 | T136: en OAuth consent strings |
| app/web/src/i18n/locales/zh-CN.json | M | 89236 | 27EA658F07613490915AD814023EA730D8A7EBF0D45A082FE2A56D4130E5EB83 | T136 | T136: zh-CN OAuth consent strings |
| app/web/src/i18n/modules/docs-en.json | 已提交且未修改 | 6666 | 3498717D3C576CC958A904E450090215D6B639559CDFA248970EE56E9FD14E21 | — | 未登记变更目的 |
| app/web/src/i18n/modules/docs-zh-CN.json | 已提交且未修改 | 6723 | D368DEFF23D060DC374CD49EA1934B9E1E7EE6AF8E015A97996F4B1E678154F8 | — | 未登记变更目的 |
| app/web/src/i18n/modules/tables-en.json | 已提交且未修改 | 38979 | AFDEAB93C917BFA7089F6226B940ED3D2100CD035F6F585F90F397B757D45D8F | — | 未登记变更目的 |
| app/web/src/i18n/modules/tables-zh-CN.json | 已提交且未修改 | 39352 | 621EF9FEAA688E860CA6D3BEA9507F6D508685FE04593482486483D2918A6295 | — | 未登记变更目的 |
| app/web/src/i18n/modules/workbooks-en.json | 已提交且未修改 | 7418 | C2A265989481EAF2F1F364E318B29056A926E9D791E106E6A16CC6FEF613CADF | — | 未登记变更目的 |
| app/web/src/i18n/modules/workbooks-zh-CN.json | 已提交且未修改 | 7687 | 3A60AB854A6BDF2CC45438CAB461C79FEEE45E4D8905E4399AEDBB6360A3A0D4 | — | 未登记变更目的 |
| app/web/src/main.ts | 已提交且未修改 | 235 | A2C2B41A97441673F8BA77B96AF0D4C9DBB8A3FA60E7B8C75EC586EBD8C8AF0E | — | 未登记变更目的 |
| app/web/src/mine/MineView.svelte | M | 22247 | CD15D6D2CA45448FF8FF0F9DEDA89144E57F547EF127A279680F550A78545E45 | T121 | T121: run status entry integration |
| app/web/src/oauth/OAuthConsentView.svelte | ?? | 15225 | 20014E222A4DD0E1EB0B0BE3C7468D8EA9A516D627A027FCE12F081540B28AA9 | T136 | T136: lazy-loaded bilingual /oauth/authorize consent page |
| app/web/src/oauth/oauthConsentHelpers.test.ts | ?? | 5009 | 8DC47A9223881AA5D367AF22AB86A049FF157F2D85C614585F1323F812E67855 | T136 | T136: Vitest unit tests for OAuth consent helpers |
| app/web/src/oauth/oauthConsentHelpers.ts | ?? | 5740 | 378650ABA23E27FE5C3522D3333A01A7B727EECC5CE8E4A371DF884567B5FAFE | T136 | T136: OAuth consent UI helpers |
| app/web/src/progress/ProgressView.svelte | M | 13694 | 31DD8BFDC2B229058DD23BE11F4E3293A4A7140B1E37536A47ABA963E8473D61 | T128 | T128: wire lazy-loaded AiProgressInsightsPanel |
| app/web/src/projects/HomeModuleBody.svelte | M | 18975 | 590611219355EE2F6CA6C1B1741C379CA9DC6C716F27E1DC339B532239E36ECE | — | 未登记变更目的 |
| app/web/src/projects/ProjectHome.svelte | M | 29250 | 317BA2201FB0EDD04ECFE486D0D27397D51A09DA063984D3A74C8AE54BEE5F5C | T128 | T128: wire lazy-loaded AiHomeSummaryCard into ai_summary module |
| app/web/src/projects/ProjectsView.svelte | M | 23067 | 22359150E0A26F19AA34BEBF1252A2324AE630B53528294E28F8ADB702C610F6 | T122 | T122: lazy-load AI project planning modal button & navigation |
| app/web/src/search/GlobalSearchPanel.svelte | 已提交且未修改 | 10213 | 4373491E514D71548D270E71E10E2930A13F7AA5C7FEE4CEFB6A483CBCA5AF08 | — | 未登记变更目的 |
| app/web/src/settings/AiModelsPanel.svelte | 已提交且未修改 | 28790 | E66ADFAB46D96E25B22E0EDC01A9789857C2152F5B49C88C2CCEA077168AF296 | — | 未登记变更目的 |
| app/web/src/settings/SettingsPage.svelte | 已提交且未修改 | 19361 | EB1754AEB400072435E5E15EB8EEFACE1AA79790D5478EEF274B91D526EC075C | — | 未登记变更目的 |
| app/web/src/shell/AppShell.svelte | M | 37284 | F84A180395ABA6C153BDC97C6259416E6061E149877C1EF7D98BB3759EEC5943 | T119 | T119: ai_pending_approval notification display and click-through navigation |
| app/web/src/shell/QuickCreatePanel.svelte | 已提交且未修改 | 6808 | 27A8B8798C52B4F19180CF3ED5A150711DE7D6385695B8F120CCD7485DCDC89B | — | 未登记变更目的 |
| app/web/src/styles/tokens.css | 已提交且未修改 | 5644 | DFC2A0014F7C0D2E010314EDABF8258BA166B65731E40AE83A5056BA2709A642 | — | 未登记变更目的 |
| app/web/src/tables/BatchUpdateModal.svelte | 已提交且未修改 | 26278 | 7708274F26F3D92410A43FE47E9ADCD7D5DC46A009F192ACA006CD28FEA2DEB4 | — | 未登记变更目的 |
| app/web/src/tables/CalendarView.svelte | 已提交且未修改 | 32285 | 52EC77928495BFDD4BCE9BC704315873C5CBBE4F076379637158F86D746ED2F8 | — | 未登记变更目的 |
| app/web/src/tables/FilterSortGroupBar.svelte | 已提交且未修改 | 36272 | BA4EE5843CFB86C628B6EEEA60E95E54D741CE2268E60FCCB3A1C30F115F348A | — | 未登记变更目的 |
| app/web/src/tables/FormView.svelte | 已提交且未修改 | 14204 | D5FE2F4576236FE424A6E3A8991BE69AEC42859838F883F5F07477304C2C0AA7 | — | 未登记变更目的 |
| app/web/src/tables/FormulaEditorModal.svelte | 已提交且未修改 | 35451 | F1255A30DB122652FC0B0DEB22AB8889637D88360D035C711A2C792B5226D3DA | — | 未登记变更目的 |
| app/web/src/tables/GalleryView.svelte | 已提交且未修改 | 9479 | AFE23926C58FC42B83F20D176C1498E41378C05DCBC85398947AEA4142663055 | — | 未登记变更目的 |
| app/web/src/tables/KanbanView.svelte | 已提交且未修改 | 15612 | 8A79B45FBBD498D4EA19A4BF42A7071F47DAD718FE164040AA6C4C4E2C35B8DE | — | 未登记变更目的 |
| app/web/src/tables/RecordDetailDrawer.svelte | 已提交且未修改 | 49909 | D4D6C5681721AA10EABA4106AE4ED9AC7082069F4428AD6D38B60DBADA06A25A | — | 未登记变更目的 |
| app/web/src/tables/SavedViewsBar.svelte | 已提交且未修改 | 13687 | D1CF75EC12A20748623936455EB4EBCA029449BA82AEC3CA773AE4C99DBF3CC7 | — | 未登记变更目的 |
| app/web/src/tables/TablesWorkspace.svelte | M | 218520 | 3000E412EC2946B2E84B771417C8E18A679E51E380A24905964CB3130C500057 | T126 | T126: mount lazy-loaded AiAutofillPanel |
| app/web/src/tables/VirtualTableGrid.svelte | 已提交且未修改 | 151284 | 3A9DFA55B4FFC100AE7AC8BFB49590DFE34A57C7FA8FE26C8BF9201DDC131720 | — | 未登记变更目的 |
| app/web/src/tables/derivedFormat.test.ts | 已提交且未修改 | 5910 | 6B4838BC9FA4D508F3A150659E1895A17EE0508020886DBC31D3822F589AD4B6 | — | 未登记变更目的 |
| app/web/src/tables/derivedFormat.ts | 已提交且未修改 | 5841 | 42A7E073154B1A84D66F0E3143D5B19A14788A9A60EBFCC435D65D042C6BB3C0 | — | 未登记变更目的 |
| app/web/src/tables/pageCache.test.ts | 已提交且未修改 | 2581 | CEECF6BCC362A8A8660248E5FB06BE034F8D5FC43E677C4BAFE50E77C342FC01 | — | 未登记变更目的 |
| app/web/src/tables/pageCache.ts | 已提交且未修改 | 1148 | 17AB2AD61AB5DCB9ABD3CFE6A0A993513B5ADD3D3C9A70C6C7EFB5C545061532 | — | 未登记变更目的 |
| app/web/src/tables/types.ts | 已提交且未修改 | 12234 | 5C69BCD0B3F7470F601B2E6D9A9BDE9923340DEBAC099E4FCD236AE3133B498B | — | 未登记变更目的 |
| app/web/src/tasks/TasksWorkspace.svelte | 已提交且未修改 | 64875 | 3FE92FDF1FB983F888A3D569F110C73A007654604E32FD2F97BB1A1B641B8041 | — | 未登记变更目的 |
| app/web/src/ui/CommentThread.svelte | 已提交且未修改 | 9844 | 06B7B0B29C87880A95A2CCFC33A397960B1FD18C87A1B9D3415B9D64FA6B39EE | — | 未登记变更目的 |
| app/web/src/ui/ViewStateBanner.svelte | 已提交且未修改 | 1744 | CDCF70EBD2645E5D545B03156F78DE55E40E8C0892911810A84507749A919AD7 | — | 未登记变更目的 |
| app/web/src/ui/eventStream.ts | 已提交且未修改 | 3113 | AFD042136CE927BC416BAB6DEA8F2F76630AACDEB7885BAB163082A43DEC78D2 | — | 未登记变更目的 |
| app/web/src/ui/requestGuard.test.ts | 已提交且未修改 | 3026 | CA2EA850F2638D84B63586EE85B57ABD710B54AB03FE0D4470B753026C06A163 | — | 未登记变更目的 |
| app/web/src/ui/requestGuard.ts | 已提交且未修改 | 3460 | BFBC0C2D07F7BF007B04724CDA891460C2B6B044FD0B75655913FFD2203544A5 | — | 未登记变更目的 |
| app/web/src/vite-env.d.ts | 已提交且未修改 | 38 | 65996936FBB042915F7B74A200FCDDE7E410F32A669B1AB9597CFAA4B0FADDB5 | — | 未登记变更目的 |
| app/web/src/workbooks/WorkbookChartsPanel.svelte | 已提交且未修改 | 9921 | 1362C9DE5C689F4551535F41EDED6C83B95346F99754A39AA280E003ECF1E709 | — | 未登记变更目的 |
| app/web/src/workbooks/WorkbookEditor.svelte | M | 84024 | B6458E91DC0834FF66FA4D35DDD68086847E589852184C1578D8A4A7CEC72070 | T127 | T127: mount lazy-loaded AiWorkbookOpsPanel |
| app/web/src/workbooks/WorkbookPivotPanel.svelte | 已提交且未修改 | 6219 | 31014DB183F1EB61BDC82F4D3A61130A227656B99D6F68146F9BD62875D3F870 | — | 未登记变更目的 |
| app/web/src/workbooks/csvPreview.worker.ts | 已提交且未修改 | 2734 | 43CBB6F0370DE734487BC72C3AEA0E685544A9A7C304EFA56BD86281E86A6D86 | — | 未登记变更目的 |
| app/web/src/workbooks/workbookCalc.worker.ts | 已提交且未修改 | 2494 | A5B3B6D0A4DAAC41F38C56C7FD427565D4FD2200D243474E14EEF895AA3CDF60 | — | 未登记变更目的 |
| app/web/src/workbooks/workbookWasm.test.ts | 已提交且未修改 | 14250 | 455B0D74F8F62B87B3D289D6953464396341DDC7D3890205B1E8EAA8048972DC | — | 未登记变更目的 |
| app/web/svelte.config.js | 已提交且未修改 | 116 | 27B75E5640BB04CBBBDD131C7D7D0B27189D69080430F35D0EE9DAAD9CE99930 | — | 未登记变更目的 |
| app/web/tsconfig.json | 已提交且未修改 | 885 | C1E1388515163ECBD3FC021110A4AA0D38B4FF66AAEE45350C26D930A7862420 | — | 未登记变更目的 |
| app/web/vite.config.ts | 已提交且未修改 | 556 | 8AEF5798A9AB686FDA4AF8B69354CC58123462DE0263CA700C4EA1E2E591DFB8 | — | 未登记变更目的 |
| tools/clients/nk-mcp-client.mjs | ?? | 120666 | E136CCC1EEF61DC3651B251EBE706BFE09DB806A484681860E036865651D3220 | T138 | T138/EC-16+EC-17: add --verify-t138 45-tool dual-channel parity & official SDK verifier |
| tools/clients/nk-mcp-client.test.mjs | ?? | 57777 | 902889A496202C12F395FD8504CF3E98A8DAA286B2C8C29DD7440B6119446EB1 | T138 | T138: add T138 dual-channel parity mock tests |
| tools/clients/nk-rest-client.mjs | ?? | 105583 | 3B745D58006A586FBA6CBC1CD04DDDA709488B4B9E39D598835CBBA2E305C41F | T134 | T134/EC-16: add T134 methods & --verify-t134 live verification suite |
| tools/clients/nk-rest-client.test.mjs | ?? | 47193 | 1D29FCD88D34F441FBD7C8F7457D063FD1BD131B638CF5B70BCB8B3CB927186F | T134 | T134/EC-16: add T134 client contract & redaction tests |
| tools/feature-probes.json | 已提交且未修改 | 7029 | F86C3B7ADEC0ABBF8488BFE1B41F78A9C1996D7C97221B11CABF7CC746531884 | — | 未登记变更目的 |
| tools/nk-arch-fetch.mjs | 已提交且未修改 | 28005 | C50990731D6AC0B2120347044B6DFDCB713DD056880C42F8C6EFBF1ED3E8AF78 | T003 | 注册表与官方资料取证：fetch、sync、compare |
| tools/nk-arch-lib.mjs | 已提交且未修改 | 41452 | 8794C65A218C0AAEE489476C5CEE2E1F62335B7C0E59D885C2AA08352EF42115 | T003 | 架构与依赖决策核对：领域逐字比对、单体边界、依赖登记、快照一致性、许可族、商业边界、字体、SQLite、MCP、分发、双语规范与关联条款落点 |
| tools/nk-arch.mjs | 已提交且未修改 | 18655 | 4B97E6EFF1787FA88D18F6ED9BF933CFAB62CBCBDA57C02958783CF7497901EC | T003 | 决策记录的 check、render 与 verify：生成可读决策记录并从磁盘复核 |
| tools/nk-baseline.mjs | 已提交且未修改 | 2580 | 8BC41A9F43DAF1AAE0963427748EA58696BFEF3B4B5E77F8AF5A4581896575A8 | T001 | 基线核验：摘要、16 节、195 任务行、A01 至 A28 |
| tools/nk-build-wasm.mjs | 已提交且未修改 | 6284 | DDAC84707FE5500333BB98C7B838B21E037E3042168093F78E8BEA63B185377F | — | 未登记变更目的 |
| tools/nk-ci.mjs | 已提交且未修改 | 3888 | DB961E17F1E33CD1A3C56A1F3DDA84B37463141347602B34E79991EA78BBEF65 | — | 未登记变更目的 |
| tools/nk-conditions.mjs | 已提交且未修改 | 46023 | EFC2EDF0C0BC91011543B9A232220606ABC8C7F85A927E2A808EB6DA1E9629FC | T004 | 外部条件与预算登记的核对、渲染、复核、到期核对与不含秘密的扫描：类别齐全、五项内容、任务编号、状态与验证记录、预检事实、条款原文与落点、费用覆盖、容量阈值、服务配额与 T003 一致 |
| tools/nk-contract-check.mjs | 已提交且未修改 | 3230 | 8F938F13708B40246112B12FD9E0285C4F1B224DA6E94E69CA8AC3F6E8DF0FD1 | — | 未登记变更目的 |
| tools/nk-excel-ref-gen.ps1 | 已提交且未修改 | 32501 | 99F747B513B4DA2FF1D51CCB7D6AA1B4802514C2357B40432EA382ED27219B73 | — | 未登记变更目的 |
| tools/nk-excel-ref-verify.mjs | 已提交且未修改 | 9446 | 89405D4DBDAE8DA723EA1BE8744C0EC10DC59A84CC5A9B95D996FEA09C254A75 | — | 未登记变更目的 |
| tools/nk-gate.mjs | 已提交且未修改 | 4836 | 70B1D4EA5929B4EA81DD0C8E9CE1431A21E0768C3D3D1A2E15C9D1B08EE3BB26 | — | 未登记变更目的 |
| tools/nk-handoff.mjs | 已提交且未修改 | 23379 | 6F2F8B64F083F836196A6943D443A0FC1E51C6C0E25E2B63935C7E45462C5E19 | T003 | 交接文件写入与核验（会话计划第 3 节）；T002 登记之后建立，在此补记 |
| tools/nk-i18n-check.mjs | 已提交且未修改 | 7535 | 565C6EE523D6D7E081948A2C471775C0E0EA68B7BF1F0B11AC8AB59AEA065DCF | — | 未登记变更目的 |
| tools/nk-ledger.mjs | 已提交且未修改 | 19675 | 86B362716F88F7FC9806F2341A385D393A88AE8DFE1F1D6DB8F2C4413B0290D0 | T002 | 实施台账：导出读取与汇总函数供追踪表生成证据列，写入口径不变 |
| tools/nk-lib.mjs | 已提交且未修改 | 13392 | 7C1028694EF83B5BE42F311835CC5DDCF471C8A5B974E58CE908A1D2554996C2 | T001 | 基线、摘要、时间、锁状态、原子创建/替换/归档与互斥区、工作区摘要 |
| tools/nk-license-check.mjs | 已提交且未修改 | 7334 | F1E2AFBE22008BCE801CBFD7F88B7050B5D8EBE283F100961C8D9383488412B7 | — | 未登记变更目的 |
| tools/nk-lock.mjs | 已提交且未修改 | 10006 | 06A18DA4AA6C21D5AD1BCE7CA612328D2C40A47698FBBDC74092E04203766AF0 | T001 | 唯一执行锁：取得、核验、续期、心跳、换项、接管、释放 |
| tools/nk-precompress-web.mjs | 已提交且未修改 | 3621 | E243D601B42F93CDFFF6EE4145E3BA05ED59242E1AA788AB6DF35C04C195CA3F | — | 未登记变更目的 |
| tools/nk-remote-e2e.mjs | 已提交且未修改 | 9469 | 2332E61C150A273136538B4866B975AAA02173122A503484BEC28EA46FC61C89 | — | 未登记变更目的 |
| tools/nk-remote-rust-test.mjs | 已提交且未修改 | 3297 | E289876E9EBBDA27E73DB7EAAFF57634E243486E1FE7781F5731059E5C7B16DF | — | 未登记变更目的 |
| tools/nk-secret-scan.mjs | 已提交且未修改 | 3268 | CC8B26331090535434918833674001A37FFDF3A5EC7AAF5E9020A3347A66FE75 | — | 未登记变更目的 |
| tools/nk-t096-excel-roundtrip.ps1 | 已提交且未修改 | 9035 | F622E95A20B80FA9D1512358F0E3A9B0DEE36EE58967687AED465739272D5264 | — | 未登记变更目的 |
| tools/nk-t096-roundtrip.mjs | 已提交且未修改 | 10061 | CE4D75C6C1C0E30A176F481245816D5434FA91232575F65BE2C5A7D1CB9A6549 | — | 未登记变更目的 |
| tools/nk-trace.mjs | 已提交且未修改 | 25941 | 8A0624BA6034EA5D3BCD82E883F14805D3F2A53C55B668AAAE0E57E49569BB3D | T002 | 需求追踪表核对与生成：PRD 切块、追踪行解析、零孤项零冲突核对、指定核对、语言登记、render 与 verify |
| tools/nk-workspace-check.mjs | 已提交且未修改 | 4445 | 9DD90886464E85FCDF8C9340CA7F8D10CFDD712A5B9A752D8369E74A81776975 | — | 未登记变更目的 |
| tools/test/arch-fetch-negatives.mjs | 已提交且未修改 | 6100 | 2E86CCDDA6C8A7C7F5AF3CDD19F612777F0A35B7A136AC8853A94A7D5EBAA03D | T003 | 抓取工具反例：查询失败不写快照并非零退出、compare 报出四类差异（需联网，只读公开元数据） |
| tools/test/arch-negatives.mjs | 已提交且未修改 | 16932 | 387DF37AD4059FBDC5AA8C51F6D875A9821530E3B2C4FB39F31E83ABEAE78F8E | T003 | 架构核对反例 48 类，在隔离副本上运行 |
| tools/test/conditions-negatives.mjs | 已提交且未修改 | 23185 | 295323DA84D3DC532B4C2B279097A7CEB51005748D8D0FC32A1F7EAFAF82D0C9 | T004 | 外部条件登记反例 63 类，在隔离副本上运行 |
| tools/test/gate-child.mjs | 已提交且未修改 | 658 | 18D64AAE79B682F53A18DE374148FF2B128B2C0AD2043575369E86F4F218D5AF | T001 | 并发闸门子进程 |
| tools/test/gate-negatives.mjs | 已提交且未修改 | 5574 | 1B84C5F65575429EA16770BDB5C9DC30FF56B6C4CBE41448031FD62B11A82FCF | — | 未登记变更目的 |
| tools/test/handoff.test.mjs | 已提交且未修改 | 9745 | 6C98222CAD82C763FDD466769D268FCC57C2868CC74232B39787C372C2EF0E05 | T003 | 交接工具协议测试 2 项，协议测试合计 12 项；在此补记 |
| tools/test/protocol.test.mjs | 已提交且未修改 | 23913 | 5631A95D2EF6A87209A3B355A7079BC7DD0267A731F57D2AAAFAC12D04363DD0 | T001 | T001 执行协议测试 10 项 |
| tools/test/t005-negatives.mjs | 已提交且未修改 | 6419 | FB85219588F5E767DF5849E656CB856BFFCCAEC64BA0A538B6E2DE70CF7C91E3 | — | 未登记变更目的 |
| tools/test/takeover-repro.mjs | 已提交且未修改 | 3280 | 66BCDE63DE6EB9F1168346CABFA904F6FED52F96E34F94EE7EABDC859CEC4C6D | T001 | 并发接管复现脚本 |
| tools/test/trace-negatives.mjs | 已提交且未修改 | 12072 | 906E20096ADE6879B5DE80712D6BCC93D7A4E1D258B2ADB7F92E06EDB9A7A320 | T002 | 追踪表核对器反例：隔离副本上 26 例偏差均被识别，恢复后通过 |
| tools/trace/i18n-surfaces.txt | 已提交且未修改 | 8838 | 6A2870D0598EA86716A8739B889F2F5B7CB65EAC7723C87FB31C83F9B4BBF3AA | T002 | PRD 2.3 语言与区域登记：表面 21、选择顺序 13、数据不变量 10 |
| tools/trace/requirements.txt | 已提交且未修改 | 142054 | 89479C280245ED691D2970A7CD17437C76D41B0EE8FC62E63DA5DD4FCE705D72 | T002 | 追踪表源：822 条追踪行，覆盖 346 个承载要求的 PRD 条款块 |

记录文件分别校验（内容随执行变化，不进入工作区摘要）：

- **执行锁**：持有中：NK-H-AGY-20261216-S06-02，任务 T138 尝试 1，心跳 2026-12-16T09:40:04.069Z
- **台账**：Nookrel-Progress.md：24F86256599B6392852F39DAEFA22D1E30794B26F33BF101C5D51F69961E1D76，记录 770 条，末条 REC-T138-0770
- **追踪表**：Nookrel-Traceability.md：253652 字节，SHA-256 5C59C59A8306BD3F93142934F7E4C2849817C938A680C58E2B00A7FCEBBBEF8C；verify 退出 0
- **证据目录**：evidence/baseline-2026-12-13/：874 个文件，索引摘要 72AEE4E63596532874612C2D73E28EE47380D1E0BAE2CD32CDAC6A1C6EB1BD54

现有架构决策、接口契约、迁移与兼容限制：

- 【权限矩阵】1) 人类成员（root_admin/project_admin/editor/viewer）：审批人须对目标项目具备实时写权限（viewer/项目外 403 APPROVER_WRITE_PERMISSION_REQUIRED），有权人类可确认本人发起的内置 AI 计划；仅人类 project_admin/root_admin 可新建或撤销低风险预授权（editor/viewer/Agent 403 PROJECT_ADMIN_REQUIRED）；OAuth 2.1 /api/v1/oauth/authorize/decision 仅限已登录人类并强制 CSRF（Agent 会话 403）。2) 网页浏览器 Agent（account_kind='agent'）：全局受 browser_agent_write_gate 中间件约束，未获批直接业务写入拒绝 403 AGENT_APPROVAL_REQUIRED 并审计；直接写入预授权强制校验 max_per_run 与滑窗 max_cumulative 累计额度并事务内扣减；禁止自批或代批任何计划/建项请求（403 AGENT_SELF_APPROVAL_FORBIDDEN）；禁止直接执行批次恢复（agent.restore_denied）；动态记录独立归属 canonical agent_uid + actor_kind='agent' + channel='browser_agent'。3) REST 独立密钥（TokenChannel::Rest，nka_rest_*）：仅限 /api/v1/ext/**，跨通道凭据（MCP/OAuth nko_at_ 与 nko_rt_/Cookie/模型密钥）均拒 403 CHANNEL_MISMATCH + 审计；强制分类授权且 explicit_deny_actions 优先；未授权项目统一 404 零存在性泄露；can_create_project 独立于项目编辑权且必须经有权人类确认，确认不勾选加入时 Agent 对新项目零访问；批量修改按实际 ops.len() 核对 max_per_run/max_cumulative，单次审批事务内原子消费防并发重放；原始文件下载带 X-Content-Type-Options: nosniff。4) MCP 专用令牌（TokenChannel::Mcp，nka_mcp_*，independent_service）：仅限同端口 /mcp，采用 rmcp 3.13.0 真实 wire 模型，未授权工具动态隐藏于 tools/list 且直调拒绝并记 mcp.tool_denied 审计，SSE 断连自动取消在途探测。5) MCP OAuth 2.1 用户委托（nko_at_*，user_delegated）：强制 RFC 8707 resource 受众绑定、PKCE S256、字节级精确 redirect_uri、RFC 8414 token_endpoint_auth_methods_supported=["none"]、注册与换票复核 active+mcp_enabled=1、刷新轮换与重放吊销整族（保留既有手动 revoke_reason），实时权限上限覆盖 allow_export、目标项目分类权限与 can_create_project 交集，授权人降权/撤权立即生效。6) 生产加固：WebState.allow_test_fault_injection 默认 false，生产入口自动剥离测试故障注入字段与 mock_outputs，MCP 工具模式与 REST /autofill/run 彻底禁止外部注入 mock_outputs；AiAutofillService 接入 AiRuntimeService 真实模型出站策略与错误记录。
- 【通道对照（PRD §11.2 全 7 组，REST /api/v1/ext/** <-> MCP /mcp 共用 ExternalOpsService）】1) 网关与诊断：REST GET /api/v1/openapi.json（71/71 路由与 utoipa::ToSchema 契约 1:1 对齐）, /ext/meta, /ext/result-refs/{uid} <-> MCP initialize (legacy <=2025-11-25, header 2026-07-28), tools/list (双语+游标分页), 6 个诊断/元工具（含 nookrel.diag.progress_probe 流式 progress+cancel）与 nookrel.result_refs.get。2) 项目与搜索（6 工具）：REST /ext/projects[/{p}][/{progress,activity}], /ext/projects/creation-requests, /ext/search <-> MCP nookrel.projects.{list,get,request_create,progress,activity}, nookrel.search.query。3) 普通任务与评论（7 工具，接单/交付留待 T140–T142）：REST /ext/projects/{p}/tasks[/{t}][/complete|/comments] <-> MCP nookrel.tasks.{list,get,create,update,complete}, nookrel.tasks.comments.{list,create}（两通道均对指派给 Agent 的任务拒绝普通完成 409 AGENT_TASK_REQUIRES_DELIVERY_FLOW）。4) 文档（7 工具）：REST /ext/projects/{p}/docs[/{d}][/{blocks,local-edit,diff-preview,versions}] <-> MCP nookrel.docs.{list,get,read_blocks,create,local_edit,diff_preview,versions}。5) 结构化数据表（15 工具）：REST /ext/projects/{p}/tables... <-> MCP nookrel.tables.{list,create,schema.get,fields.create,fields.update,views.list,views.create,formulas.validate,formulas.set,relations.create,records.query,records.aggregate,records.batch,autofill.run,export}（敏感列裁剪 1:1 一致，autofill.run 模式严禁 mock_outputs）。6) 工作簿（14 工具，100% 无网页会话）：REST /ext/projects/{p}/workbooks... <-> MCP nookrel.workbooks.{list,create,sheets.list,sheets.create,ranges.read,ranges.write,ranges.append,ranges.format,ranges.formula,recalc,verify,versions.list,versions.save,export}（导出 XLSX 与 REST 字节一致并经 Excel 16.0 实测重算可编辑）。7) 文件与执行恢复（7+9 工具）：REST /ext/projects/{p}/files... & /ai/{change-plans,approvals,runs,resources/.../versions} <-> MCP nookrel.files.{list,versions,upload.create,upload.chunk,upload.complete,download,parse_status} 及 nookrel.plans.{create,submit}, nookrel.approvals.get, nookrel.runs.{get,cancel,retry,request_restore}, nookrel.resources.versions（恢复请求 direct_mutation_performed=false，绝不绕过人工审批）。共 71 个 MCP 工具，双语说明与错误跨语言保持名称/schema/错误码/审计标识稳定。
- 【工具与依赖版本】nookrel 0.1.0；Rust 1.100.1；SQLite Migration V045–V057（app/Cargo.lock 未变，离线构建通过）；rmcp = "=3.13.0"（default-features=false，真实 rmcp::model::* wire 类型，同端口零第二监听端口，零 chrono）；OpenAPI 3.1.0 + utoipa::ToSchema 契约检验；官方开源 @modelcontextprotocol/sdk@1.32.2（MIT，EC-17/EC-18）；Node v24.23.0（远端）/ v24.12.0（本机）；Microsoft Excel 16.0.20625.20206（EC-10）；首屏 Web index-DIsIPEVq.js.br = 24,888 B <= 30,720 B（embedded 240/240 与 generated_assets.rs 精确一致）。
- 【审查加固记录（Session 06 Audit Hardening）】修复全部 P0/P1/P2 审查项：Browser Agent 直接写预授权累计额度扣减、剥离生产 HTTP 故障注入/mock_outputs 与 MCP mock_outputs 字段、OAuth user_delegated 实时 allow_export/目标项目分类/can_create_project 交集上限与活跃态校验及 revoke_reason 保留、REST/MCP 批量预授权按实际件数扣减与单次审批原子消费、nko_at_/nko_rt_ 访问 REST 返回 403 CHANNEL_MISMATCH、AiAutofillService 接入 AiRuntimeService、rmcp::model::* 真实 wire 序列化、OpenAPI 71/71 路由与 utoipa 契约测试（t138_audit_hardening.rs）、下载 nosniff 头与 MCP SSE 断连取消、前端 AiProjectPlannerModal 模板双语键修复、AiHomeSummaryCard/AiDocToolsPanel/AiProgressInsightsPanel 切换项目/文档状态重置、App.svelte/OAuthConsentView 动态路由加载与错误实时双语化及 MineView/TablesWorkspace 无障碍细节，全部经 158 套件 Rust + 204/204 官方 SDK 实机 + 11/11 全栈双语 Playwright+axe E2E 复验通过。

## 验证

| 测试入口 | 命令 | 预期 |
| --- | --- | --- |
| 远端全量 Rust 回归（158 套件 / 228 测试，含审查加固套件） | `node tools/nk-remote-rust-test.mjs --out-dir .nk-work/S06-audit --tag s06-audit --fmt` | fmt=OK, clippy -D warnings 0 警告, 158 套件 228/228 通过, 0 失败 0 忽略, Cargo.lock 未变 |
| 全量会话 06 双语 Playwright+axe E2E（11/11 套件）与前端检查 | `node tools/nk-remote-e2e.mjs --with-backend（t119–t128 + t136 分 3 批 --workers=1）` | svelte-check 0 错 0 警, Vitest 17/61 通过, index-DIsIPEVq.js.br = 24,888 B <= 30,720 B, 11/11 E2E 0 axe 违规 |
| 独立 REST & MCP 客户端契约单测 | `node --test tools/clients/nk-mcp-client.test.mjs tools/clients/nk-rest-client.test.mjs` | 5/5 PASS, 零明文凭据 |
| EC-16/EC-17/EC-18 官方 SDK 实时双通道对照（加固后生产二进制） | `node tools/clients/nk-mcp-client.mjs --verify-t135/--verify-t136/--verify-t137/--verify-t138 --use-sdk` | 204/204 实测全绿（T135 90/90, T136 28/28, T137 29/29, T138 57/57），单端口 [8080]，零网页会话，零密钥泄露 |
| 统一 17 项 CI 门禁与追踪/条件/交接核验 | `node tools/nk-ci.mjs --task T138 && node tools/nk-handoff.mjs verify && node tools/nk-conditions.mjs verify` | 17/17 PASS, 0 跳过, 0 孤项, 0 凭据命中 |

- **环境版本**：Node v24.12.0，win32 x64
- 本机控制端：Windows x64, Node v24.12.0, Microsoft Excel 16.0.20625.20206（EC-10）
- 远端隔离构建与测试机：debian@51.161.87.152（ns573869, Debian 13 x86_64, Rust 1.100.1, Node v24.23.0, Docker）；测试用临时容器、网络与目录均已清理

数据集：

- 全合成项目/角色/资产与供应商表/工作簿/文档/文件样本；零真实用户数据；零生产外发

预期与实测：

- 【运行批次（T119–T138 全部 20 项连续通过 REC-T119-0671 至 REC-T138-0770，并完成全量深度审查加固与回归复验）】
- T119–T128（REC-T119-0675..REC-T128-0720，V045–V054）：审批引擎、四级裁决与预授权、8 状态运行与网页 Agent 写入门禁、AI 项目规划、AI 文档块级编辑与来源刷新、AI 建表蓝图与示例隔离、AI 查询聚合与人工值保护、AI 自动填充列、AI 工作簿操作与后台重算、项目主页 AI 摘要/进展周报/风险分析/六类整合规划全部通过，并经加固后 11/11 全栈双语 Playwright+axe E2E（zh-CN/en/390x844，0 违规）全量复验。
- T129–T134（REC-T129-0725..REC-T134-0750，V055–V056）：REST v1 网关 + OpenAPI 3.1.0（71/71 路由与 utoipa 契约一致）+ 项目/搜索/进展/动态/Agent 独立建项 + 任务/评论/块级文档 + 结构化表与敏感列裁剪 + 无网页会话工作簿（Excel 16.0 实机重算通过）+ 文件分片上传/撤权拦截与执行恢复；EC-16 独立客户端实测全绿。
- T135–T138（REC-T135-0755..REC-T138-0770，V057）：同端口 rmcp 3.13.0 真实 wire 模型 Streamable HTTP /mcp + 完整 OAuth 2.1/PKCE/RFC 9728/8414/8707/7009 与双语同意页 + 全 71 个 MCP 工具与 REST 1:1 同权对齐；加固后生产二进制经 EC-17/EC-18 官方 @modelcontextprotocol/sdk@1.32.2 实机 204/204 PASS（T135 90/90、T136 28/28、T137 29/29、T138 57/57）+ EC-10 Microsoft Excel 16.0 MCP 导出 XLSX 实机重算往返通过。
- 终版回归汇总（.nk-work/S06-audit/）：Rust 158 套件 / 228 测试 0 警告全绿（含 t138_audit_hardening.rs），Web svelte-check 0/0 + Vitest 17/61 + index-DIsIPEVq.js.br = 24,888 B <= 30,720 B + embedded 240/240 精确一致 + 11/11 E2E 0 axe + 客户端单测 5/5 + nk-ci 17/17 + 全仓 secret-scan 0 命中。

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
- evidence/baseline-2026-12-13/T054/：5 个文件
- evidence/baseline-2026-12-13/T055/：5 个文件
- evidence/baseline-2026-12-13/T056/：5 个文件
- evidence/baseline-2026-12-13/T057/：5 个文件
- evidence/baseline-2026-12-13/T058/：5 个文件
- evidence/baseline-2026-12-13/T059/：5 个文件
- evidence/baseline-2026-12-13/T060/：5 个文件
- evidence/baseline-2026-12-13/T061/：5 个文件
- evidence/baseline-2026-12-13/T062/：5 个文件
- evidence/baseline-2026-12-13/T063/：5 个文件
- evidence/baseline-2026-12-13/T064/：5 个文件
- evidence/baseline-2026-12-13/T065/：5 个文件
- evidence/baseline-2026-12-13/T066/：5 个文件
- evidence/baseline-2026-12-13/T067/：5 个文件
- evidence/baseline-2026-12-13/T068/：5 个文件
- evidence/baseline-2026-12-13/T069/：5 个文件
- evidence/baseline-2026-12-13/T070/：5 个文件
- evidence/baseline-2026-12-13/T071/：5 个文件
- evidence/baseline-2026-12-13/T072/：5 个文件
- evidence/baseline-2026-12-13/T073/：5 个文件
- evidence/baseline-2026-12-13/T074/：5 个文件
- evidence/baseline-2026-12-13/T075/：5 个文件
- evidence/baseline-2026-12-13/T076/：5 个文件
- evidence/baseline-2026-12-13/T077/：5 个文件
- evidence/baseline-2026-12-13/T078/：5 个文件
- evidence/baseline-2026-12-13/T079/：5 个文件
- evidence/baseline-2026-12-13/T080/：5 个文件
- evidence/baseline-2026-12-13/T081/：6 个文件
- evidence/baseline-2026-12-13/T082/：8 个文件
- evidence/baseline-2026-12-13/T083/：6 个文件
- evidence/baseline-2026-12-13/T084/：6 个文件
- evidence/baseline-2026-12-13/T085/：6 个文件
- evidence/baseline-2026-12-13/T086/：7 个文件
- evidence/baseline-2026-12-13/T087/：7 个文件
- evidence/baseline-2026-12-13/T088/：7 个文件
- evidence/baseline-2026-12-13/T089/：7 个文件
- evidence/baseline-2026-12-13/T090/：7 个文件
- evidence/baseline-2026-12-13/T091/：6 个文件
- evidence/baseline-2026-12-13/T092/：6 个文件
- evidence/baseline-2026-12-13/T093/：6 个文件
- evidence/baseline-2026-12-13/T094/：6 个文件
- evidence/baseline-2026-12-13/T095/：6 个文件
- evidence/baseline-2026-12-13/T096/：8 个文件
- evidence/baseline-2026-12-13/T097/：6 个文件
- evidence/baseline-2026-12-13/T098/：5 个文件
- evidence/baseline-2026-12-13/T099/：5 个文件
- evidence/baseline-2026-12-13/T100/：5 个文件
- evidence/baseline-2026-12-13/T101/：5 个文件
- evidence/baseline-2026-12-13/T102/：5 个文件
- evidence/baseline-2026-12-13/T103/：3 个文件
- evidence/baseline-2026-12-13/T104/：5 个文件
- evidence/baseline-2026-12-13/T105/：5 个文件
- evidence/baseline-2026-12-13/T106/：5 个文件
- evidence/baseline-2026-12-13/T107/：3 个文件
- evidence/baseline-2026-12-13/T108/：3 个文件
- evidence/baseline-2026-12-13/T109/：3 个文件
- evidence/baseline-2026-12-13/T110/：5 个文件
- evidence/baseline-2026-12-13/T111/：5 个文件
- evidence/baseline-2026-12-13/T112/：3 个文件
- evidence/baseline-2026-12-13/T113/：3 个文件
- evidence/baseline-2026-12-13/T114/：5 个文件
- evidence/baseline-2026-12-13/T115/：3 个文件
- evidence/baseline-2026-12-13/T116/：3 个文件
- evidence/baseline-2026-12-13/T117/：3 个文件
- evidence/baseline-2026-12-13/T118/：5 个文件
- evidence/baseline-2026-12-13/T119/：7 个文件
- evidence/baseline-2026-12-13/T120/：7 个文件
- evidence/baseline-2026-12-13/T121/：7 个文件
- evidence/baseline-2026-12-13/T122/：7 个文件
- evidence/baseline-2026-12-13/T123/：7 个文件
- evidence/baseline-2026-12-13/T124/：7 个文件
- evidence/baseline-2026-12-13/T125/：7 个文件
- evidence/baseline-2026-12-13/T126/：7 个文件
- evidence/baseline-2026-12-13/T127/：7 个文件
- evidence/baseline-2026-12-13/T128/：7 个文件
- evidence/baseline-2026-12-13/T129/：4 个文件
- evidence/baseline-2026-12-13/T130/：4 个文件
- evidence/baseline-2026-12-13/T131/：4 个文件
- evidence/baseline-2026-12-13/T132/：4 个文件
- evidence/baseline-2026-12-13/T133/：6 个文件
- evidence/baseline-2026-12-13/T134/：4 个文件
- evidence/baseline-2026-12-13/T135/：4 个文件
- evidence/baseline-2026-12-13/T136/：8 个文件
- evidence/baseline-2026-12-13/T137/：4 个文件
- evidence/baseline-2026-12-13/T138/：5 个文件
总索引摘要 72AEE4E63596532874612C2D73E28EE47380D1E0BAE2CD32CDAC6A1C6EB1BD54（874 个文件，8766636 字节）。

- **锁归档（governance，另计）**：19 个文件，摘要 6F791C9C4A97C1F67FFAE860F8783F54E6719F460F5F052B362E7B1B95486CC1
- **最新失败**：无

必须重跑的回归范围：

- 会话 07 启动前须执行 node tools/nk-handoff.mjs verify、node tools/nk-ledger.mjs verify、node tools/nk-trace.mjs verify 与 node tools/nk-gate.mjs --task T139
- T140–T142 接入 Agent 接单、进度、成果提交与审核后须复验 REST/MCP 双通道与 T119/T121 写入审批与成果审核分离边界
- T145 接入自动化与触发器后须补验 T126 自动填充的新增记录、指定输入变更与定时触发及删列依赖检查

- **双语与部署覆盖**：会话 06 全部 20 项任务（T119–T138）100% 顺序通过并完成深度对抗审查、全部 P0/P1/P2 修复与全量复验；T001–T138 连续通过 138/138 项；SQLite 迁移至 V057；158 套件 / 228 项 Rust 测试（fmt/clippy -D warnings 0 警告）全绿；Web svelte-check 0/0、Vitest 17/61、首屏 index-DIsIPEVq.js.br = 24,888 B <= 30,720 B、embedded 240/240 精确一致；全 11 项会话 06 双语 Playwright+axe-core E2E（zh-CN & en、桌面及 390x844 窄屏）0 违规全绿；官方 @modelcontextprotocol/sdk@1.32.2（MIT）实机 204/204 检查全绿；EC-10 Microsoft Excel 16.0 对 REST（T133）与 MCP（T138）导出 XLSX 实机重算往返通过；nk-ci 17/17 全绿；全仓 secret-scan 0 命中。

## 外部状态

| 项目 | 状态 |
| --- | --- |
| 服务与进程 | 本机与远端 51.161.87.152 均无常驻业务服务进程、无残留测试容器/网络/临时目录、无残留 EXCEL.EXE 进程。 |
| 作业和租约标识 | 审查加固交接锁 NK-H-AGY-20261216-S06-02 在本交接写入并重读核验后立即释放，交接完成后锁状态为 LOCK_FREE。 |
| 已创建资源 | 已落盘 SQLite Migration V045–V057、审批/预授权/运行/项目规划/AI 文档/建表/表操作/自动填充/工作簿/主页摘要与周报/REST v1 网关与 OpenAPI 3.1.0/RMCP 3.13.0 Streamable HTTP 71 工具/OAuth 2.1+PKCE 服务、审查加固补丁与回归套件、懒加载双语前端（embedded 240/240）、EC-16/EC-17/EC-18 独立测试客户端及全部台账/追踪/证据归档。 |
| 已提交副作用 | 仅在本地工作区提交会话 06 代码、审查修复、治理记录与证据并推送至 origin/main；严格止于 T138，未领取 T139，未发布生产，未接触真实用户数据。 |
| 幂等标识 | T121 AI 运行与 T122/T124/T128 规划按 Idempotency-Key 幂等；T126 自动填充按输入 SHA-256 去重；T129–T138 REST/MCP 写操作按 SQLite 幂等表重放（同键异体 409）且单次审批事务内原子消费防并发重放。 |
| 清理范围 | 远端 51.161.87.152 全部 ephemeral 测试容器、临时网络与源码目录已清理（0 残留）；本机 Excel 16.0 COM 临时副本已关闭清理（EXCEL_LEFT=0）。 |
| 暂停或恢复方式 | 会话 06（T119–T138）圆满收官并完成审查加固，无中断作业；会话 07 核验交接后直接从 T139 启动。 |
| 凭据引用（只记引用，不记秘密） | 外部条件 EC-16、EC-17、EC-18 均采用零硬编码凭据与动态合成短期令牌（测试后撤销）；远端构建机凭据仅沿用 EC-01 既有受限路径引用；仓库、客户端、交接与证据经 nk-secret-scan 与 nk-conditions scan 全 0 命中。 |
| 非适用字段及原因 | 无未解阻外部条件（EC-01..EC-18 及 EC-25 全部已具备，共 19/25 项就绪；剩余 6 项缺口均属会话 07/08 到期）。 |

## 待办与风险

待办：

- 【待补验与跨段衔接（会话 06 -> 会话 07，§2.5）】
- T139：补齐 Agent 与 API 管理页（头像、职责、责任人、连接指引、测试、复制配置、默认 90 天有效期、配额、调用记录与转交）及限名单项目成员维护（复验 T024/T129）。
- T140–T142：接通 REST 与 MCP 两通道的 Agent 任务接单、领取/续期/回收、进度/阻塞/取消/审批暂停、成果链接与审核/退回/自动完成，并最终核清 PRD §11.2 全部操作与 T046/T047/T119/T131/T137 关联条款（T131/T137/T138 已严格保留接单与成果边界）。
- T145：补验 T126 自动填充的新增记录、指定输入变更与定时触发，以及将自动化与 AI 输入列登记为删列依赖检查。
- T146：联调通知、个人待审、成果审核、动态、AI 会话与成员离职交接（含复制带真实 AI/自动化配置的项目，复验 T106）。
- T149：在设置与运维入口接入备份与隔离恢复页面。
- T152/T155/T171–T194：后续安全复查、双部署性能基准与候选验收（A01–A28 与 15.2 连续业务样例）。

风险：

- 会话 07/08 待到期外部条件共 6 项（当前均未到期，不阻塞 T139）：EC-19（隔离 Webhook 收发端，执行 Agent 自建，到期 T143）、EC-20（独立备份介质与离线导出位置，用户提供，到期 T148）、EC-21（四类浏览器与移动真机含实际 Safari，用户安排，到期 T153）、EC-22/EC-23/EC-24（单核 1 GiB 无交换空间基线测试机与 512 MiB/256 MiB 挑战/72 小时双部署长测资源，用户提供，到期 T154/T157）。请提前向用户确认 EC-20..EC-24 资源安排以免会话 07/08 阻塞。

下一项所需权限和环境：会话 07（T139–T156）启动仅需既有本地工作区与远端构建机 EC-01（T139–T142 无新外部条件缺口）；T143 需自建回环 Webhook 收发端（EC-19），T148 需用户确认独立备份介质（EC-20），T153 需真机（EC-21），T154 需单核 1 GiB 无交换测试机（EC-22/EC-23）。


## 恢复核验

- Nookrel-Handoff.md（当前唯一交接入口）
- Nookrel-Progress.md（实施台账，末条 REC-T138-0770，770 条记录）
- Nookrel-Traceability.md（需求追踪表，零孤项零冲突）
- app/docs/conditions/T004-外部条件与预算登记.md（外部条件登记，19/25 就绪含 EC-16/17/18）
- evidence/baseline-2026-12-13/T119..T138/（会话 06 全部 20 项任务归档证据）

恢复当前检查项的步骤：

- 只读运行 node tools/nk-lock.mjs status 确认锁状态为 LOCK_FREE
- 运行 node tools/nk-handoff.mjs verify、node tools/nk-ledger.mjs verify、node tools/nk-trace.mjs verify 与 node tools/nk-conditions.mjs verify 核对完整性
- 运行 node tools/nk-gate.mjs --task T139 --mode claim 确认 T001–T138 连续通过且无到期缺失条件
- 使用新会话 07 持有标识原子取得 Nookrel-Execution.lock 并在锁内复核后，按 Nookrel-Session-Plan.md 第 4 节“会话 07 · T139–T156”提示词从 T139 开始顺序执行

连续业务样例：.nk-work/T119/evidence .. .nk-work/T138/evidence（及审查回归日志 .nk-work/S06-audit/ 与归档目录 evidence/baseline-2026-12-13/T119..T138/；T133 与 T138 均含可复核 XLSX 与 Excel 16.0 COM 实测记录；工具客户端见 tools/clients/nk-rest-client.mjs 与 tools/clients/nk-mcp-client.mjs）

机器核对字段（verify 按此比对）：

```json
{
  "generated_at_utc": "2026-12-16T09:40:04.137Z",
  "reason": "会话 06（T119–T138）全量审查加固修复与回归通过，终版交接放行下一段（T139）",
  "snapshot": "evidence/baseline-2026-12-13/handoff/handoff-20261216T094004Z-056.md",
  "session": "会话 06",
  "task": "T138",
  "attempt": 1,
  "status": "通过",
  "contiguous_passed_through": "T138",
  "first_unpassed": "T139",
  "ledger_last_record_id": "REC-T138-0770",
  "ledger_sha256": "24F86256599B6392852F39DAEFA22D1E30794B26F33BF101C5D51F69961E1D76",
  "traceability_sha256": "5C59C59A8306BD3F93142934F7E4C2849817C938A680C58E2B00A7FCEBBBEF8C",
  "trace_verify": true,
  "evidence_digest": "72AEE4E63596532874612C2D73E28EE47380D1E0BAE2CD32CDAC6A1C6EB1BD54",
  "evidence_files": 874,
  "workspace_digest": "3BE410EE7A8716DEC604223AFF8106A71964AD45CB5BEC3E6400009EADCDFDB1",
  "workspace_file_count": 831,
  "git_head": "02cc82ffddd696e3303bcd5c9498a73a569a8b08",
  "dispatch": "接续下一段"
}
```

## 调度结果

| 项目 | 值 |
| --- | --- |
| 调度结果 | 接续下一段 |
| 判断依据 | 会话 06 全部 20 项任务（T119–T138）已按编号严格串行实测通过，并完成全量深度审查与 P0/P1/P2 加固修复及复验：T001–T138 连续通过 138/138 项（REC-T138-0770，770 条台账记录，929 份证据校验一致）；远端全量 Rust 158 套件 / 228 测试（fmt/clippy -D warnings 0 警告，Cargo.lock 未变，含 t138_audit_hardening OpenAPI 71/71 + utoipa 契约与安全加固回归）、Web svelte-check 0/0 + Vitest 17/61 + index-DIsIPEVq.js.br = 24,888 B <= 30,720 B + embedded 240/240 精确一致 + 全 11 项会话 06 双语 Playwright+axe-core E2E 0 违规、EC-16/17/18 官方 @modelcontextprotocol/sdk@1.32.2 实机 204/204 全绿、EC-10 Microsoft Excel 16.0 双通道 XLSX 往返重算及 nk-ci 17/17 门禁全绿，全仓 secret-scan 0 命中。已严格止于 T138，不领取 T139，不发布生产。 |
| 下一次启动 | T139（仅启动相邻下一段：Nookrel-Session-Plan.md 第 4 节“会话 07 · T139–T156”） |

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
| 2026-12-14T23:54:23+08:00 | 会话 03（T054–T080）全部逐项实测通过，按边界止于 T080 并放行下一段（T081），不领取 T081、不发布生产 | evidence/baseline-2026-12-13/handoff/handoff-20261214T155423Z-045.md | REC-T080-0488 | T080 | T080 通过 | 接续下一段 |
| 2026-12-15T00:33:22+08:00 | 会话 03（T054–T080）全面审查修复（4 项 P0 + 12 项 P1 安全与完整性加固）与全量回归通过，完成终版交接并放行 T081 | evidence/baseline-2026-12-13/handoff/handoff-20261214T163322Z-046.md | REC-T080-0488 | T080 | T080 通过 | 接续下一段 |
| 2026-12-15T00:38:09+08:00 | 外部条件 EC-10（Excel 参考环境）在 T081 到期处于缺口状态，待持授权人员确认授权后方可领取 T081，按实施计划第一章与会话计划第 2、3 节停止并交接（等待解阻） | evidence/baseline-2026-12-13/handoff/handoff-20261214T163809Z-047.md | REC-T080-0488 | T080 | T080 通过 | 等待解阻 |
| 2026-12-15T06:42:50+08:00 | 例行更新 | evidence/baseline-2026-12-13/handoff/handoff-20261214T224250Z-048.md | REC-T097-0574 | T097 | T094 通过 | 接续下一段 |
| 2026-12-15T06:43:00+08:00 | 例行更新 | evidence/baseline-2026-12-13/handoff/handoff-20261214T224300Z-049.md | REC-T097-0574 | T097 | T094 通过 | 接续下一段 |
| 2026-12-15T09:32:32+08:00 | 例行更新 | evidence/baseline-2026-12-13/handoff/handoff-20261215T013232Z-050.md | REC-T097-0574 | T097 | T097 通过 | 接续下一段 |
| 2026-12-15T15:55:37+08:00 | T098-T106 contiguous pass; blocked at T107 by EC-11 (Tower read-only access and isolated sample) | evidence/baseline-2026-12-13/handoff/handoff-20261215T075537Z-051.md | REC-T106-0618 | T106 | T106 通过 | 等待解阻 |
| 2026-12-15T17:19:27+08:00 | 例行更新 | evidence/baseline-2026-12-13/handoff/handoff-20261215T091927Z-052.md | REC-T109-0630 | T109 | T109 通过 | 等待解阻 |
| 2026-12-15T23:36:26+08:00 | 例行更新 | evidence/baseline-2026-12-13/handoff/handoff-20261215T153626Z-053.md | REC-T118-0670 | T118 | T118 通过 | 接续下一段 |
| 2026-12-16T00:15:41+08:00 | 例行更新 | evidence/baseline-2026-12-13/handoff/handoff-20261215T161541Z-054.md | REC-T118-0670 | T118 | T118 通过 | 接续下一段 |
| 2026-12-16T13:56:09+08:00 | 会话 06（T119–T138）全部 20 项任务连续通过，止于 T138 交接放行下一段（T139） | evidence/baseline-2026-12-13/handoff/handoff-20261216T055609Z-055.md | REC-T138-0770 | T138 | T138 通过 | 接续下一段 |
| 2026-12-16T17:40:04+08:00 | 会话 06（T119–T138）全量审查加固修复与回归通过，终版交接放行下一段（T139） | evidence/baseline-2026-12-13/handoff/handoff-20261216T094004Z-056.md | REC-T138-0770 | T138 | T138 通过 | 接续下一段 |

