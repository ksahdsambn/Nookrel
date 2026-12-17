# Nookrel 交接记录

生成于 2026-12-18T01:25:51+08:00（UTC 2026-12-17T17:25:51.523Z）。原因：会话 07（T139–T156）全部 18 项任务严格按序独立实测通过（T001–T156 连续通过 156/156 项），并完成 4 路对抗审查与 11 项加固修复及全量回归复验（186 套件 Rust / 8 套双语 E2E / 46 项客户端与压测单测 / 17 项 CI 全绿），按边界止于 T156 终版交接并推送主分支，不启动 T157 长测，不发布生产。本文件是当前唯一入口，历次副本保存在 evidence/baseline-2026-12-13/handoff/。

## 身份与版本

| 项目 | 值 |
| --- | --- |
| 会话号 / 尝试号 | 会话 07 / 当前任务 T156 尝试 1 |
| 时间与时区 | 2026-12-18T01:25:51+08:00；UTC 2026-12-17T17:25:51.523Z |
| 执行者 | unspecified-executor |
| 根路径 | D:/codex/Nookrel |
| 分支 / 提交 | main / 3885ce0a10382588820be8d297e8b62febbb63ed |
| 基线摘要（PRD） | 12F21B9862AB9BB51E3B0C0FC993E642F5C7BC4FB441ACB967C62D30D9663A66 |
| 基线摘要（实施计划） | F3EA38C49BB6D53EEDA9E975DE4087E75FCBF19DCC7D6A3CF83E9398B2C63D78 |
| 基线日期 / 证据目录 | 2026-12-13 / evidence/baseline-2026-12-13/ |
| 当前构建 | nookrel 0.1.0 (Rust 1.100.1, SQLite 3.55.0 Migration V068, rmcp =3.13.0 单端口零 chrono, OpenAPI 3.1.0 与 utoipa 1:1 校验, 78 个 MCP 工具, @modelcontextprotocol/sdk@1.32.2 MIT, Web embedded index-B9aRHBwX.js.br = 25,296 B [冷登录 JS Brotli ~27.2 KB <= 30,720 B, 项目首页 <= 102,400 B], 单容器压缩镜像 amd64 54.94 MiB [T151 回退构建 amd64 54.77 MiB / arm64 54.29 MiB] <= 80 MB) |
| 冻结候选标识 | 无（冻结候选在 T160 建立，尚未到达）；基线 Nookrel-PRD.md (12F21B9862AB9BB51E3B0C0FC993E642F5C7BC4FB441ACB967C62D30D9663A66)、Nookrel-Implementation-Plan.md (F3EA38C49BB6D53EEDA9E975DE4087E75FCBF19DCC7D6A3CF83E9398B2C63D78)、Nookrel-Session-Plan.md (40A37AEC9A0D8B8728C125292E486CA9A122D00ED6B5049C2F262AE57B09EC1B) |

## 进度边界

| 项目 | 值 |
| --- | --- |
| 连续通过至 | T156（共 156 项） |
| 当前编号与状态 | T156：通过（尝试 1） |
| 首个未通过项 | T157 |
| 首个待做动作 | 会话 07（T139–T156）已全部连续通过并完成终版交接核验（严格止于 T156，未启动 T157 长测，未发布生产）。下一会话（会话 08，T157–T160）须先确认并核验 T157 到期的最后 1 项外部条件 EC-24（单核 512 MiB 主机与单核 256 MiB 容器低配挑战环境，提供方：用户），运行 nk-conditions.mjs verify、nk-handoff.mjs verify、nk-ledger.mjs verify、nk-trace.mjs verify 与 nk-gate.mjs --task T157 --mode claim，取得新执行锁后严格按 T157 内部必测顺序（1. 大文件续传与 50MB CSV/20MB XLSX；2. 10万格/1万公式工作簿与异常队列；3. 重算峰值与双低配挑战；4. 原生与容器各 72 小时持续运行）执行至 T160 冻结候选。 |
| 允许的最后编号 | T156 |
| 应使用的提示词 | 同一执行权内继续用 Nookrel-Session-Plan.md 第 4 节“会话 会话 07”提示词（上限 T156）；中断或换执行者后用第 5 节通用续跑提示词 |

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
- T139：通过@1，检查项 3/3 通过
- T140：通过@1，检查项 3/3 通过
- T141：通过@1，检查项 3/3 通过
- T142：通过@1，检查项 3/3 通过
- T143：通过@1，检查项 3/3 通过
- T144：通过@1，检查项 2/2 通过
- T145：通过@1，检查项 2/2 通过
- T146：通过@1，检查项 2/2 通过
- T147：通过@1，检查项 2/2 通过
- T148：通过@1，检查项 2/2 通过
- T149：通过@1，检查项 2/2 通过
- T150：通过@1，检查项 2/2 通过
- T151：通过@1，检查项 3/3 通过
- T152：通过@1，检查项 3/3 通过
- T153：通过@1，检查项 2/2 通过
- T154：通过@1，检查项 2/2 通过
- T155：通过@1，检查项 2/2 通过
- T156：通过@1，检查项 2/2 通过

## 工作区

工作区摘要（排除锁、台账、追踪表、交接、证据、暂存与构建产物）：FD30AECBF54BFB0ADAAA136F070405541F0470BDC4258A7A296BC245C4A95BAB，共 973 个文件。
Git 未提交变化 591 项（本次工作的文件均未提交）。

| 路径 | Git 状态 | 字节 | SHA-256 | 登记任务 | 变更目的 |
| --- | --- | --- | --- | --- | --- |
| .gitignore | M | 205 | 97221B2A742F42B0FF0F67A221557E01CE4B4A7196DF6CE1BB86C2D6689E265D | — | 未登记变更目的 |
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
| app/crates/nookrel-adapters/src/agent_dispatch.rs | ?? | 219234 | 1D16C84CACD22347A416536CB5DF549C625B75EB8631221B91A973D480B06A05 | T142 | T142: deliverable submission, readback verification, pending_review, approve/return without rollback, auto-complete, reviewer takeover |
| app/crates/nookrel-adapters/src/agent_identity.rs | M | 13174 | 5237FFDD10527C293B1E682CF993E56C8EB19D9BE34E8C79BDD3F3C05D2E6144 | T146 | T146: defense-in-depth check blocking un-reconfirmed agent web login |
| app/crates/nookrel-adapters/src/agent_management.rs | ?? | 154528 | 768C002EF5BB3B48CBDF9A4C16FBA174C3A5F5F99319431636B2913B55E300E1 | T146 | T146: expose needs_owner_reconfirmation and explicit reconfirm_service_identity flow |
| app/crates/nookrel-adapters/src/ai_approvals.rs | M | 104975 | EE0710F1C461F85422FC55BEFBAFE68FF6981199290FC96D807D2B0B15771CE9 | T141 | T141: ai_approvals decision transitions waiting_approval dispatches |
| app/crates/nookrel-adapters/src/ai_autofill.rs | M | 85567 | 66ED70D9431B7B7BA692FA2AF697E66EA290BDA554BF35513CD973008DE9A430 | T145 | T145: register AI autofill input columns as field dependencies and complete T126 triggers |
| app/crates/nookrel-adapters/src/ai_change_plans.rs | 已提交且未修改 | 107002 | 1C06C3B35F4643AB7D7E4139BAC16AB36B09930D27989CABF1DE9374FC9E566D | T119 | T119: pub(crate) helpers & repreview supersede of pending approvals |
| app/crates/nookrel-adapters/src/ai_context.rs | 已提交且未修改 | 44038 | 614742949D2D57EF9E7F70E565686BCB15228D33892D7DDD493CF329976DA679 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/ai_documents.rs | 已提交且未修改 | 93880 | 17140808E8F4B78C85C6F2E50E1F45E3CF9336AD64901EE4ADEB9DB680FAA918 | T123 | T123: AiDocumentService (selection edit, full-doc/report gen, data check, session-to-doc publish preview, source freshness & refresh) |
| app/crates/nookrel-adapters/src/ai_embeddings.rs | 已提交且未修改 | 61470 | E1233645E944A467E9996FAB1F3A492581E5AB4271B265AB5BB8C0C4269DCC8D | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/ai_execution.rs | 已提交且未修改 | 166033 | 3C946D16ECD6CE20A41166B64AAD29B4AB89E885384418E94C991A4A33764AC8 | T123 | T123: execute doc_document/patch_blocks, create_report & refresh_report preserving untouched blocks/refs/images |
| app/crates/nookrel-adapters/src/ai_file_analysis.rs | 已提交且未修改 | 81870 | 918EA09DBB1C27DF45EFCCF6438D541E6A6772886878E017052FC36762CC51BC | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/ai_insights.rs | 已提交且未修改 | 230814 | D311F789EBDE7D5AFC4B4A232DDCDF4BC7915C83E5C0E3B679D111D95A93F38B | T128 | T128: AiInsightsService (home summary, progress weekly report & risk analysis, 6-resource full-workspace planner) |
| app/crates/nookrel-adapters/src/ai_models.rs | 已提交且未修改 | 70737 | 77838413124F41AD93F6615A3D36C282E6A77A3F945C0D635588143B35637BBF | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/ai_policy.rs | 已提交且未修改 | 94152 | 4ECE40B46E7A1503B9182416140BA5BB01684FC17D6C0C5522A3833522D4CC8C | T120 | T120: AiPolicyService 4-level adjudication engine, project-admin low-risk pre-auths, split-request cumulative caps |
| app/crates/nookrel-adapters/src/ai_project_planning.rs | 已提交且未修改 | 77042 | 189887319D36A151E6B67D0E7E8A67D237C7C028AF8BB0399329B51A3CA73C74 | T122 | T122: AiProjectPlanningService (project plan preview/commit, idempotent retry, doc/session to tasks) |
| app/crates/nookrel-adapters/src/ai_providers.rs | 已提交且未修改 | 41315 | D6B93176E11B42C2C5B8BDA4D18C626082594F7C0B7E539726D262F9A52C3FE5 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/ai_runtime.rs | 已提交且未修改 | 72853 | 3DD8843C72FB4C69C1A9558E1EAF724029C8E77278B8366BF2E5C9EB5438CF13 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/ai_sessions.rs | 已提交且未修改 | 99174 | 9D5B0EF9225AB3B2415E6B3AFE089B7A7A87212806E9EE56494C3521C4AA0F87 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/ai_table_blueprints.rs | 已提交且未修改 | 115166 | C3D458DDC0D775695DF82C9C088D228C0F76E24619666E44F36B1148BC348494 | T124 | T124: AiTableBlueprintService (blueprint preview/commit, cycle check, idempotent replay, isolated sample records) |
| app/crates/nookrel-adapters/src/ai_table_ops.rs | 已提交且未修改 | 67251 | D654162E7C3235109BBB5615A12C7F0F9CBBBB067F02564E2BA499B9D6A5ACC6 | T125 | T125: AiTableOpsService (deterministic query/agg, frozen batch preview/commit, manual protection, retry-failed, errors.csv) |
| app/crates/nookrel-adapters/src/ai_tools.rs | 已提交且未修改 | 163875 | 322BB5CB4C17DC069253779813CBDD5568F402F369EBE3AC7E77511516A2F609 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/ai_workbooks.rs | 已提交且未修改 | 71497 | B0AD3307CA37F931464B9F137B5FE5E62DDFC6B6A9792C7F7B41CD676FD958F2 | T127 | T127: AiWorkbookService (preview/repreview/commit workbook ops, range isolation, recalc, headless XLSX/PDF export & readback) |
| app/crates/nookrel-adapters/src/auth.rs | M | 16874 | 4DA0CFC054FCCD94F83F7E43D765C2C34D133F4701FD56E073ADFFC212F87367 | T146 | T146: defense-in-depth check blocking un-reconfirmed agent web login |
| app/crates/nookrel-adapters/src/authz.rs | 已提交且未修改 | 19219 | 8ABFA821911FED3912134488DAE33C497FD233930145086DC39C56D1C12A7764 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/automations.rs | ?? | 120281 | 47C896FC8D6E151455316586BBA93AF835A1703B8DA4B54E5C9253350F7F6F21 | T145 | T145: 6 built-in bilingual templates, 7 event triggers, report/autofill actions, field dependency registration |
| app/crates/nookrel-adapters/src/backup_service.rs | ?? | 99279 | 3C6ADFFD5EB2812E8554CCFD0970899B4D45BF18DCE39C10C59EF788E0E04668 | T149 | T149: expose reconstructed backup bundle helper for isolated drill and restore |
| app/crates/nookrel-adapters/src/bootstrap.rs | 已提交且未修改 | 9729 | F9E146FD4779B2773B69D33B64CEB80BB05B606205CD7E8DC956013B87209F04 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/comments.rs | 已提交且未修改 | 29520 | A4F8DD53AA56ABA1CCF00FDF2ED71015676C7A64B2FF7609556903A87C142D2E | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/config.rs | M | 23781 | 66E93F9B962FA74242DEC60E207148498434BAD7B8F272C8ED13363E45159508 | T150 | T150: VOLUME_RETIRED_FILE startup guard (VOLUME_RETIRED_MIGRATED) and reusable volume lock/identity helpers |
| app/crates/nookrel-adapters/src/credentials.rs | M | 23588 | B3E6EF5D4476A3C123623446A9303C7CCD753BE5AFB0DF136EA0951B911B5EC0 | T146 | T146: defense-in-depth check blocking un-reconfirmed agent API tokens |
| app/crates/nookrel-adapters/src/data_exchange.rs | M | 145681 | 8B9E08B1396CA0570B7D74BC12F57EAE14944650D7133E84AECF19A52342A6AF | T156 | T156: skip full-table row scan in generate_import_plan for append/create_new modes |
| app/crates/nookrel-adapters/src/db.rs | M | 180356 | EBD095CF839CB094DB7307C6AB1995DA5C973B2F3A34962AC8E680D17E6E3396 | T156 | T156: Migration V068 (068_scale_100k_indexes) adding updated_at and composite typed-index B-trees |
| app/crates/nookrel-adapters/src/doc_exchange.rs | 已提交且未修改 | 37279 | 2EC4CE1F4FF3EAAEDFFC0305BCFB318693DB0ED3E08B3341957A2AA4390B3B3E | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/doc_org.rs | 已提交且未修改 | 41679 | C64D9E72C9DFC01B729027537114DEE550443A5FE9172DD8FC2157F165DBB294 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/doc_pdf.rs | 已提交且未修改 | 19174 | 91F2E6F5E58BF1466F77A75AD717E1D5BCE7FF1147F827C4915185019CBA0F30 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/doc_table_refs.rs | 已提交且未修改 | 97430 | A0BE30BADC675F5D3C8361443905EAA267CE90A9C46AAC635A72DE9FA534DE7E | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/documents.rs | 已提交且未修改 | 60033 | 1723CA7385565E629D20C1EBB30CF33932F9A95EB22D4F32B6B0437E86E6A860 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/edit_lock.rs | 已提交且未修改 | 13942 | 44D8B077DC085E2FF6E908B3157C91FEC0AD6CB62C005982386E6CE48D3472B3 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/external_ops.rs | M | 224708 | C60F42983587214186A3954A4FCA46C5246EEC0FDEEC22E092052D0304B72F2D | T146 | T146: defense-in-depth check blocking un-reconfirmed external agent calls |
| app/crates/nookrel-adapters/src/external_ops_files_exec.rs | 已提交且未修改 | 111779 | 90D8ED6CB7ED1849A9A95171928F439FC2B6A6C34C508A771307E36408B16873 | T138 | T138: enforce live revocation on both oauth_tokens & agent_tokens during file downloads |
| app/crates/nookrel-adapters/src/external_ops_tables.rs | 已提交且未修改 | 154212 | 59F361D39ED5AE7E3C08AC69111E1D52313DBFDB3C968604959FF53AC9F7E017 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/external_ops_workbooks.rs | 已提交且未修改 | 94013 | F0509455A122B781CDB1BD3552E4D47BDCF2A105520E4C0FBBC5CFDF9272B8C3 | T133 | T133: channel-agnostic headless workbook ops on ExternalOpsService |
| app/crates/nookrel-adapters/src/file_center.rs | 已提交且未修改 | 28024 | 92186161DC9149A2DD14528EB064D9C73959FFA9FD4BBB41C13A9C0B919DB1A9 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/file_preview.rs | 已提交且未修改 | 12839 | 069F549E69847D8E92CCE78A89FCB1AC448C3D14C1564D7AA6E9F40B1FEF4263 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/file_security.rs | 已提交且未修改 | 20728 | 7B31D631BB0834E48A5AEBFE92105549A6EFE4E62AAB07F89F77E0432AEB05FF | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/file_store.rs | M | 33199 | 3CD78700890B626DA4EA7ADE3D57EC4FADA5B5B5DDDC5FC6DC9A7819FF6765C4 | T148 | T148: active backup object pin protection helper |
| app/crates/nookrel-adapters/src/file_uploads.rs | 已提交且未修改 | 30051 | 0F0BE65AF12A841D67F43FF8C9A90C46E4294343A8B6C6CF13232E201175141D | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/governance.rs | M | 21181 | BFE83AD55C49E1560D769C902217FACE3971F7F8D899CFBEB3E9572209040077 | T149 | T149: independent preservation sidecar hooks for auth_generation, revocations and audit continuity |
| app/crates/nookrel-adapters/src/idempotency.rs | 已提交且未修改 | 5024 | 7EE4BAD8F1947837810C3CC1107263867D60895DAD3C2EF10404CD4C0885D824 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/identity.rs | 已提交且未修改 | 15764 | 17ED654E3DD1296ECF3B1C2E523FEFB9386D48C5A43AD472942CA49C089BF8C0 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/import_infer.rs | 已提交且未修改 | 48461 | DABE2C9887D979ECC60D15996D50F9E21E0DD6BC6D4A3230065DEC98625AEA96 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/import_plan.rs | 已提交且未修改 | 26330 | 93CA1C47778DD78E11525120D69AAD66E6EE53DB9424F299C7E7DF77730357FD | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/import_publish.rs | 已提交且未修改 | 5088 | 375067A091D9CA30B840D650F7D69ACDEFC48B7BB418A5DE058CA3B25B0F4C3D | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/lib.rs | M | 4542 | 50BE63F692D1D5AE77F1C671151E56EA55520A36E840710FA886E68D69C54327 | T150 | T150: export object_gc and volume_migration modules |
| app/crates/nookrel-adapters/src/limits.rs | 已提交且未修改 | 19591 | 1FFFA0D4FF7641A86EAAA4AD3D6E20DC22B07320BBC3B5FF0B4953C89E845124 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/mcp_server.rs | M | 65589 | 31AF83E1B9990ECBF0D0AFEC089DBB963511E5A7E288DDDB9B268613E16C8E8F | T142 | T142: dispatch T142 MCP delivery tools |
| app/crates/nookrel-adapters/src/mcp_tools_collab.rs | M | 82015 | 740F9C16AF3B407DE27E62DB9572793465B6778808E4A9D26B2F8D313C44BE47 | T142 | T142: add nookrel.agent.tasks.{deliver,deliveries.list} MCP tools |
| app/crates/nookrel-adapters/src/mcp_tools_data_exec.rs | 已提交且未修改 | 118282 | A017FA876CABE2D2EFF4CFEEF7F763EA81DD9BAAD0D8E10726BE70EF2DB80F99 | T138 | T138: 45 MCP tools (tables, workbooks, files, execution/recovery) delegating 1:1 to ExternalOpsService |
| app/crates/nookrel-adapters/src/mine.rs | M | 36928 | 30C1E18E7D369D8D15CFE229C4B650291B423DBC360DA33FC52894ADDBA83ADA | T142 | T142: expose live-permission pending_agent_deliveries with reviewer_takeover in MineDashboard |
| app/crates/nookrel-adapters/src/notifications.rs | 已提交且未修改 | 29571 | E369C7D2555007B0C71350FF085B2EF9224A75779411E3E0D6ED5A9AC36C8186 | T119 | T119: notify_allow_self for solo-admin AI pending-approval notifications |
| app/crates/nookrel-adapters/src/oauth_service.rs | M | 95101 | 03DA4D5AC1ABB8A672ABA4838785004B0E74553EE866E017162CFA3F77B0B706 | T146 | T146: defense-in-depth check blocking un-reconfirmed agent OAuth tokens |
| app/crates/nookrel-adapters/src/object_gc.rs | ?? | 29062 | C3CF735B64B2D83FA4D9695FFD65DA42C0BD86FD668F6D3B8EBF7371BDF3B292 | T150 | T150: ObjectGcService reclaiming only expired staging & unreferenced orphan blobs |
| app/crates/nookrel-adapters/src/observability.rs | M | 68135 | F9A3B76B0B00DC13667B5ABB414716EDB69F43E0E7A7E4FF1C9EEC900360D670 | T152 | T152: add whsec_ webhook secret prefix scrubbing to redact_secrets |
| app/crates/nookrel-adapters/src/offboarding.rs | M | 59930 | A1B112DDEE0CC9A56DD5FD2DE8614D9597B611A41F64475C14F5C1797A8F2BAA | T146 | T146: expanded offboarding preview (approvals/deliveries/automations), handover pausing service identities for reconfirmation, workspace settings |
| app/crates/nookrel-adapters/src/onboarding.rs | 已提交且未修改 | 18100 | 9DCA1106FFD2677D7A20B471CAB083300539909BDC4DD2A4BB85A1DE40213C9B | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/outbound.rs | M | 6359 | 008C48B4A16C19A74B7DE7681B749EB91CAA424EFE50AB33B9EA5EAD6D06CD95 | T143 | T143: IP-pinned HTTP client & per-hop redirect validation support |
| app/crates/nookrel-adapters/src/progress.rs | 已提交且未修改 | 28794 | F5F6B7E353EA19E26720277CDA588294C078EE03B95E3A840728D93482712C09 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/project_export.rs | ?? | 170274 | FE7E4E873136880CB301BEC6987C2CCC72517A33657A2CD5F44B6D496726805C | T147 | T147: ProjectExportService (Zstd export, manifest/file SHA-256 verify, re-import w/ relation & attachment restore, explicit permission confirm, full-resource recycle bin) |
| app/crates/nookrel-adapters/src/project_templates.rs | M | 119849 | 80B091419562E69B8D776B6676CBC1AB19C92606F9B3EBD9E5F48E9A28A793D6 | T146 | T146: copy project with real AI context/disabled automations while excluding secrets, private AI sessions, webhooks & audit |
| app/crates/nookrel-adapters/src/projects.rs | M | 55007 | E7CED5B746960A5438776AFC46DB5EA3342600BF4540DEC4AC832035EAC5C69E | T144 | T144: archive pauses automation rules without auto-re-enabling on restore |
| app/crates/nookrel-adapters/src/queue.rs | 已提交且未修改 | 29828 | E0CD9C15DF37E4E5DDE93201E45E399E9ACCDF977549E164B054C7140B8A7B51 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/recycle_bin.rs | 已提交且未修改 | 15452 | 846E34F6647A9BC9D507A823C8CF695FF788E37CA0DB5CB4807F93830E311D07 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/restore_service.rs | ?? | 92409 | 46B1AB551BDA659C6028465218FDD35C0CAC7274F67000F90A16ED07963E28B8 | T149 | T149: RestoreService (isolated drill, write freeze, pre-restore snapshot, preservation sidecar, auth_generation bump, total revocation, outbound pause, audit merge & FTS5 rebuild) |
| app/crates/nookrel-adapters/src/revocation_guard.rs | 已提交且未修改 | 10437 | 6428A87096A0EAC6A23F241143CE3BE8EA8CFD7641135EDCD7967F0B692EDE05 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/scope_guard.rs | 已提交且未修改 | 7707 | 5E06FBD4EF281CA15EE56D5F472511D3E6548F3014E40B663F4BFDA05EAA7B4B | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/search_index.rs | M | 93046 | EF960F64B291CDAFEEF595B590A64940917784E2D9A190F515F494D5DE8E8B91 | T156 | T156: O(log N) read-only change probe & delta FTS5 sync for large (>2000 object) indexes |
| app/crates/nookrel-adapters/src/session.rs | M | 45046 | 96E8E5B8443820F77186DF5FB29561334E31D9A1ED88B7BFAB086CFA66C928FB | T149 | T149: support issuing fresh owner session post-restore at bumped auth_generation |
| app/crates/nookrel-adapters/src/table_export.rs | 已提交且未修改 | 10210 | A19EB276E4EAAADE7DB014EE7907C4306171405EFA8F2163B336F99BBDA37B1C | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/table_fields.rs | M | 140570 | 047A625B6A0F1D5BB1A731387EB5773A582A2AF9858801EEDE98DB1A97ED1937 | T145 | T145: surface automation_rule & ai_autofill field dependencies in delete-field preview & replace |
| app/crates/nookrel-adapters/src/table_formula.rs | 已提交且未修改 | 269188 | CB32875770972F67DFD959EE0A541A38EA3F8B8F754B71EBA8AAF1B52D8B85F9 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/table_relations.rs | 已提交且未修改 | 131887 | 7C7BE58D916DCBF89F3E8770B8EC624C2204E5613899DCB196CBD88D283B74BC | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/table_views.rs | M | 281617 | B4BDAA1E3EA85AC203B3CC04C366503A63692D69B0FCBCC62BD662234B8D707B | T156 | T156: SQLite indexed filter/sort/LIMIT pushdown in query_records for large (>500 row) tables |
| app/crates/nookrel-adapters/src/tables.rs | M | 167950 | 30DBC073AC81E805EAC50FF5D652817F32D25E6C964B16A575A928A44F3C13CB | T145 | T145: expose field dependency hooks on record mutations |
| app/crates/nookrel-adapters/src/tasks.rs | M | 128524 | 88FDFE9899392EC09402033D66282739E2952B238DB8D3DECE09AA6241235601 | T140 | T140: cancel task invalidates active agent_task_dispatches lease |
| app/crates/nookrel-adapters/src/tower_migration.rs | 已提交且未修改 | 141026 | D5DAE6C013DED1DBF9AAFEA065D4E2B40076535368875121ADEE3F1049E1E666 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/versioning.rs | 已提交且未修改 | 18225 | 3230E333FA88FA085C3ED3E034077B836BFF2717DD60F767CA6BD7ED151183DA | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/volume_migration.rs | ?? | 37406 | 955C4E8B4A64BF961B7776C07F7B6E88FC8F7FD896EFC000B75EE742AECE56E9 | T150 | T150: VolumeMigrationService with backup-first, checkpoint, independent state copy, SHA-256 verify, fault injection & atomic cutover |
| app/crates/nookrel-adapters/src/webhooks.rs | ?? | 75908 | 3CCBB552833B85A2A73847106A390A9C660AC7152CF7855EAFD07E15DD6A9E91 | T143 | T143: WebhookService (outbound signing/retry/resend, inbound verification/deduplication) |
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
| app/crates/nookrel-adapters/tests/t119_ai_approvals_adapter.rs | 已提交且未修改 | 24980 | F16552616CDC65003EF426C4E36B02F99DD579A907AEEE819814F91CCC8E08AF | T119 | T119: adapter-layer approval engine unit/integration tests |
| app/crates/nookrel-adapters/tests/t120_ai_policy_adapter.rs | 已提交且未修改 | 21149 | 517DBFAE7D65A71C32E41B4CF17B1B041A87E3DCD50FC764C432D117933A2F63 | T120 | T120: adapter-layer policy adjudication & pre-auth unit/integration tests |
| app/crates/nookrel-adapters/tests/t121_ai_execution_adapter.rs | 已提交且未修改 | 24899 | BEF41C0D24637CD847A781EAAEC08E4D007704D9CAE4532316AFC6682CC2E08C | T121 | T121: adapter-layer execution runtime unit/integration tests |
| app/crates/nookrel-adapters/tests/t122_ai_project_planning_adapter.rs | 已提交且未修改 | 15652 | 3FBAADD3A3B421C440CEB94421CCA6637E2A545F7F83AB9C69AEDEDBD7E1F270 | T122 | T122: adapter-layer AI project planning & doc/session-to-tasks tests |
| app/crates/nookrel-adapters/tests/t123_ai_documents_adapter.rs | 已提交且未修改 | 27444 | 841D9A5255059B8BC66C07D598B74EEBA10278B6E8A546006F6F5DC734429EA6 | T123 | T123: adapter-layer AI document editing & report freshness tests |
| app/crates/nookrel-adapters/tests/t124_ai_table_blueprints_adapter.rs | 已提交且未修改 | 20095 | 9B0B0AE396DB374E1BF0D1F89FB1163E05D26F4F713F47BB8153111F8EEF9E2B | T124 | T124: adapter-layer AI table blueprint & sample record isolation tests |
| app/crates/nookrel-adapters/tests/t125_ai_table_ops_adapter.rs | 已提交且未修改 | 19138 | 0378CD4511E0A54B7DD63DD861AB2D5B27B1DB8F2CC74E6C7409A9A24FF8C94E | T125 | T125: adapter-layer AI query, batch update & manual-value protection tests |
| app/crates/nookrel-adapters/tests/t126_ai_autofill_adapter.rs | 已提交且未修改 | 15373 | 9F3FE8BD6D1869F1ADAD07D75B38E353FF62E46D3A75B522A8C2E9D3D082D4FC | T126 | T126: adapter-layer AI autofill unit/integration tests |
| app/crates/nookrel-adapters/tests/t127_ai_workbooks_adapter.rs | 已提交且未修改 | 16568 | 06622BCA8911C1812559069387B9E271B0566D65E334F2BE5ACC20359FCB2BC3 | T127 | T127: adapter-layer AI workbook ops & export readback tests |
| app/crates/nookrel-adapters/tests/t128_ai_insights_adapter.rs | 已提交且未修改 | 35461 | D81ABF7DBF2FD35F0A8CB1D2E4CD2B7F3B99010E2889BCCA11F53702333994F5 | T128 | T128: adapter-layer AI insights & full-workspace planner tests |
| app/crates/nookrel-adapters/tests/t129_external_rest_adapter.rs | 已提交且未修改 | 16411 | 4F4771227A8346AB9766A97373F1ADB12ED31878C044ED4B26AB1BD0533C73CC | T129 | T129: adapter-layer external REST auth, locale, cursor, rate-limit & idempotency tests |
| app/crates/nookrel-adapters/tests/t130_external_projects_adapter.rs | 已提交且未修改 | 22500 | E18EC6BD4D25DAACF4DA3B95F5FF3B5070C1ABB3431FEEE8B55A1139CF3C57B1 | T130 | T130: adapter-layer external projects/search/progress/activity & 3-case creation tests |
| app/crates/nookrel-adapters/tests/t131_external_tasks_docs_adapter.rs | 已提交且未修改 | 22592 | 75895DF048B1AF28EC71F423F8F6E73A644A04E2874C4FC0C8258A710A362DE4 | T131 | T131: adapter-layer external tasks/comments/docs tests |
| app/crates/nookrel-adapters/tests/t132_external_tables_adapter.rs | 已提交且未修改 | 42547 | 7F90235EEC09325DA160A6E16CA94CBDEAABB91519C87623EA1D8F12399BF332 | T132 | T132: adapter-layer external table schema/record/sensitive-redaction/autofill/export tests |
| app/crates/nookrel-adapters/tests/t133_external_workbooks_adapter.rs | 已提交且未修改 | 28432 | EA63F9200298F62F0BA8719673893D51D7DB3FAC9AA6CC8F145F621B14A75EC5 | T133 | T133: adapter-layer headless workbook ops tests |
| app/crates/nookrel-adapters/tests/t134_external_files_exec_adapter.rs | 已提交且未修改 | 32882 | 9779B629B9BD7D1C0654B300F17BDE00E0F0F0D7BC5D4764415CE4410B1C4955 | T134 | T134: adapter-layer external files & execution/recovery tests |
| app/crates/nookrel-adapters/tests/t135_mcp_core_adapter.rs | 已提交且未修改 | 15713 | 43206DBA5532B6B68092986655E0FD6B3B28B0F5E89CD832B00E6F7078C584E5 | T137 | T137: scale pagination upper bound with T137/T138 tool catalog growth |
| app/crates/nookrel-adapters/tests/t136_oauth_adapter.rs | 已提交且未修改 | 30777 | 83A2E7AB296673BCDB8EBDC06BE989BE2F537149C298910A518246788EA1950C | T136 | T136: adapter-layer OAuth 2.1 PKCE, audience, rotation, reuse & delegator downgrade tests |
| app/crates/nookrel-adapters/tests/t137_mcp_rest_parity_adapter.rs | 已提交且未修改 | 42799 | C90FE19C66E342C32E75EDF67DF2DFE5A0352077EEB78E94E8668100F9F35947 | T137 | T137: adapter-layer 20-tool REST vs MCP parity tests |
| app/crates/nookrel-adapters/tests/t138_mcp_rest_parity_adapter.rs | 已提交且未修改 | 67678 | 88E8FA9515E9F61231CC3674DA29F8657259B9A1F6774E298A9FC2B72C881107 | T138 | T138: adapter-layer 45-tool REST vs MCP parity tests |
| app/crates/nookrel-adapters/tests/t139_agent_management_adapter.rs | ?? | 48465 | AFCEB9A3C1D2B5C5A8EC339BC26ADC325BBDC76DE1B5B4C86502346FDF59D7D7 | T139 | T139: adapter-layer integration tests for wizard, token lifecycle, and allowlisted member maintenance |
| app/crates/nookrel-adapters/tests/t140_agent_dispatch_adapter.rs | ?? | 21985 | 1B2709AF1591BA13E3C009CFC8D7B504BF3C1883A111568D4C447E144A36864C | T140 | T140: adapter-layer tests for preflight, dedupe, lease claim/renew/reclaim, cancel |
| app/crates/nookrel-adapters/tests/t141_agent_lifecycle_adapter.rs | ?? | 29954 | 21E146546170F6B7CF4CC762BA8D0F772AA82A5C01219E457ACEBCB3065800D1 | T141 | T141: adapter-layer tests for sanitization, pause/no-redispatch, reject/approve, cancel/reassign/archive/revoke |
| app/crates/nookrel-adapters/tests/t142_agent_delivery_adapter.rs | ?? | 33870 | BA0593B74E6A6276978EF72465821ED9E2159919A7EC09F03C1DD81FA1439C16 | T142 | T142: adapter-layer tests for delivery verification, return/resubmit, takeover, auto-complete & Mine |
| app/crates/nookrel-adapters/tests/t143_webhooks_adapter.rs | ?? | 19686 | FDD90514256BB88A87E9F75AFE39AC1BB5A2FA388467E229BD951D596C7BB105 | T143 | T143: adapter tests for SSRF/redirects, HMAC, replay, retry/resend, summary-only & inbound dedupe |
| app/crates/nookrel-adapters/tests/t144_automations_adapter.rs | ?? | 18068 | E2810781E4447AF479BF1D21788EB2BC20B69069032DF4BD1E0309C0C207B735 | T144 | T144: adapter tests for default disabled, simulation, DST cycles, dedupe, loops, revocation & archive |
| app/crates/nookrel-adapters/tests/t145_templates_deps_adapter.rs | ?? | 33281 | 6EEEB1CA47DE671F8844BBA9E5EA06D600B0691371B10B3BEC2C14A286B4C781 | T145 | T145: adapter tests for all 6 templates, 7 triggers, T126 autofill triggers, field deps, archive & locale |
| app/crates/nookrel-adapters/tests/t146_integration_handover_copy_adapter.rs | ?? | 28000 | FD5E61F25D4E732481D52C3DE04C03BD73D31DB47721B8097C9F162DEAA9FBC9 | T146 | T146: adapter tests for cross-module flows, handover service-identity pause/reconfirm & real project copy |
| app/crates/nookrel-adapters/tests/t147_recycle_export_import_adapter.rs | ?? | 26357 | 994C9D96A11163EDDB95043BB502A3CF91766317911C2EC8C36923722A0E3C73 | T147 | T147: adapter tests for archived export, exclusions, missing items, tamper verify, re-import & 30d recycle bin |
| app/crates/nookrel-adapters/tests/t148_backup_chain_adapter.rs | ?? | 24509 | AA8EEACD9F5E9CAE96FC440F3E4A66DA3FB93F6A109447FA3474D2676EA0F817 | T148 | T148: concurrent R/W+delete, incremental tombstones, fault rejection, retention & R16#4a adapter tests |
| app/crates/nookrel-adapters/tests/t149_site_restore_adapter.rs | ?? | 34172 | 22612E2071B77727B7F0EB4E5F7B65BF7DAC647F2C802ADC6A40A3494D050772 | T149 | T149: zero-resurrection adapter tests (sessions/invites/resets/keys/Agent/OAuth/jobs/outbound/audit/FTS5) |
| app/crates/nookrel-adapters/tests/t150_gc_and_volume_migration.rs | ?? | 30961 | 1CB9E7DFFF186A8797F722D3B579173FA0CB14D52025ECBF4F443061C82CA0EB | T150 | T150: GC reference protection & 5-fault-injection whole-volume migration adapter tests |
| app/crates/nookrel-adapters/tests/t151_runtime_status_alerts_adapter.rs | ?? | 15457 | 90F58FAD03258FE5979B59F5AA5068066287A8CEBA9D333F852233BBA1D95AAC | T151 | T151: metrics, alerts, scrubbing & audit query adapter tests |
| app/crates/nookrel-adapters/tests/t156_scale_100k_perf.rs | ?? | 23954 | B8C6E157F82B75D4A78C15A991F9981D8EAEDACBF6CFB4BC8648593084ED2F38 | T156 | T156: integration test for indexed filter/sort pushdown, delta FTS5 search & immediate revocation |
| app/crates/nookrel-contracts/Cargo.toml | 已提交且未修改 | 350 | 1BC9B89A43430BE642AEC9ADBB34560B467F2B6936048D58EC20F66F4BE874C6 | — | 未登记变更目的 |
| app/crates/nookrel-contracts/src/api.rs | 已提交且未修改 | 5034 | 1126DE4D73F4FFF370FD617991CFD9C4EFCDF5CA46C9150F8A2144EFBD0FC2BE | — | 未登记变更目的 |
| app/crates/nookrel-contracts/src/backup.rs | ?? | 17418 | 4E82310644CAB664BD1C98DAD8683886F8F035652F9FFB91C452BF8E7B0E5E2E | T150 | T150: ObjectGcReportDto, MigrationPrepareResponseDto and VolumeMigrationReportDto |
| app/crates/nookrel-contracts/src/lib.rs | M | 5432 | 18373D3F4F4E947D1B00146F113D48FC208E081392132951FC93EB54B1F1910B | T151 | T151: export ops contracts |
| app/crates/nookrel-contracts/src/ops.rs | ?? | 5994 | E770D4E0EC1B4520D9D495E88802B966DCB7BA512A75C95A8D5064486B9180D8 | T151 | T151: runtime status, 12 metrics, 7-part storage, tiered alerts, logs & audit query DTOs |
| app/crates/nookrel-domain/Cargo.toml | 已提交且未修改 | 487 | E6A65790A7C01ECF638E5C82DAC3B661534C5EFD1203C64FC2E9EA3D734CFAF8 | — | 未登记变更目的 |
| app/crates/nookrel-domain/src/lib.rs | 已提交且未修改 | 2201 | D3CCDEC04EE191C85F533C426EDDDC4A81CE642E8C5AD6D30ECA5B9B996EB12C | — | 未登记变更目的 |
| app/crates/nookrel-domain/src/workbook_calc.rs | 已提交且未修改 | 201408 | 7AFCD3479DBDAEED82C42B2FFE79BD0484F8A02A470873A25E1B35450FAD88B9 | — | 未登记变更目的 |
| app/crates/nookrel-server/Cargo.toml | 已提交且未修改 | 463 | 02284D138A859860604AE11B337CE00BD7EA29EC4AB7920936AAB32503AFB62F | — | 未登记变更目的 |
| app/crates/nookrel-server/src/main.rs | M | 11301 | E3A2EAD39A30225B528713B6EF441EC4F15D3469608B3338C21F450371E06BB6 | T150 | T150: add gc-objects and migrate-volume CLI subcommands |
| app/crates/nookrel-web/Cargo.toml | 已提交且未修改 | 722 | DEF7F6A9C99CAC2CDF42C9F5AF911238CD7652B1A389999A2643924AACFB7B9E | T135 | T135: add locked workspace rmcp =3.13.0 dependency |
| app/crates/nookrel-web/embedded/assets/ActivityView-CfMTGQHz.js | ?? | 6466 | 3CB6EFCB706D07AC23FD9B5F8962F0260029A054269F7DEF4D8B5760E0A7787E | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/ActivityView-CfMTGQHz.js.br | ?? | 2233 | 036B59AF58261AFF6FF3B1EE297BFA1BC03EBF037E33927D8448D484852529A4 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/ActivityView-CfMTGQHz.js.gz | ?? | 2426 | C7BB4A8D240C0E2A60F65B3EA15ADD9A6158DFE7C46CB91ED955BFBA1C312662 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AgentDispatchPanel-DFc1tFAG.js | ?? | 28419 | 8DBE90021EDB2A851676BCEDD7DED72F81DBD24F33B0F35B3105F1CFCCB7F29B | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AgentDispatchPanel-DFc1tFAG.js.br | ?? | 6993 | 74463C158D8EA510DF8DFBFA682E7426415DC8A3730D29ACD41ADC06BC0F51C8 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AgentDispatchPanel-DFc1tFAG.js.gz | ?? | 7528 | 55457AD19785CEDC4EBFD47388587802D648D1D4F9D793E26100D8587F1D261D | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AgentManagementPanel-DAXKdWbI.js | ?? | 48765 | 9AFB208FEAFA05F1E66D0D5EB7DCA55802349511F36872AAE8F2D0DD97306D39 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AgentManagementPanel-DAXKdWbI.js.br | ?? | 10928 | B80CB8B57F788B96265F09B019841090D02444DE0412541F4A2A84997A477ABD | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AgentManagementPanel-DAXKdWbI.js.gz | ?? | 11938 | 79C7808A060193FBB305CD93209D7862F2DA08B812B612E6C4A2ABB86FA64D2C | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AiAutofillPanel-Brivg4D3.js | ?? | 19723 | 8477FDDC7FDFEEA04A4B285134517F254C31916251822D58EF68B0CF4DE2FCCA | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AiAutofillPanel-Brivg4D3.js.br | ?? | 5524 | 59A37168883E312D8B3173B300E995137337BDE926BCCF38BE2423CE4E041DA0 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AiAutofillPanel-Brivg4D3.js.gz | ?? | 5941 | DC664D1579D15EA1501528D3E88F6E8D022CBDA0FEB377A3D0CD78D9C1255519 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AiAutofillPanel-D4KSfJE1.css | 已提交且未修改 | 2439 | 66CE08E5344E64B1432EC0A94BF9E53853956C1A455F6C3499751429C92C1282 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AiAutofillPanel-D4KSfJE1.css.br | 已提交且未修改 | 669 | 0F98CE19F64EEB9640BF73A60CFA818B967A3724AF43A1749008E19C44EFE3AF | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AiAutofillPanel-D4KSfJE1.css.gz | 已提交且未修改 | 745 | BB38E308D4D2545B65651BFAE93A33B7B02370FCF06C8BE1E29E82BE6C73228C | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AiChangePlanDrawer-C--U5rSy.js | ?? | 37049 | 0B4169F2F137C10FB4DC1BF3BD3C8557955127B99456ED593119927028E2CD20 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AiChangePlanDrawer-C--U5rSy.js.br | ?? | 9253 | BF5313481F7BCF1D835A5DBA5A417473E00ECF6091767D770C6EC2C1D795CA57 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AiChangePlanDrawer-C--U5rSy.js.gz | ?? | 9975 | B7AD14EC0362A4B15257FC208C0B300A86162D5A2B390B995D27546AA7ECF5FD | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AiChangePlanDrawer-CmfA1Y6o.css | 已提交且未修改 | 6911 | 8D56F961A1EB3C22DCBC711D215F6FA31A004A14FBBFEB5A0E6991CDDA244BC8 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AiChangePlanDrawer-CmfA1Y6o.css.br | 已提交且未修改 | 1338 | 8E1A5BFCA1073F0DBD9701D424B8A699C775E5E5185F1B264DBC2DF93F7F0E31 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AiChangePlanDrawer-CmfA1Y6o.css.gz | 已提交且未修改 | 1455 | 09A7E285C425A8725FCDCDF115E34E09EE0A14B4B4154A824FAA975C844A7DE9 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AiDocToolsPanel-C0wT4qGA.js | ?? | 8936 | 09CF1A18B7DC8A1BF4C9E78838898AC817DAB7357A2D527B55D4EBE0FCEA9F0E | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AiDocToolsPanel-C0wT4qGA.js.br | ?? | 2902 | BAC19BA98E00B3FA28EC6345677CB4CA2FEF72AB3C0A855304E59B718CB9C199 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AiDocToolsPanel-C0wT4qGA.js.gz | ?? | 3199 | 4D539A6A938B79AEB403CF60BEF0D7B81E5524FAA0507F3337974F708C214311 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AiDocToolsPanel-De9ZyMAy.css | 已提交且未修改 | 1222 | D671E018BC2FE1336926671E93ACC22A137DD57D36AC4EF52CD03BF3A0B8C40E | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AiDocToolsPanel-De9ZyMAy.css.br | 已提交且未修改 | 387 | 2788383C53ABCECBFBC0816F95B91EE2236C8BEEE8D849295315537FF51D17BF | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AiDocToolsPanel-De9ZyMAy.css.gz | 已提交且未修改 | 438 | 8572590718F3B583372CEB13C8D5D8A0D98FB15FAAA5475E4BA640ABE05D5EB8 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AiHomeSummaryCard-5uJdQe5u.js | ?? | 8141 | 375058335B6952E3E6448DAB4F1AAE8771D3023096F35170CA7B26D89F2E8BBD | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AiHomeSummaryCard-5uJdQe5u.js.br | ?? | 2106 | 6A92E402B32D7FB01DCC2CFABDFE2D4B2C5798C034D2CE328923D53A1798D802 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AiHomeSummaryCard-5uJdQe5u.js.gz | ?? | 2316 | 038E0494D5753CFA1179FA8E1D4B92946228D6274105745E2917D836866DA303 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AiHomeSummaryCard-DEIdrJkU.css | 已提交且未修改 | 1261 | 1F83180956942A666C1E4881BC7AB03B507D260576A878735BF8131C35E9A6D5 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AiHomeSummaryCard-DEIdrJkU.css.br | 已提交且未修改 | 405 | FDD79373B810DBB690F2C267EA96F1A532FB6C326C8287F7893A3BED15474334 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AiHomeSummaryCard-DEIdrJkU.css.gz | 已提交且未修改 | 470 | 1BFEAD1B3AFF6C8BE661F38402864B4AFC5B5422AE68B2033ECA2605C6AA59AE | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AiModelsPanel-BOqPpF1T.js | ?? | 20365 | A5F53F445EF0FF0AB3EC02F65AFE49A0E610523B7AFFC367F937E09BBF27E170 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AiModelsPanel-BOqPpF1T.js.br | ?? | 5348 | 34D0F5A115D5F4318FAA6744F41A3224E63C9A70BCD7232F038BE662A11F1BC7 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AiModelsPanel-BOqPpF1T.js.gz | ?? | 5937 | D69F5A9C659F16DBC33C97DD7E80F03FD470E5FB4D4B4778ADDC997064ADD5F0 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AiPreAuthPolicyPanel-0fvE_291.js | ?? | 20471 | A489393E3E326AD46F82D4C06F0589CFD67FD15D336B56D8761CFA5EEF4093D3 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AiPreAuthPolicyPanel-0fvE_291.js.br | ?? | 5077 | 256A1B24FE0D0E6FD1115742264148685673FAAF2002438E221792EC605BA734 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AiPreAuthPolicyPanel-0fvE_291.js.gz | ?? | 5680 | 2C501BCBA3D92CC573E1A21EBDD946E2A05F5466420D13598DAED3BBDE81BC68 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AiPreAuthPolicyPanel-CXUCa-db.css | 已提交且未修改 | 2730 | EF3835B2DD8460959C7F53E8D76E831F55AD99A6AEEE5490DC763BDAA38F12E1 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AiPreAuthPolicyPanel-CXUCa-db.css.br | 已提交且未修改 | 739 | D54007A6F2D3C8401AB3334F0948BA70013047CEB9143FAFAC5297ACBE44731F | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AiPreAuthPolicyPanel-CXUCa-db.css.gz | 已提交且未修改 | 822 | 2376C598B5FAB62B1352A1FD1041BDB7A1FCAA6C7208AB6E7BE04D7E7D33BFE8 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AiProgressInsightsPanel-CpB0JtVl.js | ?? | 9820 | EFC8FC491E782372BAFA1BC95C10161A4C45619CCFAE998982A40218080478AA | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AiProgressInsightsPanel-CpB0JtVl.js.br | ?? | 2724 | 02B2436E84BD914CB3E220CC9F960E5C2040B370666D5691EF2A2F2AA3101DC9 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AiProgressInsightsPanel-CpB0JtVl.js.gz | ?? | 2962 | 60ACEA31C7C3DE39FEC9C7C9A86611B10E65DE874B3765F3C314B0E31E9080B0 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AiProgressInsightsPanel-Cz1X9Axp.css | 已提交且未修改 | 2151 | AC67837AE34756766EB0C1D9697454B19D1063E946321D7A8FB522294442204F | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AiProgressInsightsPanel-Cz1X9Axp.css.br | 已提交且未修改 | 593 | 3016CA74DE883E5DCC3B2F659C2750D884A93EB228A368E5D50108EA692CC355 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AiProgressInsightsPanel-Cz1X9Axp.css.gz | 已提交且未修改 | 665 | 7F9E918BAA55AD11E787C7ECE8F8A94A8B66D9877027DCB8A6333177B861BBFE | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AiProjectPlannerModal-BMjcve_G.css | 已提交且未修改 | 1915 | 94FFEC5768305CE96417BD23A67599BD93BD742CABFCDF5DF3D931BB0BB56A57 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AiProjectPlannerModal-BMjcve_G.css.br | 已提交且未修改 | 531 | E2E39C9E4D73E7B3CE5103B54F196629B378EE044422DFA31AFE9DBB26FE073D | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AiProjectPlannerModal-BMjcve_G.css.gz | 已提交且未修改 | 616 | 137E1DE74BBDF0C256A35639AD3077EC3BDF9A9A89803A1CE3A75DB44340A794 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AiProjectPlannerModal-BaTUTWBa.js | ?? | 18861 | F2CB2F13424BFBBF03087103CF6DFCBC0806757EC2670B827F53FA8B577BDB43 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AiProjectPlannerModal-BaTUTWBa.js.br | ?? | 4513 | 09AF78CB70B65E8FCA3DA2F12A9789441634BD29BA82300A37B0550BC90ED351 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AiProjectPlannerModal-BaTUTWBa.js.gz | ?? | 4975 | 6754BB3011D2104DB3BD1542BC5CFCE0449A4D8E71F0AA1343AEC0FD167A214B | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AiRunStatusDrawer-CTvLprwS.js | ?? | 15532 | 49CACB5FD2BFFAE8F5B3598A22701DFEA42DC34C5DA26A74804B6D1EBE524836 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AiRunStatusDrawer-CTvLprwS.js.br | ?? | 4085 | 9746FD6AB708511D8E5CC9C55AB60B0A59185DDC31FE1514CD33430A1B2ABBA3 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AiRunStatusDrawer-CTvLprwS.js.gz | ?? | 4441 | F46EF06E95B711F27C9DB5D2F3521928C358CD8A587A348616FF81740FBE3754 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AiRunStatusDrawer-OY5lrO7q.css | 已提交且未修改 | 4068 | 35266174880F8157854F01E90FDCE96DE73270147B9EBC685874652CC35D40DB | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AiRunStatusDrawer-OY5lrO7q.css.br | 已提交且未修改 | 939 | C4EA7F572D5831F6DF0E7075B89FF496036C8CF310BD9304ADC109A332C7700F | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AiRunStatusDrawer-OY5lrO7q.css.gz | 已提交且未修改 | 1034 | 3A7795C0B3794C087D05EFF1453F0494FA8924B24D4E305CDEDC778D55A1CD80 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AiSidebar-BzEVZ5EJ.js | ?? | 18250 | B73D21AAB64DBB19F89479229BE0978B2C0873BC9F2AD48739E1DC9CB5AF3809 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AiSidebar-BzEVZ5EJ.js.br | ?? | 4998 | EDCE70ADF30FC3E1A3F953D185E8D31BA5337BD1979262DF1ADD6167189303B9 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AiSidebar-BzEVZ5EJ.js.gz | ?? | 5367 | 6D323D92222B3B1392A3A3CB7D2272CCE4D5E51D2498A3D978F14F0220878607 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AiSidebar-pxyCeqyF.css | 已提交且未修改 | 2116 | F331A481465A81971F6FE3AE36270DDFC76AA809C31D58ACC4CE2544CBD9DFD5 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AiSidebar-pxyCeqyF.css.br | 已提交且未修改 | 621 | 207826A3BB3E7E15F12EF491346CC392C4B6292E28B9C99A1DB790404F3A32F2 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AiSidebar-pxyCeqyF.css.gz | 已提交且未修改 | 695 | CACFD4964C2D44259A3BE503ADBDC4041BE576EAB634EC54D4D3DC20DCD17FD4 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AiTableBlueprintModal-CMVf4l3W.css | 已提交且未修改 | 1408 | 5A89FD055188657A5FB8373C7F72BC05288AF38B33FB0EF92C9080800D0DFBE2 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AiTableBlueprintModal-CMVf4l3W.css.br | 已提交且未修改 | 395 | C7B154E51EB978A63A3B3EA4F630B0568E12C9E81EACCBFC21DE7686E9402CA8 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AiTableBlueprintModal-CMVf4l3W.css.gz | 已提交且未修改 | 461 | 2CD53A23648E264CC68AA9A8919CCFD9C1E490704790DCAEA51A3A85A42F56EF | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AiTableBlueprintModal-hqNppHYe.js | ?? | 7725 | EB081EA964CE9ED450C9D9BE4D6DFDF057130837FAB222855AC0A2A16D1B1EC5 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AiTableBlueprintModal-hqNppHYe.js.br | ?? | 2644 | 016452802B6045037B04F04B88D47363544E6678FC16359BF5FEF1B4B6430082 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AiTableBlueprintModal-hqNppHYe.js.gz | ?? | 2884 | 7F7931C3CEF0CF3F57896FC51BB33A2132D3A6E82EDC3A20CF9D2DB5CA1B9F09 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AiTableOpsPanel-2gyRjPfH.js | ?? | 23984 | 5E58C47BF682354341500F6D833EF942008E6438056B3D37E9AE2028386CDA8D | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AiTableOpsPanel-2gyRjPfH.js.br | ?? | 6297 | 93B4DE655E66F542A898283F4F5B5C0AC7751602FE215849326D16B90A8112C9 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AiTableOpsPanel-2gyRjPfH.js.gz | ?? | 6754 | CA6EFFA3EE27281C048E89C4E98B7FDB23BA1D4050ED7E4F9B929744EF993367 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AiTableOpsPanel-CzXXvz53.css | 已提交且未修改 | 3191 | 8E418D3FF9D2B50EBCE8DD74762F04926BA57858FB6CC9DD5950E405A2B2CBF4 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AiTableOpsPanel-CzXXvz53.css.br | 已提交且未修改 | 803 | 30C3A824CC7D719247BE4387503D778927D04481ADC2CB8F708BD10CDB36EADB | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AiTableOpsPanel-CzXXvz53.css.gz | 已提交且未修改 | 886 | 459BC2043317DFE34C75F908D54432F6E21CAAAFA3365A8B623145EEEE3A3D81 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AiWorkbookOpsPanel-C52hXkEx.css | 已提交且未修改 | 2400 | 209FDC31DC6E39073B69AFE8C9279A233509BBB62F4E7C5EB95BE10D05B62907 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AiWorkbookOpsPanel-C52hXkEx.css.br | 已提交且未修改 | 662 | BCDFA208F174A4662A14CC0C28FAFC001945A19861269CA5FCDA267059F7FAAD | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AiWorkbookOpsPanel-C52hXkEx.css.gz | 已提交且未修改 | 738 | D336C63CA5729EC9040B1D157895549822A51974DBD601173165E215D80B73BC | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AiWorkbookOpsPanel-CcXSxLv1.js | ?? | 19802 | A37789A77EE2CD0D1CEF86BAB33744B3F07B0B629C63B23A4D53D7675C2B3BFA | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AiWorkbookOpsPanel-CcXSxLv1.js.br | ?? | 5191 | BAECD785C0E724F69F3BF765ED86E7763807A022602A4C2987D7B102A1FD7CC8 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AiWorkbookOpsPanel-CcXSxLv1.js.gz | ?? | 5569 | 8757359D3BAE9C5DD3F0D805197DD0930C03368EC1358F82C65FFACF0F6B9478 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/ApiManagementPanel-Ce6-u-cz.js | ?? | 18234 | 4D62D343FD051ABC43BD26C87DE7F9807786E5E0BFFD33CFBC913B3CAA5751A3 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/ApiManagementPanel-Ce6-u-cz.js.br | ?? | 4323 | 2C8BDABE1FE3EFD661580859E9E3432F85CC8CEF9B249C28276E1C8B8FB61C0D | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/ApiManagementPanel-Ce6-u-cz.js.gz | ?? | 4763 | E1CCA785939782177FDBB9B2FD3697B0DF1A3F6F2E0730D50A5633EC56B4C753 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AppShell-BjvHH_2n.js | ?? | 41932 | 03746B9651E67BC45901627A342B4E0C4D9E400327475AA280F5A5DF1A73A919 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AppShell-BjvHH_2n.js.br | ?? | 10656 | 274A2A568E9A6242825D52FD05582FDA06543A43A4216CC2B73142AFA2BC959F | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AppShell-BjvHH_2n.js.gz | ?? | 11570 | E947ECA9A0CDBF44CAE7D0BF8CAC41E5C3C6DA3EF98FF124ABD412BC6152F639 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AutomationRulesPanel-C-sN1TMu.js | ?? | 24910 | 5CA9872F259E9E58F865FC73510EC1A7AA4B6F0ABADC4273243590CADE82EC52 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AutomationRulesPanel-C-sN1TMu.js.br | ?? | 6288 | 5887FD82E1419507782AAF51B123EA15361EF6FE1ED30875D7FEBD0ADD6EF77F | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AutomationRulesPanel-C-sN1TMu.js.gz | ?? | 6963 | 72A5BD48BC7632E1B049C917FB9EA24EF3FD6B80011874EF826AC0BBCF6639CB | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/BackupManagementPanel-D8KfBDHC.js | ?? | 33047 | 7B7A401184C03A19B130C5CFEDF069B6238915B902F53B66E2D99F7D332AFD33 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/BackupManagementPanel-D8KfBDHC.js.br | ?? | 7104 | 399AFA4E90D321B83A5AEC33391164D947E591022D99D90EB2647FAC36B895C5 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/BackupManagementPanel-D8KfBDHC.js.gz | ?? | 7893 | 8B4349BC78D72628C65BD17F8246718FED8A9DECEFFC11A90404977372C22006 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/CommentThread-C6yQykMF.js | ?? | 7133 | 955F389741D841188986DF17CC02A64B0737EC41F283AAB183B9DB7A7505FE5D | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/CommentThread-C6yQykMF.js.br | ?? | 2070 | 168D11FDD7826311EDF1B7324EDF731AC782036390A8E6CE4E5F29C48731BA3E | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/CommentThread-C6yQykMF.js.gz | ?? | 2276 | EFD68BACDF159F829EBB029C41B362F88917574D839DE2B42500B7704494D0F4 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/DocsWorkspace-SB8EtYmS.js | ?? | 48955 | 5079FF4C3245AB8256FCF5C4294A1D867A562BAD6A8032952B9162CDA21F12A6 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/DocsWorkspace-SB8EtYmS.js.br | ?? | 11878 | 980A4B564EDC32F568754A40FA8E0E477B15F16B7C81686EA59A5E39475BCC9A | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/DocsWorkspace-SB8EtYmS.js.gz | ?? | 12670 | E143B949C4860123CFCA5DB08AACFA7BFFE785522A360C80FECC18C96EDC4BFE | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/DocsWorkspace-ZYiBVi4R.css | 已提交且未修改 | 4365 | 0653CA66E2D87631283B2B8887AA112D7BC750F092D50789E67753CD73EA8A38 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/DocsWorkspace-ZYiBVi4R.css.br | 已提交且未修改 | 1005 | F9784389B78BE047B7CF433419F0E0518455B38ED2ED9A461CDADEAA5FE99FC8 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/DocsWorkspace-ZYiBVi4R.css.gz | 已提交且未修改 | 1115 | E3B7BA65CA92ED3A4C92C93D3972A06580CCBA110A9B3A6AC7F8E687CB8C96DF | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/DraftTestPage-MQQ24sL5.js | ?? | 2985 | FD5718B2DB2959BA659055E74CDF72C790944C45217AFE820465538B724394ED | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/DraftTestPage-MQQ24sL5.js.br | ?? | 1245 | C5D36A97C6D69DCAFD7B8DE0ED33776EDCC211317BD71600C1C9B958CA0E072E | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/DraftTestPage-MQQ24sL5.js.gz | ?? | 1367 | FB4F68B30AB6B08619A7F36652B3FC6DDA62EA765DCAEA2ECE5A7B42B82D6276 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/FileCenterView-NHDmRCMy.js | ?? | 31814 | 7A3C6915806027EBF8D69A1F0CC5066A52BDE2ECFDBFD4C37C6C41B7B84C825C | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/FileCenterView-NHDmRCMy.js.br | ?? | 7787 | A6F04B3D689C83894B91CD84C3BBD2519FDF328B6CCB1A9DBA7E7A6EFF4CA837 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/FileCenterView-NHDmRCMy.js.gz | ?? | 8388 | F0B1D2C36D0ABF174035062665D31342749EAF18EF0489B740F56B4464904B63 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/GlobalSearchPanel-DYkWlFLn.js | ?? | 8619 | 2F412F24A3EEC957B47DADFE633BE9EEC52E0071F451B76502A552537E53F53D | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/GlobalSearchPanel-DYkWlFLn.js.br | ?? | 2840 | 40E44C13196B5F8BAFE045E4142C21CDE508E2D8F5C57F0C08352CA4CC9415CD | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/GlobalSearchPanel-DYkWlFLn.js.gz | ?? | 3144 | 5EC66A81EB2DD62580016367AD4E04B84371E9363163FCC8FB2ACD1901295874 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/MigrationSettingsPanel-BvcQxUqW.js | ?? | 5402 | 21323F924847BB711362A0A2B5C89ECDB3233EC5339496D198A38726DF6CEEC8 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/MigrationSettingsPanel-BvcQxUqW.js.br | ?? | 1860 | 125FC37001912186309EB24530D1B94DED794CB5CE69F1C85F9124CBC63F25C8 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/MigrationSettingsPanel-BvcQxUqW.js.gz | ?? | 2056 | 884064AACAA9CA1D03D09D9B3CC971A6B4F9711E495FD61ED40AF93CFE3AC84F | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/MineView-D4uwK9hc.js | ?? | 21514 | 914B790183679D401EC19BAF4CEC1C57E979B13FC05C2E87CED7C8B69025F192 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/MineView-D4uwK9hc.js.br | ?? | 5299 | 44A335E59FA18ACC0B96EC3EF9CBD4C3733F6BD472DB8C8E960D29E0C7FFF414 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/MineView-D4uwK9hc.js.gz | ?? | 5805 | D45FC7803A5E7EE921A89971F43AE8267A8FFB7EEC89963D4255A14103FD8424 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/OAuthConsentView-BeIQDMDZ.js | ?? | 11996 | D0E4B0588A4A43402BB48AD2605026E2B2767E352D1EC049721173A9326F4A2C | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/OAuthConsentView-BeIQDMDZ.js.br | ?? | 3457 | 3D57CE0DC9385EFB9C20B3EEBED144D1402D3D70867EE6197DC721475A7D108B | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/OAuthConsentView-BeIQDMDZ.js.gz | ?? | 3717 | A10D9ECAB9146D42AA43A51A323AD725D70AB6A93B8AD87F96D0ADD28ADC125A | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/OAuthConsentView-CzFwQ7oU.css | 已提交且未修改 | 2884 | 7ACF715DA2F5D7528C1CA5846099F646D1AD0CDDF5A24C9572D9C5E9697FC01C | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/OAuthConsentView-CzFwQ7oU.css.br | 已提交且未修改 | 749 | 6A7EF5C5B00BC38F3EABDC718D7EF3FDAFDDD6A7F6B83C122B22960A16A550DB | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/OAuthConsentView-CzFwQ7oU.css.gz | 已提交且未修改 | 831 | 539962C22EFB6FD05D95B441EDE7AD2ECE53835AA7DEAC1229B19CD9556B2166 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/OwnerRecoveryPanel-DvmVEv0o.js | ?? | 2694 | F8E5FBF631BF584CD851EEBD6E025554BD3A8269E7BF6E1F4573FC0900E39953 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/OwnerRecoveryPanel-DvmVEv0o.js.br | ?? | 1076 | A4588B0FB5697B9E7015F76F1EBD85572E84FFD596142D10832EF70019BBEE64 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/OwnerRecoveryPanel-DvmVEv0o.js.gz | ?? | 1234 | F6C9446E2DCF5FF7B3B341A86132F18CDC01B48AA53C854A7A55DB71A7E89F84 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/ProgressView-Bsv9Bd68.js | ?? | 11067 | 464134BB382AABAAB3F422D9C5B3BE9DCF5065A072A51FE2E1B6F49D04231133 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/ProgressView-Bsv9Bd68.js.br | ?? | 3414 | 018FFB6A6237395BD4556DE6EC50A6A6B8F0FB6F9A9C0F41800C53EEBF258BF8 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/ProgressView-Bsv9Bd68.js.gz | ?? | 3721 | 492A62432D10097B88330E098929AA1EF03D241A07BF51502F1C3057AA0669D1 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/ProjectAiConfigPanel-d_pGsgl1.js | ?? | 16415 | EAC221BF7EED97CC3F5DF95A5C25325714B44AA55CE6C5EDE4FF8BB47CDB96A6 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/ProjectAiConfigPanel-d_pGsgl1.js.br | ?? | 4358 | AA4E179DFABC56C75A7D5E078980F8F1EC8241E91AB6173541C4928CB3C10928 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/ProjectAiConfigPanel-d_pGsgl1.js.gz | ?? | 4805 | 0843648C0D0B7817291E9B56C030FB4DEF043D4EDED5DB084BA80F5BC14CBA87 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/ProjectExportImportPanel-BBfwWWrM.js | ?? | 12230 | EA5D85BA7FE560EFB170004B6C9649FE566BEE07A5E3A98152FC1D79827A3328 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/ProjectExportImportPanel-BBfwWWrM.js.br | ?? | 3782 | 7D8D41D06A75CE65E9EE324520541BE0740639DF5B01CDC3F7566529E55DB1AA | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/ProjectExportImportPanel-BBfwWWrM.js.gz | ?? | 4090 | CBFACF4114BF6C534A384A875FA9A6576563AC4CFB2E7AC6EA46126C4B9B513A | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/ProjectHome-CP6kiNQv.js | ?? | 37474 | 1CA70174D2F3DCD302614EAA348768AFEE6FC4BCBC89C45301B0FF6F70C4FB48 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/ProjectHome-CP6kiNQv.js.br | ?? | 9063 | 92F8920AF7700CAC38F916A9689EA5940E50147E3E511B277FDD1013B4EFA9A2 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/ProjectHome-CP6kiNQv.js.gz | ?? | 9800 | 044F9298E96635D1E48ABAFF37C3F2308D116F954AA0B3AD32C4B2FF8CC95B14 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/ProjectsView-BdfsVcVc.js | ?? | 17936 | 23B11134351643B2A7C2CB00EE22B2A34B592A197E7E56267F2A1D07345D49A9 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/ProjectsView-BdfsVcVc.js.br | ?? | 5398 | 25E893B124B51267BE34013541A1993EA015A5B3896859F6046E2F07E529047D | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/ProjectsView-BdfsVcVc.js.gz | ?? | 5863 | 1EF3E0F7FB2C08C088D90F3F43A943AC87BEA5E82545F8ECD797DA951AD5D169 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/ProseMirrorEditor-C8mM9KkI.js | ?? | 18226 | AC3320C6C3C025CD77C46F2F099D816016D1AEB1B0A99C35893F298288C2745A | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/ProseMirrorEditor-C8mM9KkI.js.br | ?? | 5802 | FAB6EA298DDDC7B97A429EAFE15BAC6C6854D4A6A746B2451C4C1ECCB0D85F68 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/ProseMirrorEditor-C8mM9KkI.js.gz | ?? | 6151 | 5C22617680B22710616FF092F065E69BC935A5370DB92F446FB16D4F538E33C4 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/ProseMirrorEditor-EoabOCzU.css | 已提交且未修改 | 1833 | E6275B61D6A424359951D30B27377CD70D45E484B2DF19082D0B6A90A1036255 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/ProseMirrorEditor-EoabOCzU.css.br | 已提交且未修改 | 539 | 730139F890C7CF54A8234D13F53BC07309A3B0B646C9B15BBC7C4650C02EB788 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/ProseMirrorEditor-EoabOCzU.css.gz | 已提交且未修改 | 634 | 57B57629B504E1B97A84BB3149C371DA178CE1A40D89DCBAD83784F410235BDD | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/QuickCreatePanel-XqowRGsj.js | ?? | 5271 | 7D440869A986ED7EA89A2E076774C782F20AD600D9744A9F50CD5B929731B245 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/QuickCreatePanel-XqowRGsj.js.br | ?? | 1826 | EEBE231BFD2DB68502BB3978C6716CC0F723E926B7034F01CB4E43C5538C37B8 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/QuickCreatePanel-XqowRGsj.js.gz | ?? | 2036 | 8CF8364F02E71795DC0E72B6D9C3D9B45FB4EE08C4FD1CD39D379AEF232DBD8C | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/RecycleBinPanel-BAX4U8p-.js | ?? | 6262 | 5A36F2B9D9EA2309A76817EA285CE8D779B490F4F444E8275751824A1F2073EA | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/RecycleBinPanel-BAX4U8p-.js.br | ?? | 2212 | 4889684B6C6CFFEC530C2F2FA9BC0143C45FC98ACB263E914A2E2C9D2A7DF84F | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/RecycleBinPanel-BAX4U8p-.js.gz | ?? | 2440 | 48F20CA16FDDADFF0D3484380C0187A68D64E6F72F0EB82612B76D65DE7FC293 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/RuntimeStatusPanel-DpzHcM_G.js | ?? | 30189 | ED75070784A81F66D487F6470CDA9049497C3AD8A60294487979531C6EE245BA | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/RuntimeStatusPanel-DpzHcM_G.js.br | ?? | 6437 | 4449EBCCB5824FAC9B1D05C31D88013BA59CAD58C978B5A81800BE8EA358E9D6 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/RuntimeStatusPanel-DpzHcM_G.js.gz | ?? | 7202 | 1C9B3939E994D20747B186FDA99D7BD5A4722DB47ADCAB2AAB04F5063DEB5128 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/SettingsPage-B6JqXcWA.js | ?? | 20680 | 43238A43DBB63561F571127A47C8C6A75CA35E2921AED1C6AD64193265D36964 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/SettingsPage-B6JqXcWA.js.br | ?? | 4563 | 851A6D53E848D09224E57DD75CE7330AE660D3456EDF908FD8CBBD2241ECC840 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/SettingsPage-B6JqXcWA.js.gz | ?? | 5036 | C5CE85FEB026E4D97E744F01CA8455E5C11B4723FF724B3607EA54B59372757E | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/TableSampleRecordsDrawer-CULG79T2.css | 已提交且未修改 | 407 | B8A71B10C3DD01C89728032AB3E4FD1C4BD547AB576D951722D69F7A4BF8E174 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/TableSampleRecordsDrawer-CULG79T2.css.br | 已提交且未修改 | 209 | 72A130FE75E797AF2793B628227C791D7258CF606A4BF1E19553F5C026B27845 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/TableSampleRecordsDrawer-CULG79T2.css.gz | 已提交且未修改 | 256 | 28AA5AEC20EB82FA065545BF841333631820ABA6348157AFFC9C0085004A8778 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/TableSampleRecordsDrawer-Dyy1JL6G.js | ?? | 4636 | 8880637A1B4310BE4C12CD2B1381AB0ADB9FF595D9B33688A6E9E45FBF5FD60B | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/TableSampleRecordsDrawer-Dyy1JL6G.js.br | ?? | 1520 | 818E79B3C3AACB47A4AAAB834C684363EACEF28BE60BFA3BF64B1A46826F64A2 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/TableSampleRecordsDrawer-Dyy1JL6G.js.gz | ?? | 1655 | B69F9B5850318F1F0612538ADE44EE6FF6F3CB3630C9D5F368D7709513A1903F | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/TablesWorkspace-BR9t-P81.js | ?? | 331759 | 82E1C57020369C27F7068AC024CA0FBE9010C16DFD17E0806B31FE225B61865B | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/TablesWorkspace-BR9t-P81.js.br | ?? | 68261 | 584D482F908A09D1C39631F4098644238AE16EFD639666465801B75AD375338F | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/TablesWorkspace-BR9t-P81.js.gz | ?? | 79934 | 266A066158B03EC01B33C99C7E0EB43509140C7134C0007B55A0C7DCDDF94BD8 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/TablesWorkspace-jM6xfTHr.css | 已提交且未修改 | 35774 | 4DE9CE1E1B1D930A9A6C98AEB141EC8E9DCCC7FEF795CEB0628758721993DF3B | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/TablesWorkspace-jM6xfTHr.css.br | 已提交且未修改 | 5407 | DE2CAE9D643DAC205B2DD820369FC861D01636C4A6126DCEF54EEEBE6C9A5CF1 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/TablesWorkspace-jM6xfTHr.css.gz | 已提交且未修改 | 5758 | D2696E7C62859FA47A9596284AACA2E55C5BEDE449D458AD84E9A3A5418BE85C | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/TasksWorkspace-7aOaKMjw.js | ?? | 48006 | 6C34C1FB75E935A2CE5E75724C6C2F26524B348A8435DFFAB687C8C895A9CB89 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/TasksWorkspace-7aOaKMjw.js.br | ?? | 10650 | D4D4D5508F1287B6BC90D2FF9326C5F9AFFD21DF4B290256403F55C514C7B32C | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/TasksWorkspace-7aOaKMjw.js.gz | ?? | 11543 | 8478FE16FB8A7DA1E0A5E7D359AFB22122B983F474A8857E5D5BEBDA756D8965 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/WebhookManagementPanel-ahR_1zYq.js | ?? | 20622 | 83C80314A0164CC2B2472F537E1647C1B03DD391B05896E7C9516DA443325EDC | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/WebhookManagementPanel-ahR_1zYq.js.br | ?? | 5173 | 395B5DEC4D4F453F2F9281C0425567255315C17982209CE148804D9C73B4ECFF | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/WebhookManagementPanel-ahR_1zYq.js.gz | ?? | 5688 | CB24652926F82818EEC6C9748DEB0562B0836A3C81100132D53160012CE16453 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/WorkbookEditor-B9GBCMCt.css | 已提交且未修改 | 983 | 4952641AEDB555F8DF5A5F9F2307A88A10AAA7FDE54DB304BA3254E97EACE87C | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/WorkbookEditor-B9GBCMCt.css.br | 已提交且未修改 | 363 | 13A04B6E918C8FF9C8B4DA87F52C1E13A51A232126DA80801C0DB3B85980D323 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/WorkbookEditor-B9GBCMCt.css.gz | 已提交且未修改 | 443 | 7452AF496AC456FDA6141ABC492107AF87A7C9C7D5E63469691A0225025E92DF | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/WorkbookEditor-DRZwAnck.js | ?? | 65552 | E9FD94F48847C464BBB41A1F842E20AC57FB31F89DDAA88C7B8E63AAC5271E15 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/WorkbookEditor-DRZwAnck.js.br | ?? | 16055 | 2CC86FB503177A0506092CECBB5621B7877F386026357EBEB4EA852A4ACC7140 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/WorkbookEditor-DRZwAnck.js.gz | ?? | 17425 | 023BFA3CBAAA0A193FE9C74EAD4724ED2C92F6CB054B1A7A82559BC00B36C662 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/approvalHelpers-CiOh77kQ.js | 已提交且未修改 | 2120 | 6BD66E907F0F6896544CA4D622CB5E0F58F0547A37052A25EA5DF7EA7E73263E | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/approvalHelpers-CiOh77kQ.js.br | 已提交且未修改 | 770 | 49CB4E09D9564C823FD89C85E5195A543CE7F91F6F2CA4D1545F53A515413F98 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/approvalHelpers-CiOh77kQ.js.gz | 已提交且未修改 | 833 | 3DC246BB705CA197945ED2D6BCAD96B1F892FBA7BBBD9C617098467291A205BE | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/auth-en-DUW4pXzm.js | ?? | 5511 | EFCB692221E8374A79837C830A1343E52B2CF6177B670A6C6C53DCBEFCDEBB72 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/auth-en-DUW4pXzm.js.br | ?? | 1783 | 257A5BBA0AAB2C616FA543B8D583903FB732BA8BB9BB0888EA3E43E87C01F61E | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/auth-en-DUW4pXzm.js.gz | ?? | 1915 | 6FE891E05DF007E51672F342C68CC8E773B4634CCB8513964E8DF8F80C7A74EC | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/auth-zh-CN-DHpF--Zp.js | ?? | 5052 | AD6565FF0273B5BB1A31DEFB489BBB5A9AAF8A5BBBCE0FEFCDEA2DCA04ABB441 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/auth-zh-CN-DHpF--Zp.js.br | ?? | 1730 | F20A706D90772F0D8200C9FDFA3785496118C6D06272D9DD53A7FC864EA801C6 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/auth-zh-CN-DHpF--Zp.js.gz | ?? | 2100 | 12117A6D0AF3C49C5B2A2865FC22C50D5D1BBC32ED71489E87B3727BAF916492 | — | 未登记变更目的 |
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
| app/crates/nookrel-web/embedded/assets/executionHelpers-BrIbiQFc.js | 已提交且未修改 | 2720 | A63F610AC487353C3F1D8C4E446C9BE78171AF3407FEB8BF56B52060B2931DA0 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/executionHelpers-BrIbiQFc.js.br | 已提交且未修改 | 906 | 2FA205A47259CBDADD882A9117491576520F86702920D2C3937C9FAB03B81115 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/executionHelpers-BrIbiQFc.js.gz | 已提交且未修改 | 948 | D81EA06CC5389CFEF25F1673D28F5A2E581F5D596DDDD9FB52B072EFBEB087E9 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/feature-BXnkzvad.js | ?? | 611 | 5306797FCD2B78ADDBE6F84B393A2426A70273E1B21509BCF3AF440E9E281A20 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/feature-BXnkzvad.js.br | ?? | 297 | 881F7C40EC4CE53BFDD1F28003796AF421490802B69B5FA707370D3020C97290 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/feature-BXnkzvad.js.gz | ?? | 333 | 4C8F56102706F09B899114E14F058A6D7EA2DA77C7CBB461FBF02F6F85F6961A | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/index-B9aRHBwX.js | ?? | 74047 | 494ED96CB3B9B92646FEE850E4A615AB928E8B941B2521B3BC0CB91DBC2ECB98 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/index-B9aRHBwX.js.br | ?? | 25296 | BB7E2D4931F2B90F262400D7C421E617EE95D3856D0C5A4A0E6821811722B1A7 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/index-B9aRHBwX.js.gz | ?? | 26267 | 1E30E068A7182C731431225789581C162E246E947EBE5510593784B80DB06AA4 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/index-C5CfILJ8.css | ?? | 4871 | 6340CDFAE8C3EC9DBA53085EA400931975F6A7E0C137AF8C6349EF5CAF05B3B7 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/index-C5CfILJ8.css.br | ?? | 1255 | 9147939464A809F584491ABDFC61007544AF8140E2B2EBD562DFBF5888AB06CC | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/index-C5CfILJ8.css.gz | ?? | 1390 | 28705C3D02FAC6E3173980339A70E7100C2D000A86766BB414844669ACA5CC24 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/insightsHelpers-VDZ0oJyS.js | 已提交且未修改 | 2287 | 9C282AF00E2706BEECF0D3B2EFA815E3C5601C9ADB41C8F7457FA139876A00D7 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/insightsHelpers-VDZ0oJyS.js.br | 已提交且未修改 | 845 | F6E6249A660F3F2D3DFB46C2A51BB67CD59A1D0EB5697DF990A62FB3C60EAEB8 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/insightsHelpers-VDZ0oJyS.js.gz | 已提交且未修改 | 912 | C55956452A6D3AE2ABADF52F7B7FD32E673547C9FDAAAD3633FB9EDED1674375 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/locale-en-Cfl_5qrq.js | ?? | 129419 | D421C142FDF4DF28C24AE90C41D527044637A3D2740818B5BFF56E13E6E952FB | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/locale-en-Cfl_5qrq.js.br | ?? | 32317 | B0F56BF14B0C907B249F0DD08E1002DE1D0B55B4ECB30A5A9B9591D2B6146CD3 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/locale-en-Cfl_5qrq.js.gz | ?? | 34376 | 3BEE45AC4C9F187796AC271F17542EED143081F94B1942A24503D35569C3412E | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/locale-zh-CN-OygFjyOk.js | ?? | 129705 | 3305F89ACEA2E78FE281FFE557688FE8F4E3F56EF9AFB7399B1F678FA879CF4B | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/locale-zh-CN-OygFjyOk.js.br | ?? | 33283 | 2A88F05318CC3A1269AF8187E57F682C32F0370A13CB37091405926485246A5C | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/locale-zh-CN-OygFjyOk.js.gz | ?? | 37640 | AAD67D3272863654B9592E898D436A71E2464A538C0689397063AE83C117A9AD | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/policyHelpers-DIEqDAus.js | 已提交且未修改 | 4686 | FDDC67E027C06DB95BD3B7DFF4A1A3C5491F507FF86430F857FFBEF754ED2E6A | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/policyHelpers-DIEqDAus.js.br | 已提交且未修改 | 1375 | 431BF58192991273D15F0287E5CFE9EDCFE330F0FACDA5F2FA09D70BCE3E4EFE | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/policyHelpers-DIEqDAus.js.gz | 已提交且未修改 | 1467 | CEC0E518BFA0C0C019954335B1E960B187A72DDEE38676DD28A7C6227E3B3850 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/rolldown-runtime-P3Pd_6ND.js | 已提交且未修改 | 220 | 2C55C133304E5E5F2CCCFDB0CF7DE66D8EE0F14725202FD1533084FE9F2F300E | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/rolldown-runtime-P3Pd_6ND.js.br | 已提交且未修改 | 164 | E6A096EA1956FC4AF0C4B41091517E1FF6C4A81AADF8FF81BB58C231B54F2B91 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/rolldown-runtime-P3Pd_6ND.js.gz | 已提交且未修改 | 196 | 4A0DCF77E9441AC98C59915D4E8E6194D368F2397AB0C8F52FE181FA5D52B27A | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/tableBlueprintHelpers-45SXFGa5.js | 已提交且未修改 | 1851 | D034FA012CD88EF121C52F20CF26EC4F3742A4EBB2597C100F49B81AA69C7C0A | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/tableBlueprintHelpers-45SXFGa5.js.br | 已提交且未修改 | 787 | 4459862D6A4BBE35CBF8422455D89F1415ED4F59515A2960719C7EB0C7B30970 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/tableBlueprintHelpers-45SXFGa5.js.gz | 已提交且未修改 | 855 | A2AC2F9885EB74FC20064F98A9FC205937749BDC9B48F508FE91F793E32803CE | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/tables-en-Bra-Z6Vi.js | ?? | 36355 | 7515FBE75FA77008C6B363E9FBF97279F80A23908D18D738613D3F1622BDF495 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/tables-en-Bra-Z6Vi.js.br | ?? | 9001 | 6F0086A76DBCEAF918C7701D0EEDC3EB11ABA1A4BA783A98832BD24AFA1A3C6D | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/tables-en-Bra-Z6Vi.js.gz | ?? | 9381 | 683ADED280EB6AE512ADB5F2BD637592196BB6D467E6C9FFE8EC578172A0B403 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/tables-zh-CN-FYmpyGod.js | ?? | 36736 | 3CFAE8193B57B83D5EA7C5A5D3EE255E5D8F54252F6331B54168818CE7F5E760 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/tables-zh-CN-FYmpyGod.js.br | ?? | 9464 | 868F54E64FE70B65167A6007B5BA6BB5B5A9EA96AB08B864F88619FC52AC1960 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/tables-zh-CN-FYmpyGod.js.gz | ?? | 10609 | 8AD1874F7CCE9D7A61B199A4044FD3D28E030DB510C43B08437E91C2807B1AB5 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/workbookCalc.worker-BTEg_xj7.js | 已提交且未修改 | 1072 | F8175536972AF2AF37A619C71663BF58661E742CC5CBE93B904C17612038CE4E | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/workbookCalc.worker-BTEg_xj7.js.br | 已提交且未修改 | 525 | B7D53B90627D43CDF578826FD0E5DE4811C29A7B0DD5242B84437613CD85D97D | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/workbookCalc.worker-BTEg_xj7.js.gz | 已提交且未修改 | 581 | 1A6BCF5CF6F390D7D62B7C5DFD88B72ADEFB6BC77AD8BF55F80C58E78610D7E4 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/workbooks-en-Dg6dk6IC.js | 已提交且未修改 | 6872 | 9390ECA3BE47E2FF1D2A7BC577FD4AE81094E495CFD54E79B4AE26BD9FB057F9 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/workbooks-en-Dg6dk6IC.js.br | 已提交且未修改 | 2079 | 44DBE75D77C3437376D75D685AAE2073F4FED307A54587371478D5ED3A0E4CF4 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/workbooks-en-Dg6dk6IC.js.gz | 已提交且未修改 | 2191 | 67E7984AD7C387716C38DCE45A0D38DC1ABE1A832C8B14AC553342A8B221D59A | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/workbooks-zh-CN-Bhk7_PSI.js | 已提交且未修改 | 7141 | 8BA38D053965C3226A3BA8BF128C8035819A27A8F89E6C55674CF39A12455EB0 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/workbooks-zh-CN-Bhk7_PSI.js.br | 已提交且未修改 | 2313 | A518C789B0832E43E505E8D8560768E0D808D9DBD3C55ADA496D5673B69EE99F | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/workbooks-zh-CN-Bhk7_PSI.js.gz | 已提交且未修改 | 2735 | EF3C67FF6694BB2DDCDF5CCDB6C805D9517657E87882A6E7DEEB9B31F38BB0BD | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/index.html | M | 394 | F4291C69B6F912AE9FEA11D92332DE1BE712778367D3249F5EDE3D97033B65ED | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/index.html.br | M | 177 | A4E1565AEAA4E6ADE2689EF96842B53F6CE2A47E00A110608E580295DD0F7D0C | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/index.html.gz | M | 270 | 7714A24F0C04070C444E23A0042E3B8E8C3A78C5DCF628C8DD0AA482BC01C013 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/nookrel_domain.wasm | 已提交且未修改 | 509288 | E1FAC2741397000A07136D1E251B5B94250AC6D5EA5303244DC0DCF794F135D4 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/nookrel_domain.wasm.br | 已提交且未修改 | 143903 | 4BCC5EA2955B7AEF2869F79A9AB4B263844525788335A15E082C4C4E6AA89C44 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/nookrel_domain.wasm.gz | 已提交且未修改 | 161239 | 6FEF140AA3242A85102D0917935E3CDB888987FC1D5960B78432E2DCE4A2339F | — | 未登记变更目的 |
| app/crates/nookrel-web/src/activity_api.rs | 已提交且未修改 | 4490 | 2C0D8F0230F3CF78F07FA45544C377A3DDC15427FE06D00197595EAE88AE8E47 | — | 未登记变更目的 |
| app/crates/nookrel-web/src/agent_dispatch_api.rs | ?? | 19830 | E9D0FD39D89BBCA10C0DCA8CD73443D29B8FA9ADC6971F211B16469DA5B96CBE | T143 | T143: trigger summary-only signed agent_dispatch.created outbound webhook on dispatch |
| app/crates/nookrel-web/src/agent_mgmt_api.rs | ?? | 22751 | B3B0C60369FB057497DCFF7E0F2EA7948A74C79F58B62073C2CD5D363207A0FC | T146 | T146: reconfirm-service-identity route |
| app/crates/nookrel-web/src/ai_approvals_api.rs | 已提交且未修改 | 18871 | 8A152D52661126103915BC76698C82842600A39798154F0938AE96B0EAEFDDC6 | T119 | T119: Axum approval HTTP endpoints (list/get/approve/reject/revoke/verify-commit) |
| app/crates/nookrel-web/src/ai_autofill_api.rs | 已提交且未修改 | 10433 | 554308AD43913D902805C2FB959219220C5AAB5C2330AA445D1944ABD5EAF3F9 | T126 | T126: Axum autofill config/run/states endpoints |
| app/crates/nookrel-web/src/ai_change_plans_api.rs | 已提交且未修改 | 16903 | D1F0C701F1727F00FB1A0535DBAD788412D5C3DF19FDEAEA84DB016F064594AF | T119 | T119: submit-for-approval integration with AiApprovalService |
| app/crates/nookrel-web/src/ai_context_api.rs | 已提交且未修改 | 5795 | 02A6EF431233C6A504630781F2DC7ADE003DD7838DFC73BEE4BB7CDC9E25D579 | — | 未登记变更目的 |
| app/crates/nookrel-web/src/ai_documents_api.rs | 已提交且未修改 | 10318 | 68A741F2A56B83C3C3EF212E8B4E67EE2A209D2C2930687CF3EBEF70A7AAF898 | T123 | T123: Axum AI document edit/report/data-check/session-to-doc/freshness/refresh endpoints |
| app/crates/nookrel-web/src/ai_embeddings_api.rs | 已提交且未修改 | 10246 | 8887B9E4172009446540F08B76D39DF9BB7441294FFCA9D152546964B2E14E01 | — | 未登记变更目的 |
| app/crates/nookrel-web/src/ai_execution_api.rs | 已提交且未修改 | 10484 | C49E8F1B5FC180A7FA944E596D118F4BDB3CCFBCE61F75141D81B54EFF06A394 | T121 | T121: Axum execution run endpoints (list/create/get/cancel/retry/restore) |
| app/crates/nookrel-web/src/ai_file_analysis_api.rs | 已提交且未修改 | 11474 | 7393CBC02BCF4745AD64A29445A9B8A2C4ADBC3EBF373E7C1B7CEEAA9B09F45E | — | 未登记变更目的 |
| app/crates/nookrel-web/src/ai_insights_api.rs | 已提交且未修改 | 21300 | 3BF744C10F10B3417215815D83B773E64CBEE1104C7E81F6BEEC48C4723907C1 | T128 | T128: Axum home summary, weekly report, risk analysis & full-workspace planner endpoints |
| app/crates/nookrel-web/src/ai_model_api.rs | 已提交且未修改 | 33088 | A935B19138051025CC88413B44492B3EBF0ACB180AE0B479D4B2E2CF6CA4BE0B | — | 未登记变更目的 |
| app/crates/nookrel-web/src/ai_planning_api.rs | 已提交且未修改 | 12475 | 69992E2791B96A2CACEE2BB29C3DE09002AA793FB2DAF726C2CCC913CF728062 | T122 | T122: Axum AI project-plan preview/items/commit & doc/session to-tasks endpoints |
| app/crates/nookrel-web/src/ai_policy_api.rs | 已提交且未修改 | 9322 | 3518BACD6BF271D3B90D2B9E360D69610B6EB6E9FBAA81BCA2E3B2916066657A | T120 | T120: Axum pre-authorization & policy adjudication HTTP routes |
| app/crates/nookrel-web/src/ai_sessions_api.rs | 已提交且未修改 | 21553 | 7292D316A00AC6D1368FA40661FC96FB118E38FEEC05BFA80915CE744FF1608C | — | 未登记变更目的 |
| app/crates/nookrel-web/src/ai_table_blueprints_api.rs | 已提交且未修改 | 15794 | 39BC534F9C2EC59E1A1BEC7FA1EB3249DC8081775C8D38694FA70487DE0C3D0D | T124 | T124: Axum blueprint preview/get/commit & sample-records list/promote/delete endpoints |
| app/crates/nookrel-web/src/ai_table_ops_api.rs | 已提交且未修改 | 13428 | 5FB241D11C9F5F95D432D54AD211A6431B33A1490DE341E3F12EDB1B37371C39 | T125 | T125: Axum AI table query, batch preview/get/commit/retry-failed & errors.csv endpoints |
| app/crates/nookrel-web/src/ai_tools_api.rs | 已提交且未修改 | 9535 | B9CCF23F89EE0ED794118D2ECF3C9029D518C655F5131EA3C16AE7FF09C103F4 | — | 未登记变更目的 |
| app/crates/nookrel-web/src/ai_workbooks_api.rs | 已提交且未修改 | 13758 | 1BE94BEBC9DF3BDB978AE2144251B3E4639BED58451099F2ED5A10D4E82F340B | T127 | T127: Axum AI workbook ops preview/get/repreview/commit & export endpoints |
| app/crates/nookrel-web/src/auth_api.rs | M | 78715 | 617234B85658821A68CBDB590CB70C3E97B7CBA296C72083F6E4D6F3188B4445 | T151 | T151: wire OpsStatusService into AppServices |
| app/crates/nookrel-web/src/automation_api.rs | ?? | 14795 | AE517A8C980AA5C6417AFF43621BA66DA365A93E59A966A6156077B61E1D7524 | T145 | T145: HTTP routes for templates catalog, from-template instantiation & dispatch-event |
| app/crates/nookrel-web/src/backup_api.rs | ?? | 26409 | 3E607C0E8C9E257D541890B8200CBECC671F6FE0777B39E272F47FD0C05213C0 | T150 | T150: root_admin endpoints POST /api/v1/admin/storage/gc and migration-prepare |
| app/crates/nookrel-web/src/comment_api.rs | 已提交且未修改 | 10702 | 881C1EBF63C7E6F7C8FB2C08AD86F18BF6FC5CBB4B4F78C4BE0A46C2A4E417DA | — | 未登记变更目的 |
| app/crates/nookrel-web/src/doc_api.rs | 已提交且未修改 | 61202 | 82B49B42D585A0D0CEA649882AF7E8A8A1161CF253E38152A723157CC1065635 | — | 未登记变更目的 |
| app/crates/nookrel-web/src/events_api.rs | 已提交且未修改 | 17196 | E271B325852B08409FE8B9191F087B450250061F84553830D42D99C66011DDD9 | — | 未登记变更目的 |
| app/crates/nookrel-web/src/exchange_api.rs | 已提交且未修改 | 27886 | 1B4303624BB83B517E427620ED068FAFE0F1AC0E063B927A40F4F5AE9AEDEB79 | — | 未登记变更目的 |
| app/crates/nookrel-web/src/file_api.rs | 已提交且未修改 | 31768 | D6F7681447C7C548C18BDBB17F9D3725447D3243D55AB76B77D2A3B9400C106D | — | 未登记变更目的 |
| app/crates/nookrel-web/src/generated_assets.rs | M | 61879 | 089706ED34A6EA23848E4F39A942E4ACBEE5D466834B23A63A6ABD910B474B7A | T136 | T136: synced precompressed embedded web asset manifest |
| app/crates/nookrel-web/src/lib.rs | M | 30748 | 1556959C128FF25A39ADC53ED8C07F1A82A6355A0A19C4882D634E466A7F3FA2 | T151 | T151: merge ops_status_api routes & ops_telemetry_and_degraded_gate middleware |
| app/crates/nookrel-web/src/mcp_api.rs | 已提交且未修改 | 20856 | 5689DF0EB6A3433EE8B6E2D1A60F3614D242E4E96FAEE2B2B85F233CC518FA9E | T136 | T136: accept both dedicated MCP tokens & OAuth 2.1 access tokens with audience enforcement |
| app/crates/nookrel-web/src/mine_api.rs | 已提交且未修改 | 1656 | 3DD89772587DA585E2E879832C83261D38AB72E5B423AE45365693FDC900ED9C | — | 未登记变更目的 |
| app/crates/nookrel-web/src/oauth_api.rs | 已提交且未修改 | 21178 | 3FBC650A706B718D1C17B4A21AAAC766AD6720535AD325ECEC712356C2FF5003 | T136 | T136: Axum OAuth 2.1 discovery, register, authorize context/decision, token, revoke & delegations routes |
| app/crates/nookrel-web/src/offboarding_api.rs | M | 14122 | 1C96C9E9FA6E47FBD3594CA80729A00DAD596B93C97FBEBE7FC947714AB632EE | T146 | T146: workspace-settings & service-identity reconfirmation endpoints |
| app/crates/nookrel-web/src/ops_status_api.rs | ?? | 9529 | 9E12B7505F9A7FE490AE24FD505E724385FA86E1D22EC37ED28C059F43CF247D | T151 | T151: root_admin HTTP endpoints for /api/v1/admin/status, alerts, logs & audit |
| app/crates/nookrel-web/src/progress_api.rs | 已提交且未修改 | 5116 | D4099E5FCA31786505B79270F20260ACF39FC63A2F1EDCE57B765ED9C89A66D5 | — | 未登记变更目的 |
| app/crates/nookrel-web/src/project_api.rs | M | 26246 | F62BD6AD48E82A072256C8D3CF8FFEB5F05B811728993B0D646B0A36BC50CAA2 | T147 | T147: include_archived listing support for authorized archived project export |
| app/crates/nookrel-web/src/project_export_api.rs | ?? | 16420 | CFA4BC37565871875FC32578765C25A9412DDCD600A98D6BA983A49A9E454F32 | T147 | T147: HTTP routes for project export, download, verify, import, confirm-permissions & full recycle bin |
| app/crates/nookrel-web/src/project_template_api.rs | 已提交且未修改 | 9849 | DCDC9549CA8C7C598039FB7157703384F7F519004A476B241772F4CA19B3DAC2 | — | 未登记变更目的 |
| app/crates/nookrel-web/src/rest_ext_api.rs | M | 121859 | CFAA0971408C5BB6D10DFECA3F45E699D85216294C82311C9081A604420A8A09 | T142 | T142: REST ext deliver/deliveries routes + 1:1 OpenAPI 3.1 entries |
| app/crates/nookrel-web/src/rest_ext_files_exec_api.rs | 已提交且未修改 | 22920 | E28EA0FCBC6DD7A58CCD478E9E3049117E0D5FD6FBB599AB7195DCFAF34B1CE4 | T134 | T134: 15 REST files & execution/recovery endpoints |
| app/crates/nookrel-web/src/rest_ext_tables_api.rs | 已提交且未修改 | 22838 | 9D2A955B67334AA1705CABFC132A5E486A91BC708BF5DA2B368415B64E063BC1 | — | 未登记变更目的 |
| app/crates/nookrel-web/src/rest_ext_workbooks_api.rs | 已提交且未修改 | 21543 | B47425EF63596ED617703DFC3FE22CBE9625F7B5444867BD2227A28E72ED31E3 | T133 | T133: 11 REST headless workbook endpoints |
| app/crates/nookrel-web/src/search_api.rs | 已提交且未修改 | 5886 | 2930D98A443EAFFD592CC7E20A4D8765088B44726270C8AE8CDB3F6D464181E8 | — | 未登记变更目的 |
| app/crates/nookrel-web/src/table_api.rs | 已提交且未修改 | 144042 | D7CA5133509C7EA8D8BC8E64648505C574D4575EA414023A70E89E6F0B0E4471 | — | 未登记变更目的 |
| app/crates/nookrel-web/src/task_api.rs | M | 35945 | 9AE55E064F704D2FA35AF2F433363C9E69A47355801BEFE561ECCE267A579908 | — | 未登记变更目的 |
| app/crates/nookrel-web/src/tower_migration_api.rs | 已提交且未修改 | 12794 | AD3D01C06CB72E1B67DC9D13A9F647263E76ECB73707EB4329FC1D2AB19D4C10 | — | 未登记变更目的 |
| app/crates/nookrel-web/src/webhook_api.rs | ?? | 18381 | 652B64B165F516EE6AFF0FC88AB6BB6E3DBA4DE4B0542709E0F871F02B8D870C | T145 | T145: dispatch accepted inbound webhook events to enabled automation rules |
| app/crates/nookrel-web/src/workbook_api.rs | 已提交且未修改 | 113521 | D315E43E5BBC638436A30E8498041CE6383740E63A72C19340EC7F30628B0B6F | — | 未登记变更目的 |
| app/crates/nookrel-web/tests/health.rs | 已提交且未修改 | 7206 | EDAB0BF4082D0D7AD2E0F508DFD70AEF1EC0C1A784B3818A900521CFECB45653 | — | 未登记变更目的 |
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
| app/crates/nookrel-web/tests/t048_offboarding_agents.rs | M | 11646 | 2DEEBDD7AF3FD792B4AC20B6DC374B4BBC22835A4402534A25C9D4CEE82D0E3F | T146 | T146: align T048 regression with explicit service-identity reconfirmation |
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
| app/crates/nookrel-web/tests/t119_ai_approvals.rs | 已提交且未修改 | 58797 | 42EDA341B9ACB603719B3E9DA3E4149208FDD3EE881DA6F9E5CA05289C41F73B | T119 | T119: 10-scenario HTTP integration tests with BusinessTablesSnapshot zero-write assertions |
| app/crates/nookrel-web/tests/t120_ai_policy_preauth.rs | 已提交且未修改 | 39915 | CDDD44E08A648A3A4F605E750184B966670B3410255031DD3BE49F84A1693DF2 | T120 | T120: HTTP integration tests for precedence, split caps, unset overwrite limit, forbidden rules & zero-write invariant |
| app/crates/nookrel-web/tests/t121_ai_execution_browser_agent.rs | 已提交且未修改 | 39956 | 73138E87EB987F11EF05B3AD205A9F94522B2103FDC7524DC0B476ADE58D7C0A | T121 | T121: HTTP integration tests for browser-Agent write gate, readback, partial failure retry, batch restore & Activity attribution |
| app/crates/nookrel-web/tests/t122_ai_project_planning.rs | 已提交且未修改 | 25986 | A9FF09D8A4623075788F4DB4205A0C5C45634EB65211A69AA837D2F642B9AA1F | T122 | T122: HTTP integration tests for project planning, partial cancel, assignee guard, idempotent retry & doc/session-to-tasks |
| app/crates/nookrel-web/tests/t123_ai_documents.rs | 已提交且未修改 | 30243 | FE4FC25AC0BDC79966BFBA0ADAF9DBA490E8D5683E6485487658506663E62169 | T123 | T123: HTTP integration tests for block isolation, source staleness conflict/refresh, unconfirmed inferences & cancel zero-publish |
| app/crates/nookrel-web/tests/t124_ai_table_blueprints.rs | 已提交且未修改 | 21330 | D0874E966F1464F55489DE1A1A54166708516B814F1D6FCFDF6C61B664CA3927 | T124 | T124: HTTP integration tests for blueprint preview/commit, cycle error, sample isolation, idempotency & rollups |
| app/crates/nookrel-web/tests/t125_ai_table_ops.rs | 已提交且未修改 | 25810 | C8C2D40F464CEA52879B53BC11386C731FDD42F92CA344DE2917BF39C6F28B84 | T125 | T125: HTTP integration tests for deterministic aggregates, frozen targets, manual protection & retry-failed |
| app/crates/nookrel-web/tests/t126_ai_autofill.rs | 已提交且未修改 | 25209 | 151A08156D63040C8BCFBBEB417867BD386C42ED4A5166D4CB167AF2406F01AB | T126 | T126: HTTP integration tests for autofill config, manual protection, dedup, invalid type, quota & agent approval |
| app/crates/nookrel-web/tests/t127_ai_workbooks.rs | 已提交且未修改 | 24195 | 2E74F5A969328A3909B098C26031EBBBE5BCF89A3AC63909DB3FF4890954E255 | T127 | T127: HTTP integration tests for workbook ops, conflict/repreview, range isolation, recalc & XLSX export |
| app/crates/nookrel-web/tests/t128_ai_insights.rs | 已提交且未修改 | 30756 | 98810724860254C0872F3F3A9148F2B4A358A1B211FA29B830E262CE4AC9F3B8 | T128 | T128: HTTP integration tests for home summary, weekly report, risk analysis & 6-resource workspace planner |
| app/crates/nookrel-web/tests/t129_rest_gateway.rs | 已提交且未修改 | 28296 | 9520CA3A4D078ACCBAD313A67048625D98A68FBE422BBFF24DDF5AB7736361BE | T129 | T129: HTTP integration tests for REST gateway auth, channel isolation, bilingual errors, pagination, idempotency & rate limits |
| app/crates/nookrel-web/tests/t130_rest_projects_search_progress_activity.rs | 已提交且未修改 | 31586 | E3A9D53160573255B4A6C2C917AD694C34BC28AE8B80323895C08C7CC87FA1A6 | T130 | T130: HTTP integration tests for REST T130 endpoints & Agent project creation governance |
| app/crates/nookrel-web/tests/t131_rest_tasks_comments_docs.rs | 已提交且未修改 | 25171 | F0D56266BCDC8BA10071992A2B7ADD6214D96A81AC80555635EA456FE1234087 | T131 | T131: HTTP integration tests for REST tasks/comments/docs, version conflict, approval zero-write & agent-task complete 409 |
| app/crates/nookrel-web/tests/t132_rest_tables.rs | 已提交且未修改 | 30949 | BBCD17F462ACC8334950C71A28A3BCED1BB4A300F193F2916D1A3718A937039E | T132 | T132: HTTP integration tests for REST tables allow/deny matrix, web sensitive-redaction parity, formulas, autofill & export |
| app/crates/nookrel-web/tests/t133_rest_workbooks.rs | 已提交且未修改 | 22992 | 76F36035116660D058316CC9DC394DEA5AC2038BC01813D4EC7F392F80CF9902 | T133 | T133: HTTP integration tests for headless REST workbooks, conflict, approval, recalc & XLSX/PDF export |
| app/crates/nookrel-web/tests/t134_rest_files_exec.rs | 已提交且未修改 | 29561 | 4ECB14CB9BF38B9F0F912A5FD9885D69D174EB7970F221D95FC88F5CC1239314 | T134 | T134: HTTP integration tests for REST files, revoked download, paginated runs, expiring refs, cancel/retry & restore-request |
| app/crates/nookrel-web/tests/t135_mcp_streamable_http.rs | 已提交且未修改 | 30968 | D8B8B0D9CBF5582C251C0B3F2D9E925564DD1ABE75D4907CB3C6752E57782BD2 | T137 | T137: scale pagination assertion with T137/T138 tool catalog growth |
| app/crates/nookrel-web/tests/t136_mcp_oauth21.rs | M | 39941 | BF4500C9B953FE0FCCDF1DE8EF5EB75785B8C2EBFB3BD8FC5E69C37C02ACA440 | T136 | T136: HTTP integration tests for full MCP OAuth 2.1 + PKCE + delegator downgrade matrix |
| app/crates/nookrel-web/tests/t137_mcp_rest_parity_collab.rs | 已提交且未修改 | 39807 | AF8F8FA8CE9D781ECEAA06CE166D922CCCFDACF927888E453C2E18834343FD02 | T137 | T137: live single-port dual-channel REST vs MCP (Bearer + OAuth) parity tests |
| app/crates/nookrel-web/tests/t138_audit_hardening.rs | 已提交且未修改 | 31258 | 1A0A99CAAB292CD5D7CDAE43E3783B6BDC55981D7A469720E0692A04A2B6BACD | — | 未登记变更目的 |
| app/crates/nookrel-web/tests/t138_mcp_rest_parity_data_exec.rs | 已提交且未修改 | 55316 | 90529AB4226C9EF3B53BCE2EBCC24CCF16F35FBF6E9508E711B879D817C9F197 | T138 | T138: live single-port dual-channel REST vs MCP (Bearer + OAuth) parity tests across tables, workbooks, files & execution/recovery |
| app/crates/nookrel-web/tests/t139_agent_api_mgmt.rs | ?? | 33561 | 88C4B56230F24FB175DB8BA55D3969DE94CF2454249737E617B0B4C07872E04B | T139 | T139: HTTP/REST/MCP/OpenAPI integration tests for T139 |
| app/crates/nookrel-web/tests/t140_agent_dispatch_http.rs | ?? | 30264 | 7AE0CBD43E2BEB7372D00F3458841255C3D59547E6D9620C080603CA598B3DA2 | T140 | T140: HTTP/REST/MCP concurrent claim race, 429 poll rate-limit & OpenAPI parity tests |
| app/crates/nookrel-web/tests/t141_agent_lifecycle_http.rs | ?? | 24496 | 7EC4181FAB558D6A0045A837BD09BF4DC6FBE9E37BB5874625B6F60C10136DB0 | T141 | T141: HTTP/REST/MCP lifecycle & OpenAPI 3.1 parity tests |
| app/crates/nookrel-web/tests/t142_agent_delivery_http.rs | ?? | 33039 | 66CA893006DE362379F70BB5B965844C1440AE7C7386B172DB17CB795C147C72 | T142 | T142: HTTP/REST/MCP delivery lifecycle & PRD §11.2 7-group parity tests |
| app/crates/nookrel-web/tests/t143_webhooks_http.rs | ?? | 22959 | 0E56EC188CD23442E5F2366F648BA1A39CC8C91C2FC614F193B3411DA4ED3A44 | T143 | T143: HTTP integration tests for outbound/inbound webhooks & agent dispatch claim trigger |
| app/crates/nookrel-web/tests/t144_automations_http.rs | ?? | 13543 | 7F255481B96D62DC67BC0C8A24BAFDBB94000216F849C612A431CA27A590665B | T144 | T144: HTTP integration tests for automation APIs & RBAC |
| app/crates/nookrel-web/tests/t145_templates_deps_http.rs | ?? | 15678 | 337D81FC98FF015EEF0D0D4E836E3AE4D90BAA78AF507ABF89900F404DC4A62C | T145 | T145: HTTP integration tests for templates, triggers & delete-field preview |
| app/crates/nookrel-web/tests/t146_integration_handover_copy_http.rs | ?? | 28499 | 13EB85DDC47AD6A79576B83846C2524E848D50B281A44860F2D9E9F381CC2839 | T146 | T146: HTTP integration tests for T146 |
| app/crates/nookrel-web/tests/t147_recycle_export_import_http.rs | ?? | 16975 | 3A546B7F61016D0E8ECFEB0DDD5E78FFF80B04282A765E89F58ECDF786654A79 | T147 | T147: HTTP integration tests for export/verify/import/confirm-permissions & recycle bin |
| app/crates/nookrel-web/tests/t148_backup_chain_http.rs | ?? | 17557 | 60DAC10D3549475DB8E57E6C1E8E25828A75CC0D6825E762BD22E69019D53B29 | T148 | T148: admin HTTP RBAC, run/verify/export/prune & audit integration tests |
| app/crates/nookrel-web/tests/t149_site_restore_http.rs | ?? | 18596 | A43290B96138F77C11C8EE4A3F5E139D5B3C0834A30066362E154261A5121B5F | T149 | T149: HTTP integration tests for restore flow, owner recovery, quarantine & RBAC |
| app/crates/nookrel-web/tests/t150_gc_and_migration_http.rs | ?? | 10578 | E613523DB42D33AB22190F2ED3398337BC1EC2D794F933244B894E637BC5E548 | T150 | T150: HTTP tests for storage GC, migration-prepare freeze & RBAC |
| app/crates/nookrel-web/tests/t151_runtime_status_alerts_http.rs | ?? | 12439 | E72AFC918B87A597100E4E1E01F3BA96275523337B6BF44AB07846BBB12423BC | T151 | T151: HTTP RBAC, request_id trace scrubbing & degraded-mode CRUD/restore availability tests |
| app/crates/nookrel-web/tests/t152_cross_channel_security_audit.rs | ?? | 56940 | 9EF2F4CB6E7A1B8DB9FF5035C1F8A4968B9414750C8C5183FD5F166E0640CF84 | T152 | T152: comprehensive cross-role/project/channel zero-leakage Rust security matrix test |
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
| app/docs/conditions/T004-外部条件与预算登记.md | M | 95657 | 38FDEE2F590CCE39C7088864A756806EA0A49098DCEB917216CD30BA99C7FC1F | T148 | T148: rendered external conditions register |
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
| app/docs/conditions/ec17-mcp-client-precheck.txt | 已提交且未修改 | 1497 | 9F59C0A25522AE963395DCBDD7AD283A96AC2BAE9AFE1627D96FE163EAA14E3D | T135 | T135/EC-17: precheck evidence for MIT @modelcontextprotocol/sdk 1.32.2 & locked rmcp 3.13.0 |
| app/docs/conditions/ec18-oauth-mcp-client-precheck.txt | 已提交且未修改 | 1651 | C81025C83B75A30CEA48ECF599284776740F03ABC61692A52351456598861B95 | T136 | T136/EC-18: user authorization & precheck evidence for MIT @modelcontextprotocol/sdk 1.32.2 OAuth + Playwright |
| app/docs/conditions/ec19-webhook-loopback-precheck.txt | ?? | 1011 | 109F2849C80C7DB46375BD2A04DF0C5EA5951E30000591201F87BA1679E297C9 | T143 | T143: EC-19 precheck verification evidence |
| app/docs/conditions/ec20-backup-host-precheck.txt | ?? | 1079 | 7A6B412FA089ADB0EEFFB90363F996588143B0D15FFEB98B95ECC19648EF645E | — | 未登记变更目的 |
| app/docs/conditions/ec21-desktop-browser-precheck.txt | ?? | 872 | DB4F8E225450057FD1E648B29806A03FD03C99EC6DC157EC762CC598B8FAC28E | — | 未登记变更目的 |
| app/docs/conditions/ec22-baseline-host-precheck.txt | ?? | 1064 | 58BCF62C2ABA17802F4063688B393B8F86673BC46641A2FD1E47F8495B59204A | — | 未登记变更目的 |
| app/docs/conditions/ec23-loadgen-host-precheck.txt | ?? | 1104 | 8934BD76AA8220DE8F43F7D28E093EC0A176B95379483DD3FE07AEA56E40FF35 | — | 未登记变更目的 |
| app/docs/conditions/external-conditions.json | M | 66159 | DB18F8217401182D4CA03BA737742770BB07432A11F7D0ED1895DC7EF9702B6F | T148 | T148: activate EC-20..EC-23 with user authorizations and precheck evidence |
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
| app/web/e2e/t048-offboarding-agents.spec.ts | M | 7280 | 4932AA883E2817AAA4FA3E835976BDADA9D637CD703688D594E2112CDB6B8502 | T146 | T146: align T048 E2E regression with explicit service-identity reconfirmation |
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
| app/web/e2e/t119-approvals.spec.ts | 已提交且未修改 | 19640 | ABEE897C53DDBF3017BA02E23FEE55D32836A9ED2C8734AD310F1D01492ADF20 | T119 | T119: bilingual Playwright + axe-core full-stack E2E suite |
| app/web/e2e/t120-preauth-policy.spec.ts | 已提交且未修改 | 14707 | 1C902791B0ADF91F0C0116239EABC01E1DFE7EB3C45E80B08EB2447234FF1E61 | T120 | T120: hermetic bilingual Playwright + axe-core E2E suite |
| app/web/e2e/t121-execution-and-browser-agent.spec.ts | 已提交且未修改 | 21278 | 5E9F536B0F1E45DC1DC3C96C909640D436BC642BE491672EA6FC1A85F76F14F8 | T121 | T121: hermetic 3-context bilingual Playwright + axe-core E2E with real Browser Agent |
| app/web/e2e/t122-ai-project-planning.spec.ts | 已提交且未修改 | 12090 | E41C0AFBCB1DB503ADE26F6CDCA828EF6445770A969AF8A0D415E5422142436D | T122 | T122: hermetic bilingual Playwright + axe-core E2E suite |
| app/web/e2e/t123-ai-documents.spec.ts | 已提交且未修改 | 15318 | 8A2D0FBDE935D2C1F80091A17064D7104F97D38BDBDD2F4D4DBDEFDF22348568 | T123 | T123: hermetic bilingual Playwright + axe-core E2E suite |
| app/web/e2e/t124-ai-table-blueprints.spec.ts | 已提交且未修改 | 13029 | EFF2140F9B957BD1A777790C1C5C4FCBBC385F2161AAE848F1B82BFE9FB9A442 | T124 | T124: hermetic bilingual Playwright + axe-core E2E suite |
| app/web/e2e/t125-ai-table-ops.spec.ts | 已提交且未修改 | 16649 | 156BDE18C982B1896195C578304371771382F5C9D3321F97FD1EBD4278E5A3DA | T125 | T125: hermetic bilingual Playwright + axe-core E2E suite |
| app/web/e2e/t126-ai-autofill.spec.ts | 已提交且未修改 | 15868 | 1A264D58DF5E855AAA6CB51B591050C57FA36E9ED11B96881557F862A4721C1C | T126 | T126: hermetic bilingual Playwright + axe-core E2E suite |
| app/web/e2e/t127-ai-workbooks.spec.ts | 已提交且未修改 | 13820 | 160648ED7E8A0F40B946DD78A62621BB779090FCDB4DB42132085E14EE84B4C3 | T127 | T127: hermetic bilingual Playwright + axe-core E2E suite |
| app/web/e2e/t128-ai-insights-and-planner.spec.ts | 已提交且未修改 | 12081 | EE546B91C5C91B084499387E4912E02C14DE51EAA7AC6BACE85AFA3B8E83A488 | T128 | T128: hermetic bilingual Playwright + axe-core E2E suite |
| app/web/e2e/t136-oauth-consent.spec.ts | 已提交且未修改 | 14530 | 5C8EE822A807EF6A2159D53BA3AF258D27D36A32C6862BCF53754D1F1CDD1557 | T136 | T136: hermetic bilingual Playwright + axe-core OAuth consent E2E |
| app/web/e2e/t139-agent-api-mgmt.spec.ts | ?? | 19633 | DB5DA93D6F382C8970236C3DB9CE1171E8566C35BF133FCDEBF3D8AA273FA2A3 | T139 | T139: full-stack bilingual Playwright+axe E2E tests |
| app/web/e2e/t140-agent-dispatch.spec.ts | ?? | 11782 | B348011C073BFE67D988199D22475F8C3EEB5CCEDAE9EE29552A2BEA9384B97E | T140 | T140: full-stack bilingual Playwright+axe E2E tests |
| app/web/e2e/t141-agent-lifecycle.spec.ts | ?? | 14482 | BBB6A4BADFE34C29557E068374D8B42645416A0B94C5D4F8550613B4F6422D71 | T141 | T141: full-stack bilingual Playwright+axe E2E tests |
| app/web/e2e/t142-agent-delivery-review.spec.ts | ?? | 13274 | DBC2E043B1E0A95EC84941FFD6D23E55B49B4E6275BABDAC2DE9F0EC4445A9E5 | T142 | T142: full-stack bilingual Playwright+axe E2E for delivery return/resubmit/approve in Mine |
| app/web/e2e/t143-webhooks.spec.ts | ?? | 11091 | B3C9F196CF68C16C73FDA969D4A33CC870CFAD99AC7171FEBBD1916801B50B8C | T143 | T143: full-stack bilingual Playwright+axe E2E for Webhooks |
| app/web/e2e/t144-automations.spec.ts | ?? | 11952 | 8A7E3C16D82D77FBBF8682B51959356D4300751D3936CB3B11F3F0F90E816A4E | T144 | T144: full-stack bilingual Playwright+axe E2E for automation rules |
| app/web/e2e/t145-automation-templates-deps.spec.ts | ?? | 10984 | A4AE6C370430770056136F290A4BD58A54048C9F058F759563958F729D8227A1 | T145 | T145: full-stack bilingual Playwright+axe E2E for templates & field deletion dependencies |
| app/web/e2e/t146-handover-settings-copy.spec.ts | ?? | 15381 | A2F15C0CEF37B1BD1BDF4E95E231938FE26662793CF588325D2C1C380F2F0D74 | T146 | T146: full-stack bilingual Playwright+axe E2E for handover, service-identity reconfirm, settings & project copy |
| app/web/e2e/t147-recycle-export-import.spec.ts | ?? | 18945 | FFF0AB3C3B428DF1B621FC05AEC15B6F186E72608A6F10505CB002F9F3908C23 | T147 | T147: full-stack bilingual Playwright+axe E2E for archived export, re-import permission confirm & recycle bin |
| app/web/e2e/t149-backup-restore.spec.ts | ?? | 14894 | 9D134D1FEA3AD163BBB2FCADA20118AD98C65EE2143C5CE719B4FBE6AB7FB173 | T149 | T149: full-stack bilingual Playwright+axe E2E for backup management, drill, restore & owner recovery |
| app/web/e2e/t151-status-audit-rbac.spec.ts | ?? | 13557 | E555830D58D939532B93B74CF6EF6A59373F1D909C9DD02CF99998477C240A21 | T151 | T151: full-stack bilingual Playwright+axe E2E covering 9-admin-URL RBAC, trace locator & degraded mode |
| app/web/e2e/t152-cross-page-security.spec.ts | ?? | 18673 | B1CA26AD8FC64655F9C3840BEE08AA304EC480D644E88D384E8575AB9CDEE1B8 | T152 | T152: cross-page browser isolation, direct-URL denial, storage hygiene & zero-canary-leak E2E |
| app/web/e2e/t153-bilingual-browsers-a11y.spec.ts | ?? | 16312 | 8CAAE15439129A97F8EFF365BF93CE7F13B7B26C317F064EE6805DB16A65136A | T153 | T153: multi-engine bilingual desktop & 390x844 mobile IME/keyboard/a11y E2E |
| app/web/index.html | 已提交且未修改 | 295 | 84FB9C7ADA293A9804B5DA4791A6241C26E8EB405A99C2B39F69233E39307CA4 | — | 未登记变更目的 |
| app/web/package-lock.json | 已提交且未修改 | 54085 | 756D6AF6F5E069441230B9657727781EE01293C1FD6D6E9C2E94925282520F07 | — | 未登记变更目的 |
| app/web/package.json | 已提交且未修改 | 969 | A73697239C76AFB0C7A7596BD49087DAF5EAA33B152E591441ACE7A8C346E2B3 | — | 未登记变更目的 |
| app/web/playwright.config.ts | M | 1148 | 594722616FA35626D9E9EFBFB4A14A1D1CE4186B7F5300DBC1ABAB9422CD8249 | T153 | T153: enable NOOKREL_E2E_MULTI_ENGINE=1 for Chromium/Firefox/WebKit 3-engine runs |
| app/web/public/nookrel_domain.wasm | 已提交且未修改 | 509288 | E1FAC2741397000A07136D1E251B5B94250AC6D5EA5303244DC0DCF794F135D4 | — | 未登记变更目的 |
| app/web/src/App.svelte | M | 9752 | DF519794B05E294E4F4C3899F83D0311A0A750925E07C85869CF9F6067A98154 | T155 | T155: load minimal auth catalog on unauthenticated Login/Bootstrap route |
| app/web/src/activity/ActivityView.svelte | 已提交且未修改 | 8936 | 12650ED904049C55F19368DEAC99FC0E59492DC8885630DCF96ACFF2757F05E3 | T121 | T121: open AI run details/restore from consolidated activity batch |
| app/web/src/ai/AiAutofillPanel.svelte | 已提交且未修改 | 24861 | 3AA6FD60311551EF9B41A4580D6DCB750F5A0084C6764A96447B120F9113392F | T126 | T126: lazy-loaded bilingual AI auto-fill config, run & cell state panel |
| app/web/src/ai/AiChangePlanDrawer.svelte | 已提交且未修改 | 60099 | 5BCAD243CF15B4675A1099A2EF8C2BFDC834B77FB7E9E40EF6E3CD6BB824F06A | T121 | T121: execute approved plan & open AiRunStatusDrawer |
| app/web/src/ai/AiDocToolsPanel.svelte | 已提交且未修改 | 13138 | 782E4835362BE85C711A23C6840CCB9790507FF1D1664623F06EC25F9A90381E | T123 | T123: lazy-loaded bilingual AI document actions & report freshness panel |
| app/web/src/ai/AiHomeSummaryCard.svelte | 已提交且未修改 | 11388 | 24DD045669AF00218D0C48954DC5EFBE2448A9B0B1A4F12B59560245C9F927FC | T128 | T128: lazy-loaded bilingual Project Home AI summary module card |
| app/web/src/ai/AiPreAuthPolicyPanel.svelte | 已提交且未修改 | 27848 | 809D10BC64F7A5D95235B4462E59F60683AFFEE962907A344A778502BA03BF3D | T120 | T120: lazy-loaded bilingual project-admin pre-authorization management panel |
| app/web/src/ai/AiProgressInsightsPanel.svelte | 已提交且未修改 | 13571 | 6EA6AF55CBE1947B246E733352641F7F98BC5721392FDBB3F97023EE27596A02 | T128 | T128: lazy-loaded bilingual Progress weekly report & risk analysis panel |
| app/web/src/ai/AiProjectPlannerModal.svelte | 已提交且未修改 | 24758 | 2D0FDFBFD2B6B0127A1A4707ECCB78BC7E50806ED0EF6379AA06BCB056B29EF4 | T128 | T128: extend planner modal for consolidated 6-resource workspace planning |
| app/web/src/ai/AiRunStatusDrawer.svelte | 已提交且未修改 | 20785 | B70F8FCCE18BCFBE2D861640449470B0CDF71AFEF00EA58E72125FDD37CB20EB | T121 | T121: lazy-loaded bilingual AI run status drawer (8 states, provenance, readback, cancel/retry/restore) |
| app/web/src/ai/AiSidebar.svelte | 已提交且未修改 | 29152 | 6E83A91AD2D57EF033BCFBE20C06AEF21EC8C574BA14E57D6EB2A9E5638D286C | T123 | T123: save session as document (publish preview) action |
| app/web/src/ai/AiTableBlueprintModal.svelte | 已提交且未修改 | 10840 | B3DF1E6183F258EA8E2A6864B66F7C520635862C8F6620B061010A8FBF174C56 | T124 | T124: lazy-loaded bilingual AI table blueprint creation modal |
| app/web/src/ai/AiTableOpsPanel.svelte | 已提交且未修改 | 31366 | 5AEFCEF426E0213E701CAF866DF084BF9194111C99ECF67E2F5EE77C6AF8110E | T125 | T125: lazy-loaded bilingual AI query & batch update panel |
| app/web/src/ai/AiWorkbookOpsPanel.svelte | 已提交且未修改 | 23628 | 1E7C839C28A301A89D513B249A267131BC264ECA410300DA56E1E8262F191A17 | T127 | T127: lazy-loaded bilingual AI workbook operations panel |
| app/web/src/ai/ProjectAiConfigPanel.svelte | 已提交且未修改 | 22219 | FA223898AD1EDB979E60DC4999AA87DFB4A5D8DEDF60268E3B715FFA99A52B5E | T120 | T120: mount lazy-loaded AiPreAuthPolicyPanel |
| app/web/src/ai/TableSampleRecordsDrawer.svelte | 已提交且未修改 | 6546 | 3E3A88FCE476AEDC87FCE6DC3C1D736557918BE05345FDF58579F567E32B7E64 | T124 | T124: lazy-loaded isolated sample-records drawer (list/promote/delete) |
| app/web/src/ai/approvalHelpers.test.ts | 已提交且未修改 | 4105 | F28A5235B491662C32BBE8DE4670AC211C8DEF699534BC3AA89025AC6C3ADF4B | T119 | T119: Vitest unit tests for approval helpers |
| app/web/src/ai/approvalHelpers.ts | 已提交且未修改 | 4511 | 3E2B225C5675625DB9235EA932A8769B3B38F7AF02F739A934D4CA64D9AD2A8C | T119 | T119: approval UI state helpers |
| app/web/src/ai/autofillHelpers.test.ts | 已提交且未修改 | 3596 | 2A109FCE3E837232A04DB65E2A54EC9C9FAD8E3121EE38B645B0D70AA48C5DBB | T126 | T126: Vitest unit tests for autofill helpers |
| app/web/src/ai/autofillHelpers.ts | 已提交且未修改 | 7122 | 67AEAF7499D9BE68D06523695DAA6C790A660AFAF01286F277DBF63C7C285889 | T126 | T126: AI autofill UI helpers |
| app/web/src/ai/docAiHelpers.test.ts | 已提交且未修改 | 2949 | 56223EA0D9DE9A48737C4F86107BD6B5CCB2426DBB417C82DAE20B7CA29C42D8 | T123 | T123: Vitest unit tests for doc AI helpers |
| app/web/src/ai/docAiHelpers.ts | 已提交且未修改 | 4430 | E3A1D6F696F4C399E50C9F15647D9D5A04667FB0F2381B7DA8B7E58017E51721 | T123 | T123: AI document UI helpers |
| app/web/src/ai/executionHelpers.test.ts | 已提交且未修改 | 4155 | FE567D1A2D7000D3D4F0D0A6255874B9B9450260F3BC8A2250BC6D04A14EE337 | T121 | T121: Vitest unit tests for run status helpers |
| app/web/src/ai/executionHelpers.ts | 已提交且未修改 | 6679 | E25B44E7A10AC9D72DAC0A100B069D9C441EC96543BBF6040C1E978BFF9BCFCB | T121 | T121: run status UI helpers |
| app/web/src/ai/insightsHelpers.test.ts | 已提交且未修改 | 3754 | 75DA86E998EAE260F3A594EB2E2FB90B821287DBE4E9948042901E6E7249DB12 | T128 | T128: Vitest unit tests for insights helpers |
| app/web/src/ai/insightsHelpers.ts | 已提交且未修改 | 7621 | A3F058DF1B4482E79458B05EE0280B9EB7E03F8EBAE933949F143D1FBF41858C | T128 | T128: AI insights UI helpers |
| app/web/src/ai/planningHelpers.test.ts | 已提交且未修改 | 2628 | AD336550D2E9FA90A7731BC26F2C2FE9AFF9FAA00044C5905C80DC16A8CFEE67 | T122 | T122: Vitest unit tests for planning helpers |
| app/web/src/ai/planningHelpers.ts | 已提交且未修改 | 3301 | 9F8170184A4BE27DCC84A9ECB07978E7E3865B8F387F22968C9E15915F359DA7 | T122 | T122: AI project planning UI helpers |
| app/web/src/ai/policyHelpers.test.ts | 已提交且未修改 | 5851 | DE5FA7C7C31A800ACA279B72BCC291C586C44288EB79A514847040C57D3148A7 | T120 | T120: Vitest unit tests for policy helpers |
| app/web/src/ai/policyHelpers.ts | 已提交且未修改 | 9054 | 2DA9F1F4F03A411B9D9D8E39F2679CD4860506446CBA3D85266908D37159198A | T120 | T120: policy UI helpers & numeric input coercion |
| app/web/src/ai/tableBlueprintHelpers.test.ts | 已提交且未修改 | 3101 | D843079CEE4C0B8752D3E406334CA174D694B9A3F3726107C871A72DF1D3060D | T124 | T124: Vitest unit tests for blueprint helpers |
| app/web/src/ai/tableBlueprintHelpers.ts | 已提交且未修改 | 5301 | 0920DD247F01286A67A0199AB3811CBC37F24171A3CCEC9E9892EE69821C9A59 | T124 | T124: AI table blueprint UI helpers |
| app/web/src/ai/tableOpsHelpers.test.ts | 已提交且未修改 | 4906 | E2982ED9332B2259D75645DB4658ED5D4D9010CC41CE46A0A2BC11D967EFBCBA | T125 | T125: Vitest unit tests for table ops helpers |
| app/web/src/ai/tableOpsHelpers.ts | 已提交且未修改 | 9409 | EDF74DD6CDE708D8513B952D90D99F110EF9B6AB88F8936A7437A0BCC0C883A8 | T125 | T125: AI table ops UI helpers |
| app/web/src/ai/workbookOpsHelpers.test.ts | 已提交且未修改 | 3005 | 1022DBFB2DEAE2E14CAFBC908632C723F3EA9389C1FF5C44B9A07C1624585AC4 | T127 | T127: Vitest unit tests for workbook ops helpers |
| app/web/src/ai/workbookOpsHelpers.ts | 已提交且未修改 | 8624 | 0751728242C6234745C729352FE6820AF25A7129B4D1DD02B0474AC2C2B98FF5 | T127 | T127: AI workbook ops UI helpers |
| app/web/src/api/client.ts | 已提交且未修改 | 2606 | F30D360959D8804BB4DF237D723DA40EE46F16C1722232918C83B03C7011701F | T136 | T136: OAuth consent API client helpers |
| app/web/src/auth/AccountSecurityPanel.svelte | 已提交且未修改 | 12744 | 389A72F24C49E535659E66C81B57F73A8085B0C5FAD58D048C8DCD2E07C377CB | — | 未登记变更目的 |
| app/web/src/auth/AuthFlow.svelte | M | 16512 | 6796CB0E677F913F19CCCE5546147F84C2AD0D6E977B392EA963B9E169F27018 | T153 | T153: guard lazy owner recovery import against navigation-abort rejection |
| app/web/src/contracts/types.ts | 已提交且未修改 | 724 | 8B6BED230E5D9895A9D6DFDBD68C6CF369D1B903D1F6D6D69636967CF6910104 | — | 未登记变更目的 |
| app/web/src/docs/DocTableRefsPanel.svelte | 已提交且未修改 | 27457 | 117202B2FBD054EBEBD9107DAB72EBF7A0A2039D4CFA948B585A2A66C3330C59 | — | 未登记变更目的 |
| app/web/src/docs/DocsWorkspace.svelte | M | 49712 | 1FB758201AD5D32FCFF419AB43A40E3C8B01A012E30CB2DF95D9800626D3030A | T153 | T153: guard lazy editor/PDF imports against navigation-abort rejection |
| app/web/src/docs/ProseMirrorEditor.svelte | 已提交且未修改 | 31863 | 419021DC11C58648034B8BE4168637D9659D8CF6B0241DE7EFB2A99E42E2FBD6 | — | 未登记变更目的 |
| app/web/src/drafts/DraftTestPage.svelte | 已提交且未修改 | 3933 | E0B6122AD16B080E3095719397780211BBAD837D481C733ED9D656F1439DECC0 | — | 未登记变更目的 |
| app/web/src/drafts/draftStore.test.ts | 已提交且未修改 | 3918 | 7DD864C0DB0505D20169018E557DAFF42CF6095584ADF10386BEB281A0C87739 | — | 未登记变更目的 |
| app/web/src/drafts/draftStore.ts | 已提交且未修改 | 4431 | 42BCE8C0E2C1454AA373BE701105FA0D6DCF42B6CFAE8ED84FFA66A3195B461C | — | 未登记变更目的 |
| app/web/src/files/FileCenterView.svelte | 已提交且未修改 | 46818 | 18F75154BEA1ED403273C15E91D52724CB3C67204C05F48A4D21EC1A72D88032 | — | 未登记变更目的 |
| app/web/src/i18n/feature.ts | 已提交且未修改 | 1357 | C4DDD443A1D5A5704D6BC545CBD666A8E445D71FC3E122230B6C321C62E05042 | — | 未登记变更目的 |
| app/web/src/i18n/index.test.ts | M | 3551 | 468F5DF56AE29297D01BE877EE86FE68A96F463C767DC8D7C8BD7325D08AB77E | T155 | T155: Vitest 1:1 parity test between auth-{zh-CN,en}.json and canonical full locale catalogs |
| app/web/src/i18n/index.ts | M | 4579 | 43067BFC00D0166A921BD2D7FCCA798515B0BBBA03BA0811A1DDA482885A0043 | T155 | T155: add loadAuthCatalog(locale) deferring full app catalog until authenticated shell mounts |
| app/web/src/i18n/locales/en.json | M | 138054 | 6F462C989645800A2DC9AABA1AE79044F561F0ED5B36F81EE95E3832CB30630B | T151 | T151: 88 en keys for runtime status, alerts, logs & audit |
| app/web/src/i18n/locales/zh-CN.json | M | 138340 | 565C1276917FFD83BF657609D3A89E08598108092A3FF8B8260C4070F475A827 | T151 | T151: 88 zh-CN keys for runtime status, alerts, logs & audit |
| app/web/src/i18n/modules/auth-en.json | ?? | 5801 | 39EDF9339BDA7BE7C5771B8A8395F21617BD20A5F238086EDDF1FC75D560C75E | T155 | T155: minimal 79-key en auth/login locale split keeping cold Login JS Brotli <= 30 KB |
| app/web/src/i18n/modules/auth-zh-CN.json | ?? | 5342 | 98F80371D5F4D0A681ADCC7A988409204FA6AE7D9C5F9CCFE6AB657F64D8752E | T155 | T155: minimal 79-key zh-CN auth/login locale split keeping cold Login JS Brotli <= 30 KB |
| app/web/src/i18n/modules/docs-en.json | 已提交且未修改 | 6666 | 3498717D3C576CC958A904E450090215D6B639559CDFA248970EE56E9FD14E21 | — | 未登记变更目的 |
| app/web/src/i18n/modules/docs-zh-CN.json | 已提交且未修改 | 6723 | D368DEFF23D060DC374CD49EA1934B9E1E7EE6AF8E015A97996F4B1E678154F8 | — | 未登记变更目的 |
| app/web/src/i18n/modules/tables-en.json | M | 39085 | 5150308BD438BB71D49A28C47A7616603A0CE370186463BCA1DAF5D6EFEAF9F5 | — | 未登记变更目的 |
| app/web/src/i18n/modules/tables-zh-CN.json | M | 39462 | F4116B83011444B0DA3C852A3E7F4CC7C45CD5D72E3BB886BAC1B1CD8F567DDB | — | 未登记变更目的 |
| app/web/src/i18n/modules/workbooks-en.json | 已提交且未修改 | 7418 | C2A265989481EAF2F1F364E318B29056A926E9D791E106E6A16CC6FEF613CADF | — | 未登记变更目的 |
| app/web/src/i18n/modules/workbooks-zh-CN.json | 已提交且未修改 | 7687 | 3A60AB854A6BDF2CC45438CAB461C79FEEE45E4D8905E4399AEDBB6360A3A0D4 | — | 未登记变更目的 |
| app/web/src/main.ts | 已提交且未修改 | 235 | A2C2B41A97441673F8BA77B96AF0D4C9DBB8A3FA60E7B8C75EC586EBD8C8AF0E | — | 未登记变更目的 |
| app/web/src/mine/MineView.svelte | M | 30556 | D164F2BF85131F90ACFE9F013EE7D1492B9FA2C8E0456DA517DA4B47CEA02FF3 | T142 | T142: pending Agent deliverables review section in Mine workbench |
| app/web/src/oauth/OAuthConsentView.svelte | 已提交且未修改 | 15225 | 20014E222A4DD0E1EB0B0BE3C7468D8EA9A516D627A027FCE12F081540B28AA9 | T136 | T136: lazy-loaded bilingual /oauth/authorize consent page |
| app/web/src/oauth/oauthConsentHelpers.test.ts | 已提交且未修改 | 5009 | 8DC47A9223881AA5D367AF22AB86A049FF157F2D85C614585F1323F812E67855 | T136 | T136: Vitest unit tests for OAuth consent helpers |
| app/web/src/oauth/oauthConsentHelpers.ts | 已提交且未修改 | 5740 | 378650ABA23E27FE5C3522D3333A01A7B727EECC5CE8E4A371DF884567B5FAFE | T136 | T136: OAuth consent UI helpers |
| app/web/src/progress/ProgressView.svelte | M | 13732 | 6399A1D7F5EDB3962BF1DEAA6A80E1BE1B19563058DDECCEEB708F3D15121032 | T153 | T153: guard lazy chart imports against navigation-abort rejection |
| app/web/src/projects/HomeModuleBody.svelte | M | 19121 | F71F382B7350E0EF12FC51D70D7471E29E78FC3C664B48E556DDA6D4FBA00FBB | T153 | T153: guard lazy dynamic import against Firefox/WebKit navigation-abort rejection |
| app/web/src/projects/ProjectHome.svelte | M | 30337 | EC244693885AA8799E06DD60BA3FD96D32FFFC241BC0719A0F87C7D871B8B9FB | T153 | T153: guard lazy dynamic imports against navigation-abort rejection |
| app/web/src/projects/ProjectsView.svelte | M | 23105 | 5BCD5C0A41CAB15D6900A2715F2D297DA34294289A8DF4E78304E179D87D5B99 | T153 | T153: guard lazy modal imports against navigation-abort rejection |
| app/web/src/search/GlobalSearchPanel.svelte | 已提交且未修改 | 10213 | 4373491E514D71548D270E71E10E2930A13F7AA5C7FEE4CEFB6A483CBCA5AF08 | — | 未登记变更目的 |
| app/web/src/settings/AgentManagementPanel.svelte | ?? | 72074 | 568BECE0DA64257577CCBB2128DDA7DA0F3EBF28D9C05C900899DEA74C2797FB | T146 | T146: service-identity reconfirmation badge & action |
| app/web/src/settings/AiModelsPanel.svelte | 已提交且未修改 | 28790 | E66ADFAB46D96E25B22E0EDC01A9789857C2152F5B49C88C2CCEA077168AF296 | — | 未登记变更目的 |
| app/web/src/settings/ApiManagementPanel.svelte | ?? | 23514 | 14C92AFF6BE171E9D36795D65FB2844D1EDAA4481D47A80A9ADCB7A1B4243993 | T143 | T143: embed lazy WebhookManagementPanel inside API Management |
| app/web/src/settings/AutomationRulesPanel.svelte | ?? | 34681 | 6EB51BF1A6BA11AD8B752884890B23C19CFD6E3FE3BD0585BCE8D4DE2A3813F1 | T145 | T145: bilingual 6-template gallery and field dependency binding UI |
| app/web/src/settings/BackupManagementPanel.svelte | ?? | 43972 | 66997C8875A104290FE09A9FF07BEC8594843D7509621CCB8B676F028B8E2717 | T149 | T149: lazy-loaded bilingual backup management & site restore UI |
| app/web/src/settings/MigrationSettingsPanel.svelte | ?? | 6260 | B3CDCDE0625D8F8478EE231968A2EE29CDF1C0A77624BF3694E4A628B4715CC2 | T147 | T147: integrate sub-tabs for Tower Migration, Project Export/Import & Recycle Bin |
| app/web/src/settings/OwnerRecoveryPanel.svelte | ?? | 3327 | 6C453E60D4C94AF626D1246CA289F96C966E1629975027074B1F5D5F2B277036 | T149 | T149: lazy-loaded bilingual standalone owner recovery UI at /restore-recover |
| app/web/src/settings/ProjectExportImportPanel.svelte | ?? | 18548 | 98891AC1F4E92E59893AD70F4803EFE54E7FA3F25A0FA7CAAACB89DC0FADC0B6 | T147 | T147: lazy-loaded bilingual project export, verify, re-import & permission confirmation UI |
| app/web/src/settings/RecycleBinPanel.svelte | ?? | 7921 | 58BF9B3A1A592F011C024404027BEFF153B3BADD22ABD2E20649111DA8402FB9 | T147 | T147: lazy-loaded bilingual full-resource recycle bin UI |
| app/web/src/settings/RuntimeStatusPanel.svelte | ?? | 35835 | 5900D86966D3139405477E86F543CFD06318E5C31E400BF21841E69E45FC3550 | T151 | T151: lazy-loaded bilingual runtime status, alerts, sanitized trace & audit query UI |
| app/web/src/settings/SettingsPage.svelte | M | 27681 | 3925D36B642EC95112CD4DF90F632EE847F90A6EE2D2BE376891CA266F2FCB6B | T153 | T153: guard lazy settings tab imports against navigation-abort rejection |
| app/web/src/settings/WebhookManagementPanel.svelte | ?? | 27894 | A9A8BCDD9BB683615AAA44327C7CDD2890FC423AA01254F4B9872A54DB165D59 | T143 | T143: lazy-loaded bilingual Webhook management, deliveries resend & event spec UI |
| app/web/src/shell/AppShell.svelte | M | 40694 | 26923D4ED7FE391D45752E146C25024CC97133512EA6CD2529457A74BC36F3CB | T153 | T153: capture-phase Chinese IME composition guard & aborted dynamic-import rejection protection |
| app/web/src/shell/QuickCreatePanel.svelte | 已提交且未修改 | 6808 | 27A8B8798C52B4F19180CF3ED5A150711DE7D6385695B8F120CCD7485DCDC89B | — | 未登记变更目的 |
| app/web/src/styles/tokens.css | M | 5896 | 6E3C750EEA316307F6D3E1172380DDA3D1CE837DFF85A9851C11797AD88B96F0 | T153 | T153: narrow-screen (390x844) padding & English long-text overflow-wrap polish |
| app/web/src/tables/BatchUpdateModal.svelte | 已提交且未修改 | 26278 | 7708274F26F3D92410A43FE47E9ADCD7D5DC46A009F192ACA006CD28FEA2DEB4 | — | 未登记变更目的 |
| app/web/src/tables/CalendarView.svelte | 已提交且未修改 | 32285 | 52EC77928495BFDD4BCE9BC704315873C5CBBE4F076379637158F86D746ED2F8 | — | 未登记变更目的 |
| app/web/src/tables/FilterSortGroupBar.svelte | 已提交且未修改 | 36272 | BA4EE5843CFB86C628B6EEEA60E95E54D741CE2268E60FCCB3A1C30F115F348A | — | 未登记变更目的 |
| app/web/src/tables/FormView.svelte | 已提交且未修改 | 14204 | D5FE2F4576236FE424A6E3A8991BE69AEC42859838F883F5F07477304C2C0AA7 | — | 未登记变更目的 |
| app/web/src/tables/FormulaEditorModal.svelte | 已提交且未修改 | 35451 | F1255A30DB122652FC0B0DEB22AB8889637D88360D035C711A2C792B5226D3DA | — | 未登记变更目的 |
| app/web/src/tables/GalleryView.svelte | 已提交且未修改 | 9479 | AFE23926C58FC42B83F20D176C1498E41378C05DCBC85398947AEA4142663055 | — | 未登记变更目的 |
| app/web/src/tables/KanbanView.svelte | 已提交且未修改 | 15612 | 8A79B45FBBD498D4EA19A4BF42A7071F47DAD718FE164040AA6C4C4E2C35B8DE | — | 未登记变更目的 |
| app/web/src/tables/RecordDetailDrawer.svelte | 已提交且未修改 | 49909 | D4D6C5681721AA10EABA4106AE4ED9AC7082069F4428AD6D38B60DBADA06A25A | — | 未登记变更目的 |
| app/web/src/tables/SavedViewsBar.svelte | 已提交且未修改 | 13687 | D1CF75EC12A20748623936455EB4EBCA029449BA82AEC3CA773AE4C99DBF3CC7 | — | 未登记变更目的 |
| app/web/src/tables/TablesWorkspace.svelte | 已提交且未修改 | 218520 | 3000E412EC2946B2E84B771417C8E18A679E51E380A24905964CB3130C500057 | T126 | T126: mount lazy-loaded AiAutofillPanel |
| app/web/src/tables/VirtualTableGrid.svelte | 已提交且未修改 | 151284 | 3A9DFA55B4FFC100AE7AC8BFB49590DFE34A57C7FA8FE26C8BF9201DDC131720 | — | 未登记变更目的 |
| app/web/src/tables/derivedFormat.test.ts | 已提交且未修改 | 5910 | 6B4838BC9FA4D508F3A150659E1895A17EE0508020886DBC31D3822F589AD4B6 | — | 未登记变更目的 |
| app/web/src/tables/derivedFormat.ts | 已提交且未修改 | 5841 | 42A7E073154B1A84D66F0E3143D5B19A14788A9A60EBFCC435D65D042C6BB3C0 | — | 未登记变更目的 |
| app/web/src/tables/pageCache.test.ts | 已提交且未修改 | 2581 | CEECF6BCC362A8A8660248E5FB06BE034F8D5FC43E677C4BAFE50E77C342FC01 | — | 未登记变更目的 |
| app/web/src/tables/pageCache.ts | 已提交且未修改 | 1148 | 17AB2AD61AB5DCB9ABD3CFE6A0A993513B5ADD3D3C9A70C6C7EFB5C545061532 | — | 未登记变更目的 |
| app/web/src/tables/types.ts | 已提交且未修改 | 12234 | 5C69BCD0B3F7470F601B2E6D9A9BDE9923340DEBAC099E4FCD236AE3133B498B | — | 未登记变更目的 |
| app/web/src/tasks/AgentDispatchPanel.svelte | ?? | 42450 | 0382B22F4689A98098B79EA9F7EF95221C1BBF657123247BCBF4B779CB1CC5B0 | T142 | T142: allow_auto_complete toggle, delivery revision history & inline review controls |
| app/web/src/tasks/TasksWorkspace.svelte | M | 65810 | B181A9359026CD976DAB7209CBD22FF78EF650DAC28B633B6AC0F32438D96508 | T140 | T140: integrate lazy AgentDispatchPanel toggle |
| app/web/src/ui/CommentThread.svelte | 已提交且未修改 | 9844 | 06B7B0B29C87880A95A2CCFC33A397960B1FD18C87A1B9D3415B9D64FA6B39EE | — | 未登记变更目的 |
| app/web/src/ui/ViewStateBanner.svelte | 已提交且未修改 | 1744 | CDCF70EBD2645E5D545B03156F78DE55E40E8C0892911810A84507749A919AD7 | — | 未登记变更目的 |
| app/web/src/ui/eventStream.ts | 已提交且未修改 | 3113 | AFD042136CE927BC416BAB6DEA8F2F76630AACDEB7885BAB163082A43DEC78D2 | — | 未登记变更目的 |
| app/web/src/ui/requestGuard.test.ts | 已提交且未修改 | 3026 | CA2EA850F2638D84B63586EE85B57ABD710B54AB03FE0D4470B753026C06A163 | — | 未登记变更目的 |
| app/web/src/ui/requestGuard.ts | 已提交且未修改 | 3460 | BFBC0C2D07F7BF007B04724CDA891460C2B6B044FD0B75655913FFD2203544A5 | — | 未登记变更目的 |
| app/web/src/vite-env.d.ts | 已提交且未修改 | 38 | 65996936FBB042915F7B74A200FCDDE7E410F32A669B1AB9597CFAA4B0FADDB5 | — | 未登记变更目的 |
| app/web/src/workbooks/WorkbookChartsPanel.svelte | 已提交且未修改 | 9921 | 1362C9DE5C689F4551535F41EDED6C83B95346F99754A39AA280E003ECF1E709 | — | 未登记变更目的 |
| app/web/src/workbooks/WorkbookEditor.svelte | 已提交且未修改 | 84024 | B6458E91DC0834FF66FA4D35DDD68086847E589852184C1578D8A4A7CEC72070 | T127 | T127: mount lazy-loaded AiWorkbookOpsPanel |
| app/web/src/workbooks/WorkbookPivotPanel.svelte | 已提交且未修改 | 6219 | 31014DB183F1EB61BDC82F4D3A61130A227656B99D6F68146F9BD62875D3F870 | — | 未登记变更目的 |
| app/web/src/workbooks/csvPreview.worker.ts | 已提交且未修改 | 2734 | 43CBB6F0370DE734487BC72C3AEA0E685544A9A7C304EFA56BD86281E86A6D86 | — | 未登记变更目的 |
| app/web/src/workbooks/workbookCalc.worker.ts | 已提交且未修改 | 2494 | A5B3B6D0A4DAAC41F38C56C7FD427565D4FD2200D243474E14EEF895AA3CDF60 | — | 未登记变更目的 |
| app/web/src/workbooks/workbookWasm.test.ts | 已提交且未修改 | 14250 | 455B0D74F8F62B87B3D289D6953464396341DDC7D3890205B1E8EAA8048972DC | — | 未登记变更目的 |
| app/web/svelte.config.js | 已提交且未修改 | 116 | 27B75E5640BB04CBBBDD131C7D7D0B27189D69080430F35D0EE9DAAD9CE99930 | — | 未登记变更目的 |
| app/web/tsconfig.json | 已提交且未修改 | 885 | C1E1388515163ECBD3FC021110A4AA0D38B4FF66AAEE45350C26D930A7862420 | — | 未登记变更目的 |
| app/web/vite.config.ts | 已提交且未修改 | 556 | 8AEF5798A9AB686FDA4AF8B69354CC58123462DE0263CA700C4EA1E2E591DFB8 | — | 未登记变更目的 |
| tools/clients/nk-mcp-client.mjs | M | 297789 | 175C3A57A81073CFB33DB4AABEEBE764631EFBEDD3AD3995DE13E85091126A2E | T143 | T143: add --verify-t143 live EC-19 loopback Webhook + official MCP SDK verifier |
| tools/clients/nk-mcp-client.test.mjs | M | 170134 | 75A58EA8263E5775FE75E87BCB8C5C9410594699658FD25C382046C58B53A908 | T143 | T143: unit tests for T143 CLI verification |
| tools/clients/nk-rest-client.mjs | 已提交且未修改 | 105583 | 3B745D58006A586FBA6CBC1CD04DDDA709488B4B9E39D598835CBBA2E305C41F | T134 | T134/EC-16: add T134 methods & --verify-t134 live verification suite |
| tools/clients/nk-rest-client.test.mjs | 已提交且未修改 | 47193 | 1D29FCD88D34F441FBD7C8F7457D063FD1BD131B638CF5B70BCB8B3CB927186F | T134 | T134/EC-16: add T134 client contract & redaction tests |
| tools/clients/nk-t148-ec20-backup-drill.mjs | ?? | 44147 | 26B4E5C114E604E18B54C40909F25CBD192945BAE1C7D54C71FFAF82C8D827BE | T148 | T148: EC-20 real remote host independent-media replication, offline export & fault drill |
| tools/clients/nk-t148-ec20-backup-drill.test.mjs | ?? | 16040 | F7B76039BC5228634D9A557724510457DD91E154F41954FC34AB3D2AB7C8871D | T148 | T148: unit tests for EC-20 backup drill SHA-256 verification helpers |
| tools/clients/nk-t150-volume-migration-drill.mjs | ?? | 82445 | 7EFDADCB5A02871C0BD611C20313658AB90CB8542DBC528EAE8F437B8BE63E11 | T150 | T150: live bidirectional Native Linux <-> Docker single-container migration & fault drill |
| tools/clients/nk-t150-volume-migration-drill.test.mjs | ?? | 22501 | 504E41A7BAB35653DCD0959981EC25027DA2719E52619CECA28D500BB8EC871B | T150 | T150: unit tests for T150 volume migration drill helpers |
| tools/clients/nk-t151-fallback-builds.mjs | ?? | 61580 | DBA244AC602C6FB6EEA30D4BD3CBA595199EEF06600FC3429F371AE6EED5CDC9 | T151 | T151: dual-arch dual-deployment fallback build packager & 4-combo boot verifier for T158 |
| tools/clients/nk-t151-fallback-builds.test.mjs | ?? | 15950 | 8AC970837C8EE57E49E8A473718B9C9AA391B7913CFC3B87772A7F9862782BEA | T151 | T151: unit tests for T151 fallback build manifest/ELF verification |
| tools/clients/nk-t152-security-audit-drill.mjs | ?? | 66470 | 78FECA1381FD3B21CEBE6942CC7F529B97096D5ACF32740AC9B308848CF666A4 | T152 | T152: live external REST + @modelcontextprotocol/sdk MCP/OAuth + EC-13 + EC-19 security audit harness |
| tools/clients/nk-t152-security-audit-drill.test.mjs | ?? | 23585 | C5843B31E622DC6DDEAF31A9020B5223FA8B08716029ADA383F6EEFA662696C4 | T152 | T152: unit tests for T152 live security audit helpers |
| tools/clients/nk-t153-ego-browser-drill.mjs | ?? | 39435 | 59E29F5E6397BA53728FE96CE400FC3C955C8D3A7A5D72F48F0DD010804AA5CB | T153 | T153: EC-21 live desktop ego (lite) v0.6.5.32 bilingual desktop + 390x844 verification & screenshot capture |
| tools/clients/nk-t153-ego-browser-drill.test.mjs | ?? | 14023 | 214D36301187281153AC3D88C41F3BF5642CFB301EE8B30DF53F757C02AB42D3 | T153 | T153: local unit/smoke tests for ego (lite) browser harness |
| tools/clients/nk-t154-perf-env-setup.mjs | ?? | 28915 | C2708F276518D38DC24ECA8B19617DFC39C75DE014AC0C77273D398508F6DE30 | T154 | T154: EC-22 dual-deployment provisioning, binary/image parity staging, EC-23 100-sample RTT & env profile recorder |
| tools/clients/nk-t154-perf.test.mjs | ?? | 6272 | A4CA15F769731AFD0DD9974538888F6416F7AE205380F03AB3B0508631FB642D | T154 | T154: unit tests for T154 env setup & calibration helpers |
| tools/clients/nk-t154-sampler-calibration.mjs | ?? | 28462 | CCD6190645392C139B9011D60ABCDCFD75A52121A303955150E0EED5DFDB0D56 | T154 | T154: Native-first then Container peak/CPU/timeout/model-wait calibration orchestrator |
| tools/clients/nk-t155-baseline-bench.mjs | ?? | 43315 | BC83EAB79C51836D5AA9E977A2AC4C30AB2EEE1E36268B08DF4592939171EAF0 | T155 | T155: full 7-phase Native-first then Container EC-22/EC-23 baseline benchmark orchestrator |
| tools/clients/nk-t155-bench.test.mjs | ?? | 15934 | DEAD8C7ADAF1BB56EAF125B419ED89E00FB8E21CA66BE411EC4D75BDD075BD16 | T155 | T155: unit & local ego (lite) browser tests for T155 benchmark harness |
| tools/clients/nk-t155-firstscreen-audit.mjs | ?? | 19837 | C32E86037761818D6E63DF9E1ED11CBBE1890EC891990BA974C2A7FEE681B3E0 | T155 | T155: desktop ego (lite) empty-cache bilingual cold first-screen Brotli & 15s idle polling auditor |
| tools/clients/nk-t156-bench.test.mjs | ?? | 22502 | 75C89F4BDF8D0733C0AB2B7B1B7D49E11A715AC1203B5519969C508837196934 | T156 | T156: 3 unit & local ego (lite) grid tests for T156 harness |
| tools/clients/nk-t156-browser-grid-bench.mjs | ?? | 35739 | 1F6C9AC2CA34A7645419439A0D17E470DB88F4D2297C7CF0FA3C7609A6DE339D | T156 | T156: desktop ego (lite) virtual-scroll, >=105 keystroke input-feedback & 10k-cell paste UI benchmark |
| tools/clients/nk-t156-table-search-bench.mjs | ?? | 27308 | F7A86C5FD1CAAC552632EC123B92B4EE5A38F44D6F1734B9055BE128F8E3D6E4 | T156 | T156: Native-first then Container EC-22/EC-23 + desktop ego (lite) T156 orchestrator |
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
| tools/perf/nk-perf-loadgen.py | ?? | 34314 | 947C2511FE7C96A532744C0BE91E1DAA2F8D1CB42608509DCB9FAF069AF94CD5 | T154 | T154: reusable >=100-sample HTTP latency/RTT/calibration driver with strict timeout-as-failure & external model-wait separation |
| tools/perf/nk-perf-sampler.py | ?? | 23767 | F8A40EBA82BD9A3CC7222DE3E2BCF94B1C526AAB04FDDCD00F242172204F83BA | T154 | T154: reusable 1 Hz Linux process VmRSS/VmHWM & Docker cgroup v2 memory.peak/CPU/IO/WAL/Swap sampler |
| tools/perf/nk-t155-workload.py | ?? | 57200 | B29D78853801B2C7AD929EE187CCCE2E792B65877C4CBCE0085F3B6967BE81D6 | T155 | T155: EC-23 multi-identity keep-alive workload driver for 1u/5u 30m daily ops & 100m/100p/30a 30m mixed R/W |
| tools/perf/nk-t156-seed-and-bench.py | ?? | 57655 | 590BDFC49D84585022234238F5B789A9E3EE5ECB4D721A571FF384C4280C6A07 | T156 | T156: 100k-row/50-field/5-index + 100k-FTS5 seeder and >=110-sample EC-23 API benchmark driver |
| tools/perf/test_nk_perf.py | ?? | 13027 | 2E0B400DB926C0C61E043497CC3DD6CFE6061EC3B6117098A67A6E40336A5BA0 | T154 | T154: 9 unit & loopback smoke tests for sampler and loadgen |
| tools/perf/test_nk_t155_workload.py | ?? | 30862 | 434743929721F9C5134E66618C7A904FC8DCEAA9C7834D3168198F5BCF225DEC | T155 | T155: unit & fault-injection tests for T155 workload driver |
| tools/perf/test_nk_t156.py | ?? | 21332 | 8BEEC378465A0DB9FE2148D6B956017020E48ED40B28C118EB578BDAEFC138D1 | T156 | T156: 3 unit & mock-server tests for T156 seeder/bench driver |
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

- **执行锁**：持有中：NK-H-AGY-20261218-S07-AUDIT，任务 T156 尝试 1，心跳 2026-12-17T17:25:16.228Z
- **台账**：Nookrel-Progress.md：37DD8B756567947A74EAE5CF3982C34DB296237CB8EC7263593ED5478F641EBC，记录 849 条，末条 REC-T156-0849
- **追踪表**：Nookrel-Traceability.md：253370 字节，SHA-256 9CBA8E83350DF8516776D80C29A0878C5601F867E841DFCD1D228EF8AAE1D903；verify 退出 0
- **证据目录**：evidence/baseline-2026-12-13/：1008 个文件，索引摘要 B4D16944380253046769755D150300109000C16F8F6A6A1AEBE7D13BEBF88FDC

现有架构决策、接口契约、迁移与兼容限制：

- 【恢复链（T148–T150）】1) T148（V066）：复用 T020 独立 auth_generation 与撤权/审计保全，采用 SQLite 在线分步备份（Backup::new 128页/步）从一致副本生成提交边界与对象清单，经 backup_object_pins 保护在用对象，实现每日全量+小时内增量（变更块/新增文件/删除标记/基线依赖/待补偿状态/SHA-256）、Zstd 压缩、独立主机备份密钥（NOOKREL_BACKUP_KEY_FILE 严格独立于数据与备份目录）AES-256-GCM 信封加密、基线依赖保护保留清理、离线加密导出（key_material_embedded=false），以及缺对象/坏块/基线断裂/复制失败严格阻断发布；经 EC-20 独立物理主机（debian@159.195.178.133:/home/debian/nookrel-backup-test/）实测 27/27 全过、51/51 文件 SHA-256 一致、耗时 44.4s <= 3600s、0 密钥泄露。2) T149（V067）：实现隔离演练恢复（验证成员/权限/记录/引用/附件/公式）与全站切回恢复：503 写冻结、自动保留原恢复点 pre_restore_backup_id、独立保全 sidecar（.nookrel_preservation/preservation_state.json + auth-generation.state）跨回滚保全撤权/账户变更/审计（零断档）、递增独立 auth_generation、全量吊销旧会话/邀请/重置链接/API 密钥/Agent 网页密码/OAuth 委托与全部排队作业/租约、停用已移除/改密/未核验账号、仅所有者凭一次性本地恢复码（恒定时间核验）重新启用访问、全部模型/Webhook/自动化保持暂停态、自动全量重建 FTS5 索引。3) T150：ObjectGcService 严格交叉保护 5 类引用对象（历史版本、回收站、活跃分片上传、活跃作业、备份清单）仅回收孤立对象；VolumeMigrationService 与 nookrel migrate-volume CLI 实现先全量备份->停写停接单与 WAL TRUNCATE 检查点->独立迁移受保护状态->逐文件 SHA-256 与 integrity_check 校验->源卷写 volume.retired（启动即拒 VOLUME_RETIRED_MIGRATED 禁止双写）的独占切换，完成 5 类故障注入及原生 Linux <-> 非特权只读根 Docker 单容器双向 54/54 实测全过。
- 【前版回退构建摘要（T151 四组合归档，留供 T158 回退）】归档目录：.nk-work/T151/fallback-builds/（Schema V067，源码摘要 11212a4c9c2e459635a884f5ae25333b79ab9e61d0511e7df76a778c51ca374b，MANIFEST.json 与 SHA256SUMS.txt 6/6 校验通过，四组合 57/57 启动与读写验证全过）：(1) 原生 Linux amd64：nookrel-t151-linux-amd64（61,842,784 B = 58.98 MiB，EM_X86_64，SHA-256 cf974611ad997ecc9a8fd8d54632e6f522ab5049de92510fcb6a9e906b4b1aee）；(2) 原生 Linux arm64：nookrel-t151-linux-arm64（52,452,232 B = 50.02 MiB，EM_AARCH64，SHA-256 cfa6b489dc5a6f04c658a5697eadda8d5d3f3148a2fea3bb60de1e1679ec402d）；(3) Docker 单容器 linux/amd64：nookrel-t151-docker-amd64.tar.gz（57,426,666 B = 54.77 MiB <= 80 MB，内置二进制 SHA-256 与原生 1:1 一致，SHA-256 d6244f3f7c9c4248df982df86f7413a37f05b6e6a7587d6df33c2aad3f31b0f8）；(4) Docker 单容器 linux/arm64：nookrel-t151-docker-arm64.tar.gz（56,930,188 B = 54.29 MiB <= 80 MB，内置二进制 SHA-256 与原生 1:1 一致，SHA-256 bed94a03fd668e6478e846983b5ff1842c517d306306603532d31de124f4b909）；(5) 兼容迁移样本卷：sample-t151-volume.tar.gz（188,376 B，SHA-256 7a95404aee50379e841afce1391e039cd4a3d9bde12c60f7a5ec503f7d8434a4，已于 amd64/arm64 双容器实测验证）。
- 【设备和浏览器实测（T153，EC-21）】经用户于 2026-12-17 明确批准以本机桌面参考机（Windows x64，16 核 / 24 线程，63.7 GiB RAM）上的桌面浏览器 ego (lite) v0.6.5.32（Chromium 158.0.8127.89）作为 EC-21 核心实测浏览器，完成 21/21 实测（桌面 1440x900 与窄屏触控 390x844 双语 zh-CN/en、默认 lang=zh-CN、中文 IME 组合输入守卫、实时切换语言保路由与草稿、0 溢出/0 错/0 axe、归档 4 张截图）；并辅以远端 Debian 13 三内核（Playwright Chromium / Firefox / WebKit）全栈双语与无障碍矩阵 3/3 全过（0 pageerror、0 溢出、0 axe），期间落地捕获阶段 IME 守卫、窄屏换行加固与 8 处 Firefox/WebKit 导航中断动态 import 防护，nk-i18n-check 0 缺译。
- 【合成负载、性能基线与 10 万级阈值定位（T154–T156，EC-22 & EC-23）】1) 被测基线机 EC-22（root@167.17.74.91，dallas0221351，Debian 13 x86_64，1 vCPU，967.9 MiB RAM，Swap=0，本地 SSD 17.36 GiB 可用，Docker 26.1.5 cgroup v2）；独立压测机 EC-23（debian@159.195.178.133，eos16c16g，16 核，15.54 GiB RAM，Swap=0；至 EC-22 实测 100 次 HTTP RTT p50=139.75ms / p95=147.64ms，用户已明确解除 <=100ms 限制并如实记录）。2) T154 校准：1 Hz 采样器（tools/perf/nk-perf-sampler.py）与压测驱动（tools/perf/nk-perf-loadgen.py）先原生（8/8）再容器（8/8）精确捕获 +64 MiB 内存峰、98%/100% CPU 峰、10/10 超时计失败及 250ms 外部模型等待单列。3) T155 完整 PRD 时长（先原生 1h47m13s、再容器 1h47m50s，证据 evidence/baseline-2026-12-13/T155/）：单进程单端口 0 外部依赖；10 次清缓存冷启动原生 max 257.4ms / 容器 max 1221.8ms <= 2s；10 分钟空闲 RSS 21.15/21.34 MiB <= 35 MiB、CPU 0.0% <= 0.5%；双语冷首屏 36/36 全过（拆分 auth-{zh-CN,en}.json 后登录 JS 27,027/27,080 B <= 30 KB，首页 JS 86,780/85,814 B <= 100 KB，CSS 1,255–1,660 B <= 30 KB，图标 0 B，禁载项均为 0）；1 人 30 分钟 RSS 51.81/51.58 MiB <= 80 MiB；5 人 30 分钟 RSS 51.96/51.84 MiB <= 128 MiB；100 成员/100 项目/30 并发活跃身份 30 分钟混合读写 p95 读 148.20/148.25ms <= 800ms、写 148.80/148.84ms <= 1500ms、0 错/0 越权/0 丢失/0 重复、全程 Swap=0。4) T156 10 万级基准（落地 Migration V068 + 3 项 O(N) 根因优化，证据 evidence/baseline-2026-12-13/T156/）：10 万行×50 字段×5 索引（352.1 MiB 库）API 首屏 p95 150.45/136.33ms <= 3s、索引筛选排序 p95 206.51/195.33ms <= 2s、ego (lite) 桌面首屏 2,359/2,342ms <= 3s、虚拟滚动仅拉 300 行（DOM 22 行）、110 次输入反馈 p95 5.4/5.4ms <= 100ms、万格粘贴（API 与 UI）预览/取消/提交/撤销恢复 100% 一致；10 万对象 FTS5 关键词首屏 p95 218.90/196.01ms <= 2s、普通更新 336/305ms <= 60s 可搜、撤权命中 10->0 立即拒绝；RSS 峰值 73.63/73.56 MiB（容器 cgroup 95.20 MiB）、Swap=0。
- 【T157 长测资源与采样准备情况】1) 已就绪：EC-22（1 vCPU / 967.9 MiB / Swap=0，已预置最新 V068 优化版 /opt/nookrel-perf/nookrel 与 nookrel:perf-amd64 [54.94 MiB，SHA-256 d392977a120ada33...] 及 1 Hz 采样器 /opt/nookrel-perf/nk-perf-sampler.py）、EC-23（16 核 / 15.54 GiB，已预置 /home/debian/nk-perf/ 压测驱动套件）、EC-01 构建机与 EC-20 独立备份主机均就绪且清理干净。2) 待解阻：EC-24（低配挑战环境：单核 512 MiB 主机与单核 256 MiB 容器限额，提供方：用户，到期点：T157）目前仍为缺口，须在启动 T157 前由用户确认或提供（256 MiB 容器可在 EC-22 上以 --cpus=1 --memory=256m --memory-swap=256m 实测，512 MiB 主机需另备同规格小主机或用户确认限额虚拟机方案）。
- 【会话 07 深度审查加固记录（Session 07 Audit Hardening，11 项真实修复全量回归通过）】1) 项目主页 /tasks 405 修复：HomeModuleBody.svelte 切至 GET /tasks/workspace 并在 task_api.rs 为 GET /tasks 挂载纵深兜底，t153 E2E 强制断言项目主页 0 条 4xx/5xx API 错误；2) 大库 FTS5 增量同步补全 wb_workbooks、deleted_at_ms 软删探针与项目/数据表级联删除（search_index.rs）；3) 10 万级索引下推安全加固：停止对可空 Neq/$me/多值字段误下推并为排序增加非空覆盖守卫（table_views.rs）；4) Agent 网页会话（session.rs）与自动化执行器（automations.rs）实时强制核验 agents.needs_owner_reconfirmation == 0；5) 消除 project_templates.rs 全部 6 处 .unwrap()；6) 补齐 FileCenterView.svelte 2 对缺失双语键并为 ApiManagementPanel/MigrationSettingsPanel 补齐导航中断动态 import 捕获；7) nk-t155-workload.py 去除静态默认口令改为临时随机口令并在 .gitignore 增加 **/__pycache__/ 与 *.pyc。全部经 186 套件/263 项 Rust 测试（0 警告）、Web svelte-check/Vitest 62/62/--pull-dist、8 套全栈双语 Playwright+axe E2E、31+15 项客户端/压测单测、nk-ci 17/17 与全仓 secret-scan 0 命中复验通过。

## 验证

| 测试入口 | 命令 | 预期 |
| --- | --- | --- |
| 全量 Rust 回归（186 套件 / 263 测试，含 V068 10 万级优化与安全/备份/恢复/迁移） | `node tools/nk-remote-rust-test.mjs --out-dir .nk-work/T156/evidence --tag t156-rust --fmt` | fmt=OK, clippy -D warnings 0 警告, 186 套件 263/263 通过, 0 失败 0 忽略 |
| T148 EC-20 独立远端备份复制与离线导出实测 | `node tools/clients/nk-t148-ec20-backup-drill.mjs --out .nk-work/T148/evidence/t148-ec20-drill.json` | 27/27 PASS, 51/51 加密文件 SHA-256 一致, 44.4s <= 3600s, 0 密钥泄露 |
| T150 原生 <-> Docker 单容器双向整卷迁移与 5 类故障实测 | `node tools/clients/nk-t150-volume-migration-drill.mjs --out .nk-work/T150/evidence/t150-volume-migration-drill.json` | 54/54 PASS, 5 类故障安全恢复, 退役源卷 VOLUME_RETIRED_MIGRATED 禁止双写 |
| T151 四组合双架构双部署回退构建与启动核验 | `node tools/clients/nk-t151-fallback-builds.mjs --archive-dir .nk-work/T151/fallback-builds --out .nk-work/T151/evidence/t151-fallback-builds.json` | 57/57 PASS, amd64/arm64 原生+Docker <= 80 MB 且 SHA256SUMS.txt 6/6 校验通过 |
| T152 外部多客户端与真实受控接收端安全实测 | `node tools/clients/nk-t152-security-audit-drill.mjs --out .nk-work/T152/evidence/t152-live-security-audit.json` | 39/39 PASS, 官方 @modelcontextprotocol/sdk + EC-13/EC-19 零金丝雀泄露 |
| T153 桌面 ego (lite) 与三内核双语无障碍实测 | `node tools/clients/nk-t153-ego-browser-drill.mjs && NOOKREL_E2E_MULTI_ENGINE=1 Playwright t153` | ego (lite) 21/21 PASS + Chromium/Firefox/WebKit 3/3 PASS, 0 溢出, 0 axe |
| T155 完整 PRD 时长双部署基线压测（先原生再容器） | `node tools/clients/nk-t155-baseline-bench.mjs --deployment native\|container` | 原生与容器各 7/7 阶段 + 36/36 冷首屏全过, 0 错/0 越权/0 丢失/0 重复, Swap=0 |
| T156 10 万行结构化表、万格粘贴与 10 万对象 FTS5 搜索（先原生再容器） | `node tools/clients/nk-t156-table-search-bench.mjs --deployment native\|container` | 原生与容器各 9/9 全过, p95 全部达标, 输入反馈 5.4ms <= 100ms, 撤权立即拒绝 |
| 统一治理门禁与全仓密钥扫描 | `node tools/nk-ci.mjs --task T156 && node tools/nk-handoff.mjs verify && node tools/nk-ledger.mjs verify && node tools/nk-trace.mjs verify && node tools/nk-secret-scan.mjs --dir app` | 17/17 PASS, 849 条台账 1,063 份证据校验一致, 0 孤项 0 冲突, 0 秘密命中 |

- **环境版本**：Node v24.12.0，win32 x64
- 本机桌面参考机：Windows x64，16 物理核 / 24 逻辑线程，63.7 GiB RAM，Node v24.12.0，授权实测浏览器 ego (lite) v0.6.5.32（Chromium 158.0.8127.89）
- EC-01 构建与测试机：debian@51.161.87.152（Debian 13 x86_64，32 线程，Rust 1.100.1，Docker 29.9.1 + binfmt qemu-aarch64，Node v24.23.0）；临时容器与构建目录已清零
- EC-20 / EC-23 独立备份与压测机：debian@159.195.178.133（eos16c16g，Debian 13 x86_64，16 核，15.54 GiB RAM，Swap=0，90 GiB 可用磁盘，Python 3.13.5）；临时备份测试目录已清零，保留 /home/debian/nk-perf/ 压测脚本供 T157 复用
- EC-22 单核基线被测机：root@167.17.74.91（dallas0221351，Debian 13 trixie x86_64，1 vCPU，967.9 MiB RAM，Swap=0，本地 SSD 17.36 GiB 可用，Docker 26.1.5 cgroup v2）；测试数据卷与容器已清零，保留 /opt/nookrel-perf/（V068 最新发布二进制、1 Hz 采样器与 nookrel:perf-amd64 镜像）供 T157 复用

数据集：

- 全合成数据：T148–T152 备份/恢复/迁移/安全金丝雀合成项目与附件；T155 100 成员/100 项目/30 并发活跃身份合成工作区；T156 100,000 行×50 字段×5 索引（500,000 条类型索引）+ 100,000 条双语 FTS5 可检索对象（352.1 MiB 库）+ 10,000 格合成粘贴数据；零真实用户数据，零生产外发

预期与实测：

- 【会话 07 全段 18 项任务（T139–T156）100% 连续通过，全局 T001–T156 连续通过 156/156 项（REC-T156-0849，849 条台账，1,063 份证据校验一致）】
- T139–T147（REC-T139-0775..REC-T147-0811，V058–V065）：Agent 管理与 API 总览、限名单成员维护、Agent 派单接单/租约/审批暂停不重复派发、成果审核/退回/自动完成（写入审批与成果审核严格分离）、EC-19 签名出站与去重入站 Webhook、自动化引擎与 6 套双语模板及删列依赖、离职服务身份暂停/重确认与带真实配置项目复制、全资源 30 天回收站与 Zstd 项目导出重导入全部通过。
- T148–T150（REC-T148-0816..REC-T150-0823，V066–V067）：在线分步 SQLite 全量/小时内增量加密备份与 EC-20 远端独立复制（27/27，51/51 SHA-256，44.4s）、备份管理页与 PRD 12.2 隔离全站恢复（零旧凭据/会话/作业复活、审计不断档、FTS5 重建）、安全无引用对象回收与原生<->容器双向整卷迁移及 5 类故障注入（54/54）全部通过。
- T151–T153（REC-T151-0828..REC-T153-0837）：运行状态监控 12 指标/7 分项存储/分级告警/非关键计算降级保护/脱敏日志追踪与多维审计、PRD 2.2#6 全部 9 管理入口 RBAC 核验与 T151 四组合双架构双部署回退构建归档（57/57，54.77/54.29 MiB <= 80 MB）；跨页面/跨通道安全审查（185 套件 Rust + 39/39 真实多客户端与 EC-13/EC-19 接收端 + 浏览器零泄露 E2E）；EC-21 桌面 ego (lite) 21/21（4 截图）+ Playwright Chromium/Firefox/WebKit 3/3 双语桌面与 390x844 无障碍全过。
- T154–T156（REC-T154-0841..REC-T156-0849，V068）：EC-22/EC-23 环境固定与 1 Hz 采样/峰值/超时/模型等待单列校准（原生 8/8 + 容器 8/8）；T155 完整 PRD 时长（原生 1h47m13s + 容器 1h47m50s）7/7 阶段 + 36/36 冷首屏双语达标；T156 10 万行×50 字段×5 索引结构化表、万格粘贴与 10 万对象 FTS5 搜索在原生与容器各 9/9 全过（186 套件 / 263 测试全绿，nk-ci 17/17 PASS，全仓 secret-scan 0 命中）。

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
- evidence/baseline-2026-12-13/T139/：8 个文件
- evidence/baseline-2026-12-13/T140/：9 个文件
- evidence/baseline-2026-12-13/T141/：8 个文件
- evidence/baseline-2026-12-13/T142/：9 个文件
- evidence/baseline-2026-12-13/T143/：9 个文件
- evidence/baseline-2026-12-13/T144/：7 个文件
- evidence/baseline-2026-12-13/T145/：8 个文件
- evidence/baseline-2026-12-13/T146/：8 个文件
- evidence/baseline-2026-12-13/T147/：8 个文件
- evidence/baseline-2026-12-13/T148/：4 个文件
- evidence/baseline-2026-12-13/T149/：7 个文件
- evidence/baseline-2026-12-13/T150/：4 个文件
- evidence/baseline-2026-12-13/T151/：8 个文件
- evidence/baseline-2026-12-13/T152/：8 个文件
- evidence/baseline-2026-12-13/T153/：10 个文件
- evidence/baseline-2026-12-13/T154/：4 个文件
- evidence/baseline-2026-12-13/T155/：7 个文件
- evidence/baseline-2026-12-13/T156/：8 个文件
总索引摘要 B4D16944380253046769755D150300109000C16F8F6A6A1AEBE7D13BEBF88FDC（1008 个文件，10494981 字节）。

- **锁归档（governance，另计）**：22 个文件，摘要 4D81CBF4A5E42C2CBAF0305B19EF928E302C1993A0CC9EB0C8E643971C1A87B6
- **最新失败**：无

必须重跑的回归范围：

- 会话 08 启动前须先执行 node tools/nk-handoff.mjs verify、node tools/nk-ledger.mjs verify、node tools/nk-trace.mjs verify 与 node tools/nk-conditions.mjs verify
- 取得用户对 EC-24（512 MiB 主机与 256 MiB 容器低配挑战环境）的确认并核验登记后，执行 node tools/nk-gate.mjs --task T157 --mode claim 方可领取 T157
- T158 升级失败回退与四组合恢复演练必须以本会话归档的 .nk-work/T151/fallback-builds/（四组合 + sample-t151-volume.tar.gz）作为前版基线

- **双语与部署覆盖**：会话 07 全部 18 项任务（T139–T156）100% 顺序独立实测通过；全局 T001–T156 连续通过 156/156 项（REC-T156-0849，849 条台账记录，1,063 份证据校验一致，追踪表 815 条规范零孤项零冲突）；SQLite 迁移至 V068；186 套件 / 263 项 Rust 测试（fmt/clippy -D warnings 0 警告）全绿；Web svelte-check 0/0、Vitest 17/62、nk-i18n-check 0 错、冷登录 JS Brotli 27,027/27,080 B <= 30 KB、项目首页 86,780/85,814 B <= 100 KB；桌面 ego (lite) v0.6.5.32 与 Playwright 三内核（Chromium/Firefox/WebKit）双语桌面与 390x844 均 0 溢出 0 axe；EC-22（1 vCPU / 967.9 MiB / Swap=0）原生与单容器双部署完整时长 T155 及 10 万级 T156 阈值 100% 达标；T151 四组合回退构建与样本归档完好；nk-ci 17/17 与全仓 secret-scan 0 命中。

## 外部状态

| 项目 | 状态 |
| --- | --- |
| 服务与进程 | 本机、EC-01（51.161.87.152）、EC-20/EC-23（159.195.178.133）与 EC-22（167.17.74.91）均无常驻业务进程或遗留测试容器，EC-22 Swap=0。 |
| 作业和租约标识 | 审查加固交接锁 NK-H-AGY-20261218-S07-AUDIT 在本终版交接写入并重读核验后停止心跳守护并立即释放，交接完成后锁状态为 LOCK_FREE。 |
| 已创建资源 | 已落盘 SQLite Migration V058–V068、全套 Agent 接单/审核/Webhook/自动化/回收站导出/在线备份/隔离恢复/对象回收与整卷迁移/运行状态与审计监控/10 万级查询优化、双语前端（含登录词典拆分与 IME/跨引擎加固）、T151 四组合双架构双部署回退归档（.nk-work/T151/fallback-builds/）、EC-22 预置 /opt/nookrel-perf/ 与 nookrel:perf-amd64 及 EC-23 /home/debian/nk-perf/、全部客户端/性能套件与 1,063 份归档证据。 |
| 已提交副作用 | 仅在本地工作区完成会话 07 代码、治理台账、追踪表、外部条件激活（EC-19..EC-23）与证据归档，并在用户授权测试机 EC-22 安装 Docker 26.1.5 及预置测试版产物；严格止于 T156，未启动 T157 长测，未发布生产，未接触真实用户数据。 |
| 幂等标识 | 派单、Webhook、自动化、导入导出、备份链、隔离恢复、对象回收与整卷迁移（volume.retired 独占防双写）均具幂等与原子边界保护。 |
| 清理范围 | EC-01（51.161.87.152）临时容器/镜像/目录已清零；EC-20（/home/debian/nookrel-backup-test/）已清零；EC-22 测试数据卷与临时容器已清零（保留 /opt/nookrel-perf/* 与 nookrel:perf-amd64 供 T157 复用）；EC-23 临时结果已清零（保留 /home/debian/nk-perf/ 脚本供 T157 复用）；本机 .nk-work/T151/fallback-builds/ 归档完整保留供 T158 回退。 |
| 暂停或恢复方式 | 会话 07（T139–T156）全部 18 项圆满收官，无未决后台作业或运行中长测；下一段为会话 08（T157–T160），核验 EC-24 解阻后直接从 T157 启动。 |
| 凭据引用（只记引用，不记秘密） | EC-01/EC-20/EC-22/EC-23 全部通过已登记受限私钥文件引用（BatchMode=yes，固定主机公钥 .nk-work/T148/known_hosts）免密访问，绝不落盘任何口令或明文密钥；全仓 app/、tools/clients/、tools/perf/、交接与证据经 nk-secret-scan 全 0 命中。 |
| 非适用字段及原因 | EC-01..EC-23 与 EC-25 共 24/25 项外部条件已具备；仅剩余最后 1 项 EC-24（512 MiB 主机与 256 MiB 容器低配挑战，到期点 T157）留待会话 08 解阻。 |

## 待办与风险

待办：

- 【会话 08（T157–T160）前置与执行项】
- EC-24（到期 T157，提供方：用户，当前状态：缺口）：需用户确认 512 MiB 单核无交换主机（独立小主机或限额虚拟机）与 256 MiB 单核容器限额挑战方案（256 MiB 容器可直接在 EC-22 上以 --cpus=1 --memory=256m --memory-swap=256m 运行）。
- T157：严格按内部 4 步必测顺序完成（1）1 GB 断点续传与 50 MB CSV/20 MB XLSX（RSS <= 192 MiB）；（2）5 表 10 万格/1 万公式工作簿与异常队列；（3）重计算峰值与 512 MiB/256 MiB 低配挑战；（4）原生与 Docker 单容器各连续 72 小时稳定性长测（每小时 50 分负载 + 10 分静置回落 <= 35 MiB）。
- T158：四组合（原生 amd64/arm64 + 容器 amd64/arm64）离线安装、重启、升级失败回退（基于 .nk-work/T151/fallback-builds/ 前版归档与样本卷）与 RPO <= 1h / RTO <= 4h 恢复演练。
- T159–T160：编写 PRD 15.3 全套交付与故障处置手册并隔离复装演练，完成全量累计回归并冻结唯一候选版本（为会话 09 T161–T195 逐项端到端验收做准备）。

风险：

- T157 的 512 MiB 主机低配挑战与 EC-24 仍待用户确认；且 T157 双部署各 72 小时连续长测需稳定保持 EC-22/EC-23 不断网不重启（中断须清零重计），建议会话 08 开启独立监控与心跳防超时。
- EC-06/EC-07 在 T008/T151 阶段使用用户授权的 qemu-aarch64 模拟；T158/T182 若需真实 ARM64 硬件验收请提前向用户确认是否沿用模拟授权或提供真实 ARM64 主机。

下一项所需权限和环境：会话 08（T157–T160）启动仅需用户确认最后 1 项外部条件 EC-24（512 MiB 主机与 256 MiB 容器低配挑战提供方式）；其余 24/25 项外部条件（含 EC-01、EC-20、EC-21、EC-22、EC-23）均已具备且主机预置就绪。


## 恢复核验

- Nookrel-Handoff.md（当前唯一交接入口）
- Nookrel-Progress.md（实施台账，末条 REC-T156-0849，849 条记录）
- Nookrel-Traceability.md（需求追踪表，815 条规范零孤项零冲突）
- app/docs/conditions/T004-外部条件与预算登记.md（外部条件登记，24/25 就绪；仅 EC-24 留待 T157）
- .nk-work/T151/fallback-builds/MANIFEST.json 与 SHA256SUMS.txt（T151 四组合前版回退归档）
- evidence/baseline-2026-12-13/T139..T156/（会话 07 全部 18 项任务归档证据）

恢复当前检查项的步骤：

- 只读运行 node tools/nk-lock.mjs status 确认锁状态为 LOCK_FREE
- 运行 node tools/nk-handoff.mjs verify、node tools/nk-ledger.mjs verify、node tools/nk-trace.mjs verify 与 node tools/nk-conditions.mjs verify 核对全部治理文件一致
- 待用户确认 EC-24（512 MiB 主机与 256 MiB 容器挑战）后更新 app/docs/conditions/external-conditions.json 并运行 nk-conditions.mjs render && verify
- 运行 node tools/nk-gate.mjs --task T157 --mode claim 确认解锁，使用新持有标识取得 Nookrel-Execution.lock 并按会话 08（T157–T160）启动

连续业务样例：.nk-work/T151/fallback-builds/（四组合前版构建与 sample-t151-volume.tar.gz）、.nk-work/T153/evidence/（ego lite 4 截图与 3 内核报告）、.nk-work/T154..T156/evidence/（EC-22/EC-23 校准、双部署 30 分钟基线与 10 万级表/搜索实测报告）、tools/perf/ 与 tools/clients/nk-t148..t156-*.mjs

机器核对字段（verify 按此比对）：

```json
{
  "generated_at_utc": "2026-12-17T17:25:51.523Z",
  "reason": "会话 07（T139–T156）全部 18 项任务严格按序独立实测通过（T001–T156 连续通过 156/156 项），并完成 4 路对抗审查与 11 项加固修复及全量回归复验（186 套件 Rust / 8 套双语 E2E / 46 项客户端与压测单测 / 17 项 CI 全绿），按边界止于 T156 终版交接并推送主分支，不启动 T157 长测，不发布生产",
  "snapshot": "evidence/baseline-2026-12-13/handoff/handoff-20261217T172551Z-059.md",
  "session": "会话 07",
  "task": "T156",
  "attempt": 1,
  "status": "通过",
  "contiguous_passed_through": "T156",
  "first_unpassed": "T157",
  "ledger_last_record_id": "REC-T156-0849",
  "ledger_sha256": "37DD8B756567947A74EAE5CF3982C34DB296237CB8EC7263593ED5478F641EBC",
  "traceability_sha256": "9CBA8E83350DF8516776D80C29A0878C5601F867E841DFCD1D228EF8AAE1D903",
  "trace_verify": true,
  "evidence_digest": "B4D16944380253046769755D150300109000C16F8F6A6A1AEBE7D13BEBF88FDC",
  "evidence_files": 1008,
  "workspace_digest": "FD30AECBF54BFB0ADAAA136F070405541F0470BDC4258A7A296BC245C4A95BAB",
  "workspace_file_count": 973,
  "git_head": "3885ce0a10382588820be8d297e8b62febbb63ed",
  "dispatch": "接续下一段"
}
```

## 调度结果

| 项目 | 值 |
| --- | --- |
| 调度结果 | 接续下一段 |
| 判断依据 | 会话 07 全部 18 项任务（T139–T156）已按编号严格串行独立实测通过：全局 T001–T156 连续通过 156/156 项（REC-T156-0849，849 条台账记录，1,063 份证据校验一致，追踪表零孤项零冲突）；Rust 186 套件 / 263 测试（fmt/clippy -D warnings 0 警告，Migration V068）全绿；写入审批与成果审核分离、等待不重复派发、全站恢复不复活撤销授权、EC-20 远端备份复制、原生<->容器双向整卷迁移、T151 四组合双架构双部署回退构建归档、T152 跨页面跨通道零泄露安全审查、T153 桌面 ego (lite) 与三内核双语无障碍、T154 1 Hz 采样校准、T155 双部署完整 PRD 时长与双语冷首屏（登录 27 KB <= 30 KB）、T156 双部署 10 万行表/万格粘贴/10 万对象搜索全项达标；nk-ci 17/17 与全仓 secret-scan 0 命中。已严格止于 T156，未启动 T157 长测，未发布生产。 |
| 下一次启动 | T157（仅启动相邻下一段：Nookrel-Session-Plan.md 第 4 节“会话 08 · T157–T160”，须先解阻 EC-24） |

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
| 2026-12-17T04:40:01+08:00 | 会话 07 执行至 T147 全部连续通过（T139–T147 共 9 项，T001–T147 连续 147 项），T148 到期外部条件 EC-20（独立备份介质与离线导出位置，提供方：用户）处于缺口状态，按实施计划第一章与会话计划第 2.2.6、3 节于 T147 通过后、T148 领取前停止并交接（等待解阻），不跳过、不提前开发后续任务、不发布生产 | evidence/baseline-2026-12-13/handoff/handoff-20261216T204001Z-057.md | REC-T147-0811 | T147 | T147 通过 | 等待解阻 |
| 2026-12-18T00:22:55+08:00 | 会话 07（T139–T156）全部 18 项任务严格按序独立实测通过（T001–T156 连续通过 156/156 项），已按边界止于 T156 并完成终版交接与全量校验，不启动 T157 长测，不发布生产 | evidence/baseline-2026-12-13/handoff/handoff-20261217T162255Z-058.md | REC-T156-0849 | T156 | T156 通过 | 接续下一段 |
| 2026-12-18T01:25:51+08:00 | 会话 07（T139–T156）全部 18 项任务严格按序独立实测通过（T001–T156 连续通过 156/156 项），并完成 4 路对抗审查与 11 项加固修复及全量回归复验（186 套件 Rust / 8 套双语 E2E / 46 项客户端与压测单测 / 17 项 CI 全绿），按边界止于 T156 终版交接并推送主分支，不启动 T157 长测，不发布生产 | evidence/baseline-2026-12-13/handoff/handoff-20261217T172551Z-059.md | REC-T156-0849 | T156 | T156 通过 | 接续下一段 |

