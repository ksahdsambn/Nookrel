# Nookrel 交接记录

生成于 2026-12-15T00:33:22+08:00（UTC 2026-12-14T16:33:22.769Z）。原因：会话 03（T054–T080）全面审查修复（4 项 P0 + 12 项 P1 安全与完整性加固）与全量回归通过，完成终版交接并放行 T081。本文件是当前唯一入口，历次副本保存在 evidence/baseline-2026-12-13/handoff/。

## 身份与版本

| 项目 | 值 |
| --- | --- |
| 会话号 / 尝试号 | 03 / 当前任务 T080 尝试 1 |
| 时间与时区 | 2026-12-15T00:33:22+08:00；UTC 2026-12-14T16:33:22.769Z |
| 执行者 | antigravity-s03 |
| 根路径 | D:/codex/Nookrel |
| 分支 / 提交 | main / 701b3d46f255c00d7d7de0e297e5e82e7f1f22d5 |
| 基线摘要（PRD） | 12F21B9862AB9BB51E3B0C0FC993E642F5C7BC4FB441ACB967C62D30D9663A66 |
| 基线摘要（实施计划） | F3EA38C49BB6D53EEDA9E975DE4087E75FCBF19DCC7D6A3CF83E9398B2C63D78 |
| 基线日期 / 证据目录 | 2026-12-13 / evidence/baseline-2026-12-13/ |
| 当前构建 | nookrel 0.1.0 (SQLite V036; embedded precompressed web dist refreshed with Brotli/gzip; login cold-start index Brotli = 24,373 B <= 30,720 B; lazy modules for Docs/ProseMirror, Tables/VirtualGrid/5-Views/FormulaEditor, docs-{zh-CN,en} 127 keys, tables-{zh-CN,en} 675 keys; zero workbook chunks loaded) |
| 冻结候选标识 | 无（冻结候选在 T160 建立，尚未到达；未发布生产） |

## 进度边界

| 项目 | 值 |
| --- | --- |
| 连续通过至 | T080（共 80 项） |
| 当前编号与状态 | T080：通过（尝试 1） |
| 首个未通过项 | T081 |
| 首个待做动作 | 开启会话 04（T081–T097）：按 Nookrel-Session-Plan.md 第 2.1 节核验基线、台账（T001–T080 连续通过）、追踪表与本交接后重新加锁，确认已授权独立 Excel 参考环境后再领取 T081（若缺独立参考环境须按实施计划立即阻塞，不得提前开发 T082） |
| 允许的最后编号 | 未登记 |
| 应使用的提示词 | 同一执行权内继续用 Nookrel-Session-Plan.md 第 4 节“会话 03”提示词（上限 未登记）；中断或换执行者后用第 5 节通用续跑提示词 |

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

## 工作区

工作区摘要（排除锁、台账、追踪表、交接、证据、暂存与构建产物）：AFFD40739B4B9CA46C768B1A3C82EC25B86983643FD0CF5563309F07F5C25A14，共 435 个文件。
Git 未提交变化 395 项（本次工作的文件均未提交）。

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
| app/THIRD-PARTY-LICENSES.json | M | 74020 | 0D472E7EC44D79DB684346D6BF4C3CEF67A4DBD8019DF2B50C8355C0718EC17C | — | 未登记变更目的 |
| app/THIRD-PARTY-NOTICES.md | M | 20108 | FCC0B9F056789783E4C5B004741BD233C620C7DD9BA5FADDFBF57F406A5877C3 | — | 未登记变更目的 |
| app/assets/fonts/FONT-MANIFEST.json | ?? | 593 | 51398A2FD36D34B3E8880721764FE7E0CC1C59DA51145A3A673F43DA70BF37D5 | — | 未登记变更目的 |
| app/assets/fonts/OFL-1.1-NOTICE.txt | ?? | 2796 | 6622B707460B5FADF48005A8B020DDD39F44451C30229590DF74498AE37391BA | — | 未登记变更目的 |
| app/assets/fonts/unifont.otf | ?? | 5105304 | 2498B80F9664FEF91E6988D7E082146A2082A7E7BB4A2DEB2FBF9A365AA2970C | — | 未登记变更目的 |
| app/contracts/api-contract.json | 已提交且未修改 | 520 | E8BAABCD6143AB05435FCD9F37A7B30B5EB8E8BC06C6C79344A8032A6BA02967 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/Cargo.toml | 已提交且未修改 | 858 | 3D0388DD85C761AD9B58064077326D22D3D83E437EF8CC43BD956ED9766E9C09 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/account_recovery.rs | 已提交且未修改 | 30291 | E5C9B9D27FAE776628E0F1BD11DCFD99CAB7BE8772762E867F6287B32316C79C | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/activity.rs | 已提交且未修改 | 15734 | 6F9E13DEA5EF7BE3417AF7CF96EDE9DDF8B137B6B56C3A9EDF2B5A711EF190C8 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/agent_identity.rs | 已提交且未修改 | 13045 | F677328D391E63B7E6BA99AA63F382782B9D11DFEAE69044A09E688E1271EBFC | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/auth.rs | 已提交且未修改 | 16839 | C517A5025B924BD37F46A6CA3CCAAA87C7EC8ED7B29384BB365420EFDD7FB025 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/authz.rs | 已提交且未修改 | 19219 | 8ABFA821911FED3912134488DAE33C497FD233930145086DC39C56D1C12A7764 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/bootstrap.rs | 已提交且未修改 | 9729 | F9E146FD4779B2773B69D33B64CEB80BB05B606205CD7E8DC956013B87209F04 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/comments.rs | 已提交且未修改 | 29520 | A4F8DD53AA56ABA1CCF00FDF2ED71015676C7A64B2FF7609556903A87C142D2E | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/config.rs | 已提交且未修改 | 21517 | 1EEA149028144617D472B6374E058DACF7751EA64DB76F7021602383F9F87922 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/credentials.rs | 已提交且未修改 | 23349 | BB47231D45A697E1E782329312F462FBA0285AA4B00F04E4F67D89AC6D999A74 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/db.rs | M | 83570 | 8DD0520CAA4EDAA94FE8D52CA9AB4D0D4A81DCBFE4D50026C40FFA8BBAB45813 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/doc_exchange.rs | ?? | 37279 | 2EC4CE1F4FF3EAAEDFFC0305BCFB318693DB0ED3E08B3341957A2AA4390B3B3E | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/doc_org.rs | ?? | 41679 | C64D9E72C9DFC01B729027537114DEE550443A5FE9172DD8FC2157F165DBB294 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/doc_pdf.rs | ?? | 19174 | 91F2E6F5E58BF1466F77A75AD717E1D5BCE7FF1147F827C4915185019CBA0F30 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/doc_table_refs.rs | ?? | 97430 | A0BE30BADC675F5D3C8361443905EAA267CE90A9C46AAC635A72DE9FA534DE7E | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/documents.rs | ?? | 60033 | 1723CA7385565E629D20C1EBB30CF33932F9A95EB22D4F32B6B0437E86E6A860 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/edit_lock.rs | 已提交且未修改 | 12766 | 607DC4FE59A42727377263B33CBE486A74F59CAB522DE630E8F514B8FACDC512 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/file_center.rs | 已提交且未修改 | 28024 | 92186161DC9149A2DD14528EB064D9C73959FFA9FD4BBB41C13A9C0B919DB1A9 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/file_preview.rs | 已提交且未修改 | 12839 | 069F549E69847D8E92CCE78A89FCB1AC448C3D14C1564D7AA6E9F40B1FEF4263 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/file_security.rs | 已提交且未修改 | 20728 | 7B31D631BB0834E48A5AEBFE92105549A6EFE4E62AAB07F89F77E0432AEB05FF | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/file_store.rs | 已提交且未修改 | 32651 | 07FD29B98EFA4690B947046EC6AB19E5FF0EB84FF55D45BFC4CB2FBF72BE67E0 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/file_uploads.rs | 已提交且未修改 | 30051 | 0F0BE65AF12A841D67F43FF8C9A90C46E4294343A8B6C6CF13232E201175141D | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/governance.rs | 已提交且未修改 | 21170 | 851D3700678BE6A2B4C65EBBE82A1F864CB42A55B3CDCFEC51891A053EF87E86 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/idempotency.rs | 已提交且未修改 | 5024 | 7EE4BAD8F1947837810C3CC1107263867D60895DAD3C2EF10404CD4C0885D824 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/identity.rs | 已提交且未修改 | 15764 | 17ED654E3DD1296ECF3B1C2E523FEFB9386D48C5A43AD472942CA49C089BF8C0 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/lib.rs | M | 3439 | 415F056446F55349B339D221600B75E4825ED333359194B22E66EEBD1A474443 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/limits.rs | 已提交且未修改 | 19591 | 1FFFA0D4FF7641A86EAAA4AD3D6E20DC22B07320BBC3B5FF0B4953C89E845124 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/mine.rs | 已提交且未修改 | 19661 | 38D9F0D6A3748FF1E5B59A1425C88E3735B7BA7EFD53CE3B2B1CCC37F038264A | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/notifications.rs | 已提交且未修改 | 28874 | 66A9522B9FA412580826C32D356D9EB4C5E2E649943B4C5BACD428F3505188A5 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/observability.rs | 已提交且未修改 | 9196 | C8A981774D9E1BC81C8A9D2AF023E70D39CC57BCDC156D0EFCB6A4C4C8D83584 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/offboarding.rs | 已提交且未修改 | 30115 | 97443314CEEDA5891B4BBB1F8664DB6EA80956F2DFE0045BD6568BC5261C6F7D | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/onboarding.rs | 已提交且未修改 | 18100 | 9DCA1106FFD2677D7A20B471CAB083300539909BDC4DD2A4BB85A1DE40213C9B | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/outbound.rs | 已提交且未修改 | 6278 | 9316A01488C78971B94694EFF5C4D532DECEBAB5BF3D773F2E720C6D8919B76B | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/progress.rs | 已提交且未修改 | 28794 | F5F6B7E353EA19E26720277CDA588294C078EE03B95E3A840728D93482712C09 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/projects.rs | 已提交且未修改 | 52319 | AD231A2E02EC7D721173B0C9177A96B6833EA901CCAAEDEB676AD225ADC084CA | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/queue.rs | 已提交且未修改 | 26217 | F2EBE8BD27AB17A490CED7C4C19CF6CA012E47AD62A54E343D490B57E4F6655A | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/recycle_bin.rs | 已提交且未修改 | 15452 | 846E34F6647A9BC9D507A823C8CF695FF788E37CA0DB5CB4807F93830E311D07 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/revocation_guard.rs | 已提交且未修改 | 10437 | 6428A87096A0EAC6A23F241143CE3BE8EA8CFD7641135EDCD7967F0B692EDE05 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/scope_guard.rs | 已提交且未修改 | 7707 | 5E06FBD4EF281CA15EE56D5F472511D3E6548F3014E40B663F4BFDA05EAA7B4B | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/session.rs | 已提交且未修改 | 40834 | 871D3AB0D70AC07A3F55D73867E2F3EE6B928C9A33D9E2892EF2BD98BB44629F | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/table_fields.rs | ?? | 139675 | 4B3169CBCEFBD91A32D19268FE6AB9D16A611C57556F70871CA7D51FE8CE3223 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/table_formula.rs | ?? | 269188 | CB32875770972F67DFD959EE0A541A38EA3F8B8F754B71EBA8AAF1B52D8B85F9 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/table_relations.rs | ?? | 131887 | 7C7BE58D916DCBF89F3E8770B8EC624C2204E5613899DCB196CBD88D283B74BC | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/table_views.rs | ?? | 261975 | 30C482B005D960E9EC5521CCCBC9CB336F9C6B95B0C13870E290E3140A452DCB | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/tables.rs | ?? | 166302 | 0CDAED903CA4DD7B955A2A647D1AA5CEF449BAFB1D1FAB8819E0241C558C7CA5 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/tasks.rs | 已提交且未修改 | 127587 | 905A57B58E02F4037870F68F8E8E731139A140933B5780304149128BA41A8CEB | — | 未登记变更目的 |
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
| app/crates/nookrel-adapters/tests/t049_immutable_file_store.rs | 已提交且未修改 | 8833 | E2D7C806554D11F27456988D220CCDD2430A2F00FE71E2B6FC17FDE174BD3A74 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/tests/t050_file_security.rs | 已提交且未修改 | 6453 | EC6C6194CA4EF58CCAA8A3A903F1A31878400D7E0F32F6948B9445EC37FFD0EB | — | 未登记变更目的 |
| app/crates/nookrel-contracts/Cargo.toml | 已提交且未修改 | 350 | 1BC9B89A43430BE642AEC9ADBB34560B467F2B6936048D58EC20F66F4BE874C6 | — | 未登记变更目的 |
| app/crates/nookrel-contracts/src/api.rs | 已提交且未修改 | 5034 | 1126DE4D73F4FFF370FD617991CFD9C4EFCDF5CA46C9150F8A2144EFBD0FC2BE | — | 未登记变更目的 |
| app/crates/nookrel-contracts/src/lib.rs | 已提交且未修改 | 5403 | D890EF8CCAD220C8AA8335128E5954B104BD84CFF695D86A253718C26113A6F5 | — | 未登记变更目的 |
| app/crates/nookrel-domain/Cargo.toml | 已提交且未修改 | 339 | 0314B6D32335BC7446F4139053E1C6B6453B36CBF5E0DA41045273EB3F5D8A15 | — | 未登记变更目的 |
| app/crates/nookrel-domain/src/lib.rs | 已提交且未修改 | 1841 | C4638DC7376E1B4A292E203E49B2FA35AFA22F9E0CDE67400B9E6A9A92BF020B | — | 未登记变更目的 |
| app/crates/nookrel-server/Cargo.toml | 已提交且未修改 | 463 | 02284D138A859860604AE11B337CE00BD7EA29EC4AB7920936AAB32503AFB62F | — | 未登记变更目的 |
| app/crates/nookrel-server/src/main.rs | 已提交且未修改 | 9518 | 5569BDEAAF38DF6119A4B7670FC997D0F633540CDCA4BD8A4596E144A5424FFE | — | 未登记变更目的 |
| app/crates/nookrel-web/Cargo.toml | M | 651 | 0BC1D0CCBAFE60A20FDA84065D8BCAE9293FB0854BBA00B41E6D15AE858E7914 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/ActivityView-BALF8og2.js | ?? | 6024 | 59ED111139E022F2EED1FDAA296D6563544E2015C73720138FF3A3BC3AD3758E | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/ActivityView-BALF8og2.js.br | ?? | 2070 | ABAEFCB3616EF149892D0CF746127A4ACC0A84A3E41A661F68EE1AB9ABB3E876 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/ActivityView-BALF8og2.js.gz | ?? | 2270 | E1D34F324BFA20D0BC0EA42AC190FDBF9176CAB7EE204B2CF19EA8BF702D463C | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AppShell-BZ50Gwcn.js | ?? | 36456 | 9AFF4F3E3AD247DFA8AB99C18AA5301A3AF415E5FDB5B7DCC7E0C7BDB3038CF2 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AppShell-BZ50Gwcn.js.br | ?? | 9382 | 3DBF729D2D4BD7028AC6FDD232C13355CE7DBBAA1B3FC881CA3E83CF3290D762 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/AppShell-BZ50Gwcn.js.gz | ?? | 10200 | 00C3205F68C8227F7F537018838247B0D61D095A07F11F45CB486C82C1ECCE3A | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/CommentThread-DMoecaRG.js | ?? | 7132 | C8887506944B35C6EEFE2C8315E62E1C54585B43C15C95797C4DF7290BD1A509 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/CommentThread-DMoecaRG.js.br | ?? | 2086 | 8EEE331D532B9DCFC6B270194ABD5110B248FC4FC6F7D32AD891306316087180 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/CommentThread-DMoecaRG.js.gz | ?? | 2303 | B6686594AE606C1D0F6CDD3025C384E096182AFE6E577920C7BD3E379167E290 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/DocsWorkspace-BdLEDA4t.js | ?? | 42433 | 0B2826B0AC357B2C40CFB85712C48F9ABF3D5F5B10CA9F1B89C9B128E389AC8E | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/DocsWorkspace-BdLEDA4t.js.br | ?? | 10197 | CD5B84FEFAFBEE91AD73BBABED72FB17732BA490D4ACD49D37BBDA9D5BBFAB27 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/DocsWorkspace-BdLEDA4t.js.gz | ?? | 10879 | 46B4455A4AADDF6872C4828A831D80C767971634F6F4B50A2BB9DB2E6C28E9C4 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/DocsWorkspace-CMZv-L6a.css | ?? | 3875 | CFEF6B38991EBD71A6875035AF5A0C738D5B170534BCD9694DF105C84081E100 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/DocsWorkspace-CMZv-L6a.css.br | ?? | 915 | 1E1CF16397B2C69DC9CE958D75D84B62DD4AC1F9CC970D7E32B2C7D700BFDAA3 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/DocsWorkspace-CMZv-L6a.css.gz | ?? | 1025 | 3E94E2CA2FF457FDE6C14D9653F92C96887B052CC61F4A648284B5F15FFF365E | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/DraftTestPage-BRtqfc9v.js | ?? | 2984 | A313E392CEA0D3779FBDA90C10E5FC710CB60987C8B54E88AA988553B86990BA | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/DraftTestPage-BRtqfc9v.js.br | ?? | 1244 | 167B2948773A3478EB0759936D97DD60E96864F747041F595EFA8E6766235C50 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/DraftTestPage-BRtqfc9v.js.gz | ?? | 1374 | F856FD526D4637F38D7078CA5F145BF74D4140B172B7292FD584AA394D7E88DF | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/FileCenterView-oOAYHYiF.js | ?? | 12088 | CB8281A31469E441A15FC2FD910FC483A0C30F5B1835FA291C4AE342134EA104 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/FileCenterView-oOAYHYiF.js.br | ?? | 3655 | 7FDD3C5C0798F73C604820D0CA12F36EF44E3F6DC69BF9AF387375D87E9281C7 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/FileCenterView-oOAYHYiF.js.gz | ?? | 3956 | 31A1AF628E3F65EE3CA615A5E5BF68F4A43FD57FC73B2469714F70149307FEC5 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/MineView-CyjPmokl.js | ?? | 8026 | 45604F44E927788FAA07CD4EF117DD50707D3C0A69CBC8CDAC2F3BF908C11B52 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/MineView-CyjPmokl.js.br | ?? | 2320 | 83C2B91B0C53E158546FDF8E97B9EF60DB303860BC93B0A01E460F4B76920638 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/MineView-CyjPmokl.js.gz | ?? | 2581 | B5BBA9DF287A24B255ACB4C93CF8C706F8200B6856B93AB3C8F4F587EE748182 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/ProgressView-B6ibw4Zz.js | ?? | 9829 | 6A386483F293CD10A273602FEBE4EE4C480B5A4B7CF1C12288DDDACBF9B36D2B | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/ProgressView-B6ibw4Zz.js.br | ?? | 2969 | 1CDC7BB03FF617408EF801A41B704EF02E1E529C689EB4AD384C1D9FD9786B9E | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/ProgressView-B6ibw4Zz.js.gz | ?? | 3285 | 61A55360DEF5CDCD15FBCB7BCF3994522FBE4E41AC46956C145290D6C2390D22 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/ProjectHome-CuPdGcLa.js | ?? | 17271 | D9F85A544F4748E570792267FF4CEEB07106F802CB47771FCF44040A41E1D72E | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/ProjectHome-CuPdGcLa.js.br | ?? | 4640 | 0A2BE2E083ABA8D6141D306C686F2C82CD5FBF0FCB055DF247FCE5A16496278E | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/ProjectHome-CuPdGcLa.js.gz | ?? | 5015 | A0225C09A692BAA8E9BD8BB15060304CDAFBBAB04D86204F902408E716DB977C | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/ProjectsView-D7ww3vKh.js | ?? | 14079 | 07187234CC4FE8F24C0AC8C1D5F76DEBAA901253F8F99E1F5AA99F94A2C092C0 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/ProjectsView-D7ww3vKh.js.br | ?? | 4285 | B53D4BF403572E3CF01831DBC22C7B969E53A76A81BD871E91C58E8E3D5E624C | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/ProjectsView-D7ww3vKh.js.gz | ?? | 4675 | B4EE1507B65AA8407804220D504D594322C607AB0CBAF88D5AB3E42390FA6753 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/ProseMirrorEditor-BCDFKXLr.js | ?? | 18228 | 1B054E4EC7B589552E91E0C0974555BED26B26AA3286E77AAC69510B9069847F | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/ProseMirrorEditor-BCDFKXLr.js.br | ?? | 5792 | EBB87CD3B4DA46FE3AA3E4E18A3F593B08D49AFE49B0CAB41B880D89BB30730C | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/ProseMirrorEditor-BCDFKXLr.js.gz | ?? | 6145 | 8A0983FC7BDC1A863CAECB53775708CCE9EEB16B37BC7ADB123A8DC1BEA02B9D | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/ProseMirrorEditor-EoabOCzU.css | ?? | 1833 | E6275B61D6A424359951D30B27377CD70D45E484B2DF19082D0B6A90A1036255 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/ProseMirrorEditor-EoabOCzU.css.br | ?? | 539 | 730139F890C7CF54A8234D13F53BC07309A3B0B646C9B15BBC7C4650C02EB788 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/ProseMirrorEditor-EoabOCzU.css.gz | ?? | 634 | 57B57629B504E1B97A84BB3149C371DA178CE1A40D89DCBAD83784F410235BDD | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/SettingsPage-CHV2BEu4.js | ?? | 12823 | BAE25D721E63D0949D8ABFC78FD8292F8020E29E5D560499FE6D41F50CAE59CE | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/SettingsPage-CHV2BEu4.js.br | ?? | 3513 | F121F7925D108BD35386C5EFEA67A7D8AE63B5378254AB1C1A7FBF61B83DCFCC | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/SettingsPage-CHV2BEu4.js.gz | ?? | 3837 | E3B4C5AE3ABD12508A504958FE91EDFBAB9FD2565E2CD9A89DE847F2037D27B2 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/TablesWorkspace-Cd442qj0.js | ?? | 321469 | BE09A59C83306CCD36021109CEC91C1A96D6C0473897266F0D8DDB1326E2ADFF | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/TablesWorkspace-Cd442qj0.js.br | ?? | 65656 | 6703C207AED70622AB510280533272D4B1AA51AC1E093139844656E9E700AC06 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/TablesWorkspace-Cd442qj0.js.gz | ?? | 76682 | 1EB284910DADFA8E63325A1A71535981B84D7B1C5DF741F0E9B9001C7472D006 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/TablesWorkspace-jM6xfTHr.css | ?? | 35774 | 4DE9CE1E1B1D930A9A6C98AEB141EC8E9DCCC7FEF795CEB0628758721993DF3B | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/TablesWorkspace-jM6xfTHr.css.br | ?? | 5407 | DE2CAE9D643DAC205B2DD820369FC861D01636C4A6126DCEF54EEEBE6C9A5CF1 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/TablesWorkspace-jM6xfTHr.css.gz | ?? | 5758 | D2696E7C62859FA47A9596284AACA2E55C5BEDE449D458AD84E9A3A5418BE85C | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/TasksWorkspace-Bwmry6jW.js | ?? | 47074 | 6782F911C0CA376C4EF69D50104EE6AC4EA1341DDD08660AFFFDAC892FB54EE3 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/TasksWorkspace-Bwmry6jW.js.br | ?? | 10250 | 62A43ECF34151528D603CBB5738FA537D91C418F5A569393A5157830A7317287 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/TasksWorkspace-Bwmry6jW.js.gz | ?? | 11176 | 201DC710A0FE678FD89F96605CB3AB0FC022AE94E47CA4C910009C10A60DD04B | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/dist-7A2QFgUL.js | ?? | 46321 | AB28839F7A2BE478BF5F704945101048F0089AF48F043121120804513245F448 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/dist-7A2QFgUL.js.br | ?? | 14164 | 3C6073F331DCA4CA365A2F9190A103DD774C024B915EB9439B017554FA107DB9 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/dist-7A2QFgUL.js.gz | ?? | 14555 | FCD8618BA0257B33D1968D0CC9C5EBBA6D8D0CDDEFE471BF8D59F1EE287B65D1 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/dist-BVTJwWXo.js | ?? | 45575 | DB561A363AA92080F4DF524CD9A5A51A2D29320A62718AD9BECC4E20CE905B9E | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/dist-BVTJwWXo.js.br | ?? | 13143 | 014F01E1CEBCE185A2EBA83ACFB64D18EE573BE0DB32DBEFA694785FB761E800 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/dist-BVTJwWXo.js.gz | ?? | 13503 | 0A44D4E9FECAC69314D0DD85704744AFBB492463AAD2DA0092E2F9A14D116FCF | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/dist-D8IC1Fqf.js | ?? | 9999 | 8D17DE9A4D7F64C8E1338F3E97D994050F093D842B823D79D45F283509856554 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/dist-D8IC1Fqf.js.br | ?? | 3257 | BAC7AC4945B3FB00DB7F1C15C958CDEE0E3CC42E5134601BF642F0D0EFF552FD | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/dist-D8IC1Fqf.js.gz | ?? | 3326 | 3A45883C51793863B432545B5E39A489FD198772F3B4537863FA9A8216F7DD23 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/dist-D8kIH5up.js | ?? | 2736 | 90A8F2D12AA852A3AF2487D47E6F23135E3DE11CB72E8B628FF6424D9B7188D1 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/dist-D8kIH5up.js.br | ?? | 1251 | 98DA9FD66E15B52A17C23F0F2989576807B7E47E887BBB3E1EBE9414389C3DB5 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/dist-D8kIH5up.js.gz | ?? | 1346 | FD4D24E367FA70654337E496722AAE3DFB34C4076D0D495BEE10C9B76A36A6A1 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/dist-DQkrx3H5.js | ?? | 99245 | 4805FA3AAB0F7F01E6A027EECEFE6B1C581729625CF5FFA6A3355959C8CD831D | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/dist-DQkrx3H5.js.br | ?? | 30425 | FED1F7D1AD4BF8388F221247A07D605371303F0BD5C62340689573D357A308B7 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/dist-DQkrx3H5.js.gz | ?? | 31899 | 278412DACFF4471B95BF811528AC3C75CBF2A8146562B3DD670739DF0727CE53 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/dist-DUUsLrcv.js | ?? | 3160 | CC9F3DAA8B35A4592A0AB729EA4989920A3E7D17DE0E229C5515F6D33670BDDE | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/dist-DUUsLrcv.js.br | ?? | 1456 | C9A0A59A5E1F98DEED0186E99BFD6254A25353831811FDD024A2ECC8C9EA8D66 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/dist-DUUsLrcv.js.gz | ?? | 1526 | 09590FE9A2EA7D524229DD1BFB50813586E2B4CA3EC4447FAE4FA850D5DD5A56 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/dist-Xh4J3TUr.js | ?? | 12577 | 706EA6F10853A57D34992EB3026675E92BAAAA1417AFD47A0479EC22A12FDD3D | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/dist-Xh4J3TUr.js.br | ?? | 4171 | AAB844E8E2AFA3954738E49BB1C0AAE298C91C69B01C5B56F3CFF6F4FCDC7356 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/dist-Xh4J3TUr.js.gz | ?? | 4346 | C8FFACECE7B5B6D589252873318DCFC01754A0EFE28E6365BA02AE71103D2CAD | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/docs-en-BOymt-jy.js | ?? | 6184 | A69A550D37175BCA832136C2E9F2A2DA9C1EF749727F518BBA55E1C9400250C2 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/docs-en-BOymt-jy.js.br | ?? | 1975 | 7FC30E0AEB1AD0BB9077FB66D06B10F81744DB6E4AC7C7B648953AE418AFC8DA | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/docs-en-BOymt-jy.js.gz | ?? | 2108 | BDC276800C708FD5171FB2DB1898A4FCA6CBDED9A2445272ECB3179BE91FA82F | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/docs-zh-CN-BlUtK6k9.js | ?? | 6241 | FB65B89508A11E36261753FEC22D5F596D170C75D26F6FCD6D5E66AC579CC80A | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/docs-zh-CN-BlUtK6k9.js.br | ?? | 2131 | E2502E83F4530AC74AC3E0297851591EC1C35C9B96EAE62E9B2EFABB996F3721 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/docs-zh-CN-BlUtK6k9.js.gz | ?? | 2493 | 691EBEA4B7F25FB8861DF20EC28683FAB3A05583BA64039DE21F17F590F54B27 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/draftStore-DAWfVoOt.js | ?? | 1589 | 50B0AE1A697A27A5DA98EE2216FD6379667191031C92CC5A75FA61A2659F6E67 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/draftStore-DAWfVoOt.js.br | ?? | 584 | C7C602F6CC29BF848232225387582C1EB37CB5F3C6C2CB23D2644E42A87432FC | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/draftStore-DAWfVoOt.js.gz | ?? | 629 | 9BD6F26EE6D3A9E449935AB22070E6BDCA7B102119FFBC8ED59FBDD910DCE18D | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/feature-CTIxuY1S.js | ?? | 477 | D7FF9C7EC934198F047428078876A2FD876DE2FA49C43437A9EBCDC10FF6DF5A | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/feature-CTIxuY1S.js.br | ?? | 265 | 12D94F68D6D1C230F4975C215A979510E58DCFA7C939F1BEAA41B3CD1E6BE5F0 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/feature-CTIxuY1S.js.gz | ?? | 297 | DB848FF159403EF4063F70A189B95C05E694700AC3A04DD934E1AFD9D93B83EA | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/index-B53AWa8z.js | ?? | 70705 | 30B2349AFFF57D84C9F58C8868551B865312680047A23118CEB31D4815E07BF8 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/index-B53AWa8z.js.br | ?? | 24374 | D14236650B95F9F670E9BDB5645F6DCDD3D05A6701B614F9A82C28E3CC055A92 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/index-B53AWa8z.js.gz | ?? | 25306 | 93CB02F3BF3D42EFBE13BD5B35F0ED5B1DADF6828A9F263608231D01C21FE8A9 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/index-C8DDskWU.css | ?? | 4679 | 47496D124A552A3CDF6759C99FB012E2937E7A66182BF68C480AE4887BF85A1D | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/index-C8DDskWU.css.br | ?? | 1214 | 04A2DC2C66F16C2CBAAB4BD84FDEBE3F2D70314D6789128A28F7B2BD889390A4 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/index-C8DDskWU.css.gz | ?? | 1351 | C2717CAF325A67734CB799D74CE4C6F2B1E7E38E65F015F051CB845E526BFA76 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/locale-en-CM6WFDUn.js | 已提交且未修改 | 21006 | F0294D7FAF06952FF375FED537DA28C6FC490C6F5AFBD089F9119637C3F7E6ED | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/locale-en-CM6WFDUn.js.br | 已提交且未修改 | 6014 | ECDE5ABF57DFFE780C7CC50799CB94C27CE187CBEF6F3374E4BF2B616C9F1FF2 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/locale-en-CM6WFDUn.js.gz | 已提交且未修改 | 6353 | 89A4A48B7D20157ADEB27769E93C1C9B111A7BE2FBE99EBF7010AB742629624E | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/locale-zh-CN-Dhgbpb5F.js | 已提交且未修改 | 20628 | 20305E8C3ED9E1503D14DCC7E94D3F4085F4D06C4EF080A543C84CBAA4C51B88 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/locale-zh-CN-Dhgbpb5F.js.br | 已提交且未修改 | 6283 | 5DA8FBEDE37D0EAA3CDE9831454F8D378A62904B497619C799ED8ECAE6C09C60 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/locale-zh-CN-Dhgbpb5F.js.gz | 已提交且未修改 | 7188 | 46B738A9A0B94A270FA58455FDD80E8E4F8291F6A33F766716FBAF5FF2C4D182 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/rolldown-runtime-P3Pd_6ND.js | ?? | 220 | 2C55C133304E5E5F2CCCFDB0CF7DE66D8EE0F14725202FD1533084FE9F2F300E | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/rolldown-runtime-P3Pd_6ND.js.br | ?? | 164 | E6A096EA1956FC4AF0C4B41091517E1FF6C4A81AADF8FF81BB58C231B54F2B91 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/rolldown-runtime-P3Pd_6ND.js.gz | ?? | 196 | 4A0DCF77E9441AC98C59915D4E8E6194D368F2397AB0C8F52FE181FA5D52B27A | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/tables-en-CmYdf9oD.js | ?? | 35766 | A7A8A783E587DAD0CF7A269CE0E52E054C108D454E4D477A0627CC0AC7D3E881 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/tables-en-CmYdf9oD.js.br | ?? | 8861 | C3F6EE26697781151CD3DEBF64DD00B8BAE7183A5152EC44B4FD547DF1F0C0B1 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/tables-en-CmYdf9oD.js.gz | ?? | 9229 | 5A1C550B4806F3FBB48119B12807FC217938EDF9CF86EB8A6998AE2A361C74DA | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/tables-zh-CN-CkL5w3Wc.js | ?? | 36133 | 3640647ABFEF9DAFCC940DEC71A469C4AD0BE9BF4F9778497C63500BF4C289E3 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/tables-zh-CN-CkL5w3Wc.js.br | ?? | 9310 | 3F175971888DEC11161708B0A655E00277D07B44398B2262D5CE64238A243FEC | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/tables-zh-CN-CkL5w3Wc.js.gz | ?? | 10442 | 66968C947098CD46D0EE77D3002132F081F28F4D52535C0212D31A86E40938BC | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/index.html | M | 394 | 560646464B26CFBEE6F259A7388A19F12C73287E2917994B094DE7FA4A6527C2 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/index.html.br | M | 175 | AB8AA1BA70F4CC1B15541C69328DB8614F53A670843698B0FC7CA7494B6037C7 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/index.html.gz | M | 267 | 594D598277BC10427AA77B33B931F57C8310053CC702FC4D6651A8AA83B49A20 | — | 未登记变更目的 |
| app/crates/nookrel-web/src/activity_api.rs | 已提交且未修改 | 4490 | 2C0D8F0230F3CF78F07FA45544C377A3DDC15427FE06D00197595EAE88AE8E47 | — | 未登记变更目的 |
| app/crates/nookrel-web/src/auth_api.rs | M | 65290 | B480A609648245470A5E710980E7B16F58FD6F7EE7263069FFE61DCDAC02F9F7 | — | 未登记变更目的 |
| app/crates/nookrel-web/src/comment_api.rs | 已提交且未修改 | 10702 | 881C1EBF63C7E6F7C8FB2C08AD86F18BF6FC5CBB4B4F78C4BE0A46C2A4E417DA | — | 未登记变更目的 |
| app/crates/nookrel-web/src/doc_api.rs | ?? | 61202 | 82B49B42D585A0D0CEA649882AF7E8A8A1161CF253E38152A723157CC1065635 | — | 未登记变更目的 |
| app/crates/nookrel-web/src/events_api.rs | 已提交且未修改 | 17196 | E271B325852B08409FE8B9191F087B450250061F84553830D42D99C66011DDD9 | — | 未登记变更目的 |
| app/crates/nookrel-web/src/file_api.rs | 已提交且未修改 | 31080 | 53E9A7A2D1E7872CF73849A11A92345FF510FCC6FA16168E8B6F0B09AE8D4BA5 | — | 未登记变更目的 |
| app/crates/nookrel-web/src/generated_assets.rs | M | 23521 | 4DC3EFDBF71A22E5D86D305E6760305F4CEB2585A17AD21FA07C3E7BA3148AFE | — | 未登记变更目的 |
| app/crates/nookrel-web/src/lib.rs | M | 19608 | 6474004B8BA84042068271046A3AE742A274D6C0841821F09BED2D13DC6BC464 | — | 未登记变更目的 |
| app/crates/nookrel-web/src/mine_api.rs | 已提交且未修改 | 1656 | 3DD89772587DA585E2E879832C83261D38AB72E5B423AE45365693FDC900ED9C | — | 未登记变更目的 |
| app/crates/nookrel-web/src/offboarding_api.rs | 已提交且未修改 | 10253 | 4FCA4A2641471FCF68D3B402BB08209D3DFBDE3E90EF9A97F8C223AAFA84D6F0 | — | 未登记变更目的 |
| app/crates/nookrel-web/src/progress_api.rs | 已提交且未修改 | 5116 | D4099E5FCA31786505B79270F20260ACF39FC63A2F1EDCE57B765ED9C89A66D5 | — | 未登记变更目的 |
| app/crates/nookrel-web/src/project_api.rs | 已提交且未修改 | 25988 | 22A83234CBC0A6D21E7E251C0A7FAE948D1FC272984A7031E8DB59E76B0E81F8 | — | 未登记变更目的 |
| app/crates/nookrel-web/src/table_api.rs | ?? | 142925 | FE633BF0D11A28578BF50082D5C586695DD0D7EE07C7CC12E62642C7B8F48E69 | — | 未登记变更目的 |
| app/crates/nookrel-web/src/task_api.rs | M | 35891 | EFFFE37FDFF7679F9EDF26E56FF96451F5BBBF0B91CE4ACEEB538DC1BA3C3209 | — | 未登记变更目的 |
| app/crates/nookrel-web/tests/health.rs | 已提交且未修改 | 7120 | 66FA8B9B176753D94D6B9D278DDE794CE727784F077FB535C80C8ACCC38B1C87 | — | 未登记变更目的 |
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
| app/crates/nookrel-web/tests/t054_documents_core.rs | ?? | 18912 | ECC505E9EE3BF93196ACD889F925EA0BDBD4685ABF7C90A768AA1A0B07F27224 | — | 未登记变更目的 |
| app/crates/nookrel-web/tests/t055_document_blocks.rs | ?? | 7558 | 1195CCA8FD839717A2BA6A5B0EC33EDF3055A0DDDBC9D89C2C5CC847AD726AE7 | — | 未登记变更目的 |
| app/crates/nookrel-web/tests/t056_doc_org_links_comments.rs | ?? | 14511 | A049389A4D4E9B05B919CCE6CEA58AB7D59280F600E6C23271B1F0CCC0D4358E | — | 未登记变更目的 |
| app/crates/nookrel-web/tests/t057_doc_exchange.rs | ?? | 12925 | 0F6E4E294A281781F3EDCFE7AC8128D3074AD3EF3C12DC2693AF5677AD193288 | — | 未登记变更目的 |
| app/crates/nookrel-web/tests/t058_doc_pdf_typeset.rs | ?? | 10477 | 71C4A4B5FD954E7F1615CC01B8951BB93EACB780F489648C19108635BCFE4822 | — | 未登记变更目的 |
| app/crates/nookrel-web/tests/t059_tables_core.rs | ?? | 12607 | 1EB2657EC02618DC2E95E18D3D556982CF8A86E985D8C32291C246A4E2EA9EC6 | — | 未登记变更目的 |
| app/crates/nookrel-web/tests/t060_table_leases_batch.rs | ?? | 15788 | 10B2144B851D738CFBE464A8694D7EEAA9D296D204777170815F7D7686C538AD | — | 未登记变更目的 |
| app/crates/nookrel-web/tests/t061_field_types_text_numeric.rs | ?? | 10500 | E96B291709850F760270BA3C5A8EF233060E04C8333A796EB89F9FEF3C29141D | — | 未登记变更目的 |
| app/crates/nookrel-web/tests/t062_table_temporal_select_fields.rs | ?? | 23770 | 30DDECE296D13122CE25F0D6EB32F7539E6792735CAB31D3FB0D90FB99F14335 | — | 未登记变更目的 |
| app/crates/nookrel-web/tests/t063_table_refs_system_fields.rs | ?? | 30164 | 8241A4D73AE8D7D57FC04B3459A5E056747DE422D9766DE58991408DB71DEF7A | — | 未登记变更目的 |
| app/crates/nookrel-web/tests/t064_table_constraints_deps_sensitive.rs | ?? | 38202 | DBAC4F597CAE089C161C02695C7A1A4F02C6CA6A5B23B536D8E1937E882AACDD | — | 未登记变更目的 |
| app/crates/nookrel-web/tests/t066_grid_batch_clipboard.rs | ?? | 28301 | 100098D6297D3A617EF3807F461218E52DDAE787BA6E0BD712F311CD07950E8F | — | 未登记变更目的 |
| app/crates/nookrel-web/tests/t067_grid_layout_reorder.rs | ?? | 24792 | 9D10A178F874B68B8BF7445C4087011B93272E828B6045AB8AB7281BF180C993 | — | 未登记变更目的 |
| app/crates/nookrel-web/tests/t068_record_detail_task_links.rs | ?? | 24834 | 162437365DC5E848B6563E3FDCD704DEA8D87FA737C915974D0B90364A59B245 | — | 未登记变更目的 |
| app/crates/nookrel-web/tests/t069_filter_sort_group.rs | ?? | 36855 | D745FE327DAFE62894C532DBAFAD18DB656E71AC1E088E474FCA59BA9BB8C88C | — | 未登记变更目的 |
| app/crates/nookrel-web/tests/t070_batch_update_jobs.rs | ?? | 35991 | F9061A7F2A1D8E3BB98882330695E4590B85D3CEE6106164AC9C50D1CABC1C36 | — | 未登记变更目的 |
| app/crates/nookrel-web/tests/t071_saved_views.rs | ?? | 34445 | 5D305DB1B85835461E3A67515C9EEC84030C73573377E1E738BA512D44C17620 | — | 未登记变更目的 |
| app/crates/nookrel-web/tests/t072_kanban_view.rs | ?? | 40502 | C68B4E1401B96FF1ACF421E360BA12B1A066B7DA4E4489F03003EE3ABD50D5E8 | — | 未登记变更目的 |
| app/crates/nookrel-web/tests/t073_calendar_view.rs | ?? | 52072 | FB2822741CCE93201545CB803DE7AF14AD624D02C4A95ECF93CAF5BD202F27F6 | — | 未登记变更目的 |
| app/crates/nookrel-web/tests/t074_gallery_form_views.rs | ?? | 49068 | E60C0532F8BD0C92994262904906A9FB2F189E9862F76DD725D63651F9F6A5BE | — | 未登记变更目的 |
| app/crates/nookrel-web/tests/t075_cross_table_relations.rs | ?? | 36941 | F07FD5FDDB4ADADE05A7EF9664ABAF40667F0250B1356DE27EACEDFBBD70BDB1 | — | 未登记变更目的 |
| app/crates/nookrel-web/tests/t076_lookup_rollup.rs | ?? | 32766 | B0958A1FE20EC1088B49CB093E4AA4FD940580CEBD206BCF04180C4DB75DAB5C | — | 未登记变更目的 |
| app/crates/nookrel-web/tests/t077_formula_ast_deps.rs | ?? | 29354 | D1E5E02C47F0B2C54AF13D28B4AFC3860F8B61A26387771E3CC054979C56BBE5 | — | 未登记变更目的 |
| app/crates/nookrel-web/tests/t078_formula_functions.rs | ?? | 66332 | B71EB708C8D0740037BE3CBD9D0CD69FECACD8FDA31EC0C9E58E4ED5D6D58D0B | — | 未登记变更目的 |
| app/crates/nookrel-web/tests/t079_recalc_seq_recovery_deps.rs | ?? | 50292 | C7B6C7148CD4849F9F030C15E83C626868D6D1787D07C315E8FAEFBE45D5A3F9 | — | 未登记变更目的 |
| app/crates/nookrel-web/tests/t080_doc_table_refs.rs | ?? | 35346 | BCEF6911983A32974B7F56C38EA9E1D25AB330F466B2B539873F878846B480A0 | — | 未登记变更目的 |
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
| app/docs/conditions/T004-外部条件与预算登记.md | M | 92589 | C40F44B484009FC21C66E6E3244CFE2BD6FBF7DEDCD1EB0BD53E70701C0A1EBE | — | 未登记变更目的 |
| app/docs/conditions/budget.json | 已提交且未修改 | 9989 | 032F401FA7B79C3504DA530EA639944B429277A5841C8C09E68F47D7128AC01E | T004 | 运行费用构成 19 项、容量预警配置与 6 项服务配额登记位置 |
| app/docs/conditions/build-machine.json | 已提交且未修改 | 27894 | E96B81AF07B49DF269C6D80457B37FBE5A14E98BB8E8169D063602E7D5BAA0BA | T004 | 构建机两次只读预检的 35 项事实、3 把主机公钥与指纹、预检记录与出站结果；由原始输出生成 |
| app/docs/conditions/ec05-precheck.txt | 已提交且未修改 | 465 | BA889A2AF569AA049557D577233DCCEBF48862A9438923B6FE9C5193334607A5 | — | 未登记变更目的 |
| app/docs/conditions/ec06-ec07-arm64-verify.txt | 已提交且未修改 | 527 | 30E0E030039CED9A2383D0F9CABEEE6E50E587FEF4BC0ED6A936A9AD761F5128 | — | 未登记变更目的 |
| app/docs/conditions/ec08-mailpit-precheck.txt | 已提交且未修改 | 750 | A7200ECDFAE1D6691DB5F42F9ADC25CD4C4408611849E5C3115638A00FB2B7F2 | — | 未登记变更目的 |
| app/docs/conditions/ec09-font-verify.txt | ?? | 471 | 207F049E452950E52007FD6C56D344666370A7E97969D49C7598C6D64B5E2D54 | — | 未登记变更目的 |
| app/docs/conditions/external-conditions.json | M | 58362 | 685A3A064A9FC6D627A91CCCBEACB47089486E98BCF8630F9B59EA5B815BE862 | T004 | 外部条件 25 项（计划任务行 12 类与公共注册表只读查询）与 25 条 PRD 条款依据；每项有首次使用点、无交互入口、限额、清理、缺失影响、授权、状态与解决时限 |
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
| app/web/e2e/t054-documents-core.spec.ts | ?? | 7715 | 692DCBC92F1AC09D30930D212FAA1243C1A692D5D6DBCAFAB046AE5E7A9F7395 | — | 未登记变更目的 |
| app/web/e2e/t055-editor-controls.spec.ts | ?? | 5564 | AAE4E9B9CE07170F19338E7A6618C8C8A34F5638680F228CBA02D928D7408B76 | — | 未登记变更目的 |
| app/web/e2e/t056-doc-org-links.spec.ts | ?? | 4601 | FDA2CB93C4329F9893111D5A01180D0C6D797A11FB369DA260EC21E6A09817F6 | — | 未登记变更目的 |
| app/web/e2e/t057-doc-exchange.spec.ts | ?? | 3403 | 99B9205546AF28C5C7E0C6B7BDC885AF05A717E8E3C3DB1410A31BBA21634BF2 | — | 未登记变更目的 |
| app/web/e2e/t058-doc-pdf.spec.ts | ?? | 3528 | 4D1DE8011CBAF4E224525320E959C261659C6F583F30BE0416A87E683A3A5B16 | — | 未登记变更目的 |
| app/web/e2e/t059-tables-core.spec.ts | ?? | 5164 | 9B5F45188AEEF2911D992F42730BD31A83FE1C443A400A681E3D21566FC5EF45 | — | 未登记变更目的 |
| app/web/e2e/t060-table-leases.spec.ts | ?? | 7255 | AEF0FE8E494F63C263713C99078CFA46D0A65FE7C211F7B0A8032D1FF1D96607 | — | 未登记变更目的 |
| app/web/e2e/t061-fields-numeric.spec.ts | ?? | 8314 | 8737C79AEBA18BA61C708DA46934C40F12BE9BF8BBC1533C10E6E86AEF39198E | — | 未登记变更目的 |
| app/web/e2e/t062-table-temporal-select.spec.ts | ?? | 10698 | CD55A5B0050B52CCDE4FA70F1EF00032FD51FB9FB216B19E8DDFCAE3A85DF0D5 | — | 未登记变更目的 |
| app/web/e2e/t063-table-refs-system.spec.ts | ?? | 8648 | 13F7157A29F0BCC0A031C4D82BA51EE1FA7319C02FC2F4AF655DF47F4D8B20AE | — | 未登记变更目的 |
| app/web/e2e/t064-table-constraints-sensitive.spec.ts | ?? | 10533 | E77ECCFA527D99F8899C2228598B7242D8887074801EC3E6069449906980BE92 | — | 未登记变更目的 |
| app/web/e2e/t065-virtual-grid.spec.ts | ?? | 16750 | B6FB523897BE8FB47FF4F15A9604E363B7CCBA525C7846B0F3157FA8210B4A44 | — | 未登记变更目的 |
| app/web/e2e/t066-grid-clipboard-undo.spec.ts | ?? | 22510 | 04CA1ACE546D7F055721E15FC0ACBC100E49EAE6586CCE371D210534C7BD46B1 | — | 未登记变更目的 |
| app/web/e2e/t067-grid-ops-format-summary.spec.ts | ?? | 33411 | CFF440CF23150C14DF122674CD84B724D81ED3994D6362D360112CAEAD4538D2 | — | 未登记变更目的 |
| app/web/e2e/t068-record-detail-links.spec.ts | ?? | 14056 | 62DD66343C2623B64E4C803D1442CF05A27BB7B81636067DD0CC42307243794F | — | 未登记变更目的 |
| app/web/e2e/t069-filter-sort-group-paste.spec.ts | ?? | 23892 | FF621E2461F26C1878119AF14171C2759367FB32476F68AA6CD776EFCD6233C6 | — | 未登记变更目的 |
| app/web/e2e/t070-batch-update-jobs.spec.ts | ?? | 22251 | E6AD0E4EF81A41AB3AFF70BA598E62E768E1CD7D2FDBBD3C6C7EC798C429283C | — | 未登记变更目的 |
| app/web/e2e/t071-saved-views.spec.ts | ?? | 26772 | 1F09AB5C4D376456AB710167558B00BE5246B259688FD5AF2C69F713130050E7 | — | 未登记变更目的 |
| app/web/e2e/t072-kanban-view.spec.ts | ?? | 21450 | E713FD5D4A644D112920C80F71588F1EAA9AEBA730C4E3BF7D5CB0DB03D82D4F | — | 未登记变更目的 |
| app/web/e2e/t073-calendar-view.spec.ts | ?? | 24507 | 24C6D887FFA9656E7C461BF58A6FE3887F063CFED0AE83B9B3C18CD40ADF215C | — | 未登记变更目的 |
| app/web/e2e/t074-gallery-form-views.spec.ts | ?? | 27031 | 4D69E16628348494B29406A694DA55D942C28C19B1E5A99669A42523ADF71627 | — | 未登记变更目的 |
| app/web/e2e/t075-cross-table-relations.spec.ts | ?? | 20029 | A205074D3776F5B7CBD4F72EADE078F851C7F87368342C3B4E5EF767C815015E | — | 未登记变更目的 |
| app/web/e2e/t076-lookup-rollup.spec.ts | ?? | 23338 | 8D13CBD059F1CB7C4D915EDBEBC75721430CEA0B98B33D6AFA350C307BC73982 | — | 未登记变更目的 |
| app/web/e2e/t077-formula-editor.spec.ts | ?? | 13241 | 9EF7C53C8E3609A8AFECA49E648C0C1CCEE945B64470C1C529E02F59577C8AB1 | — | 未登记变更目的 |
| app/web/e2e/t078-formula-eval-ui.spec.ts | ?? | 26426 | E768D22B77451E70EEBE777A7D3A893427559B098882C725EFE444F352A111CB | — | 未登记变更目的 |
| app/web/e2e/t079-recalc-recovery-deps.spec.ts | ?? | 31588 | FE12C0AD17ACAD57905E369D7E36C6CF6C31B8F4D51695022FB36732555D4D54 | — | 未登记变更目的 |
| app/web/e2e/t080-doc-table-refs.spec.ts | ?? | 20294 | 165E2D7212371992C3C5388DBE05E2EAB0BF7B60EE7F669BDB79583BE17D5503 | — | 未登记变更目的 |
| app/web/index.html | 已提交且未修改 | 295 | 84FB9C7ADA293A9804B5DA4791A6241C26E8EB405A99C2B39F69233E39307CA4 | — | 未登记变更目的 |
| app/web/package-lock.json | M | 54085 | 756D6AF6F5E069441230B9657727781EE01293C1FD6D6E9C2E94925282520F07 | — | 未登记变更目的 |
| app/web/package.json | M | 969 | A73697239C76AFB0C7A7596BD49087DAF5EAA33B152E591441ACE7A8C346E2B3 | — | 未登记变更目的 |
| app/web/playwright.config.ts | 已提交且未修改 | 562 | 327C597AADE5E4AA9D3495FE07A3F7DD029D555E7AA2BBDAAB830EED0E87B0F6 | — | 未登记变更目的 |
| app/web/src/App.svelte | M | 6755 | 92C28604DADC6DE310E873548E98B19802115C2C15B7D9247BAF924F415C7244 | — | 未登记变更目的 |
| app/web/src/activity/ActivityView.svelte | 已提交且未修改 | 8363 | CC36EBE92BB2A48101620CC9EB4323F322CAFCE44B66927A142D351AAE458D56 | — | 未登记变更目的 |
| app/web/src/api/client.ts | 已提交且未修改 | 2546 | 32297D35A95CDC22B03193220B3E7F6E40C3242E015FCC9431704C07F890B071 | — | 未登记变更目的 |
| app/web/src/auth/AccountSecurityPanel.svelte | 已提交且未修改 | 12744 | 389A72F24C49E535659E66C81B57F73A8085B0C5FAD58D048C8DCD2E07C377CB | — | 未登记变更目的 |
| app/web/src/auth/AuthFlow.svelte | 已提交且未修改 | 15557 | C6456CE35D25B8DF7CC50749E970ECE068FB6827143E2E2BEE62B6CBC5301A4E | — | 未登记变更目的 |
| app/web/src/contracts/types.ts | 已提交且未修改 | 724 | 8B6BED230E5D9895A9D6DFDBD68C6CF369D1B903D1F6D6D69636967CF6910104 | — | 未登记变更目的 |
| app/web/src/docs/DocTableRefsPanel.svelte | ?? | 27457 | 117202B2FBD054EBEBD9107DAB72EBF7A0A2039D4CFA948B585A2A66C3330C59 | — | 未登记变更目的 |
| app/web/src/docs/DocsWorkspace.svelte | ?? | 42201 | 9988A490D9274BC7A92E563088AA72A63D28AA3CD8CA0D92584F52E909552C39 | — | 未登记变更目的 |
| app/web/src/docs/ProseMirrorEditor.svelte | ?? | 31863 | 419021DC11C58648034B8BE4168637D9659D8CF6B0241DE7EFB2A99E42E2FBD6 | — | 未登记变更目的 |
| app/web/src/drafts/DraftTestPage.svelte | 已提交且未修改 | 3933 | E0B6122AD16B080E3095719397780211BBAD837D481C733ED9D656F1439DECC0 | — | 未登记变更目的 |
| app/web/src/drafts/draftStore.test.ts | 已提交且未修改 | 3918 | 7DD864C0DB0505D20169018E557DAFF42CF6095584ADF10386BEB281A0C87739 | — | 未登记变更目的 |
| app/web/src/drafts/draftStore.ts | 已提交且未修改 | 4431 | 42BCE8C0E2C1454AA373BE701105FA0D6DCF42B6CFAE8ED84FFA66A3195B461C | — | 未登记变更目的 |
| app/web/src/files/FileCenterView.svelte | 已提交且未修改 | 17400 | 5007EC277AB4D5C9EB89984A5C29E23A62772B505F33C0EE910181512806E79C | — | 未登记变更目的 |
| app/web/src/i18n/feature.ts | ?? | 1159 | 1E69D5BEA69A1954530F90A49D9AE3E819A0C3968AC59D10EF42C7C128B8DF8C | — | 未登记变更目的 |
| app/web/src/i18n/index.test.ts | 已提交且未修改 | 2337 | FE19FA9C3AF35D8786753C489A34CA3E995B8BA4B26EC5EDCF8DDE360ABEADE6 | — | 未登记变更目的 |
| app/web/src/i18n/index.ts | 已提交且未修改 | 4028 | ABD5288E9184EEA5B818C2114984636A6998EFB3D2BAE42D8311300DB0BA9509 | — | 未登记变更目的 |
| app/web/src/i18n/locales/en.json | 已提交且未修改 | 22668 | A04C1F23B38E25F97891E26B28BF2191C02ADE98BE04BCB61D03F040B0042961 | — | 未登记变更目的 |
| app/web/src/i18n/locales/zh-CN.json | 已提交且未修改 | 22290 | DB3EC129466C6D21D4F6A2735D30C64B8BA1E075C57EFC5BD51D6967574C8C37 | — | 未登记变更目的 |
| app/web/src/i18n/modules/docs-en.json | ?? | 6666 | 3498717D3C576CC958A904E450090215D6B639559CDFA248970EE56E9FD14E21 | — | 未登记变更目的 |
| app/web/src/i18n/modules/docs-zh-CN.json | ?? | 6723 | D368DEFF23D060DC374CD49EA1934B9E1E7EE6AF8E015A97996F4B1E678154F8 | — | 未登记变更目的 |
| app/web/src/i18n/modules/tables-en.json | ?? | 38444 | 1D2FAF67FEF54FBA72E0B9C269732671B1F337870E781800DA3EA3EE45486BB1 | — | 未登记变更目的 |
| app/web/src/i18n/modules/tables-zh-CN.json | ?? | 38807 | 0F0BB1206C8B1FFE376A18D67285EE62AF6B65FCEE83648B0927E9F161D64B92 | — | 未登记变更目的 |
| app/web/src/main.ts | 已提交且未修改 | 235 | A2C2B41A97441673F8BA77B96AF0D4C9DBB8A3FA60E7B8C75EC586EBD8C8AF0E | — | 未登记变更目的 |
| app/web/src/mine/MineView.svelte | 已提交且未修改 | 11071 | E8821F113EE479B5F22E60593B8D6EE4DDC567920EBBEDE7334D2A308B7CF861 | — | 未登记变更目的 |
| app/web/src/progress/ProgressView.svelte | 已提交且未修改 | 12484 | D3E1DD8663BFBB21BA999F30ECED191C8A03A4B0CC0900E628BFF3DCC16CF747 | — | 未登记变更目的 |
| app/web/src/projects/ProjectHome.svelte | M | 22569 | 153295561470D164EEA2E3E9C4F5DA9F150C4CCED4E13E59A2CC2E6864CE302D | — | 未登记变更目的 |
| app/web/src/projects/ProjectsView.svelte | 已提交且未修改 | 18291 | 6F805BADFBAC422D8D7878B4F85B6B1699097527442F55F4742CDAA4B70BFB15 | — | 未登记变更目的 |
| app/web/src/settings/SettingsPage.svelte | 已提交且未修改 | 18261 | 933E4514B039DD8A4E0DB74552B7582FCB274C84FEDB5F64077A365055413E56 | — | 未登记变更目的 |
| app/web/src/shell/AppShell.svelte | M | 29886 | E79E0F90B634CF4E9D07D0E725F4380080CE149BB0AD9EC952A354456199546B | — | 未登记变更目的 |
| app/web/src/styles/tokens.css | M | 5644 | DFC2A0014F7C0D2E010314EDABF8258BA166B65731E40AE83A5056BA2709A642 | — | 未登记变更目的 |
| app/web/src/tables/BatchUpdateModal.svelte | ?? | 26278 | 7708274F26F3D92410A43FE47E9ADCD7D5DC46A009F192ACA006CD28FEA2DEB4 | — | 未登记变更目的 |
| app/web/src/tables/CalendarView.svelte | ?? | 32285 | 52EC77928495BFDD4BCE9BC704315873C5CBBE4F076379637158F86D746ED2F8 | — | 未登记变更目的 |
| app/web/src/tables/FilterSortGroupBar.svelte | ?? | 36272 | BA4EE5843CFB86C628B6EEEA60E95E54D741CE2268E60FCCB3A1C30F115F348A | — | 未登记变更目的 |
| app/web/src/tables/FormView.svelte | ?? | 14204 | D5FE2F4576236FE424A6E3A8991BE69AEC42859838F883F5F07477304C2C0AA7 | — | 未登记变更目的 |
| app/web/src/tables/FormulaEditorModal.svelte | ?? | 35451 | F1255A30DB122652FC0B0DEB22AB8889637D88360D035C711A2C792B5226D3DA | — | 未登记变更目的 |
| app/web/src/tables/GalleryView.svelte | ?? | 9479 | AFE23926C58FC42B83F20D176C1498E41378C05DCBC85398947AEA4142663055 | — | 未登记变更目的 |
| app/web/src/tables/KanbanView.svelte | ?? | 15612 | 8A79B45FBBD498D4EA19A4BF42A7071F47DAD718FE164040AA6C4C4E2C35B8DE | — | 未登记变更目的 |
| app/web/src/tables/RecordDetailDrawer.svelte | ?? | 49909 | D4D6C5681721AA10EABA4106AE4ED9AC7082069F4428AD6D38B60DBADA06A25A | — | 未登记变更目的 |
| app/web/src/tables/SavedViewsBar.svelte | ?? | 13687 | D1CF75EC12A20748623936455EB4EBCA029449BA82AEC3CA773AE4C99DBF3CC7 | — | 未登记变更目的 |
| app/web/src/tables/TablesWorkspace.svelte | ?? | 204195 | BD202D2AC00193E55308E16F5D66EE058ABCE852BBAADE07A55780FD57D279EA | — | 未登记变更目的 |
| app/web/src/tables/VirtualTableGrid.svelte | ?? | 151284 | 3A9DFA55B4FFC100AE7AC8BFB49590DFE34A57C7FA8FE26C8BF9201DDC131720 | — | 未登记变更目的 |
| app/web/src/tables/derivedFormat.test.ts | ?? | 5910 | 6B4838BC9FA4D508F3A150659E1895A17EE0508020886DBC31D3822F589AD4B6 | — | 未登记变更目的 |
| app/web/src/tables/derivedFormat.ts | ?? | 5841 | 42A7E073154B1A84D66F0E3143D5B19A14788A9A60EBFCC435D65D042C6BB3C0 | — | 未登记变更目的 |
| app/web/src/tables/pageCache.test.ts | ?? | 2581 | CEECF6BCC362A8A8660248E5FB06BE034F8D5FC43E677C4BAFE50E77C342FC01 | — | 未登记变更目的 |
| app/web/src/tables/pageCache.ts | ?? | 1148 | 17AB2AD61AB5DCB9ABD3CFE6A0A993513B5ADD3D3C9A70C6C7EFB5C545061532 | — | 未登记变更目的 |
| app/web/src/tables/types.ts | ?? | 12234 | 5C69BCD0B3F7470F601B2E6D9A9BDE9923340DEBAC099E4FCD236AE3133B498B | — | 未登记变更目的 |
| app/web/src/tasks/TasksWorkspace.svelte | M | 64875 | 3FE92FDF1FB983F888A3D569F110C73A007654604E32FD2F97BB1A1B641B8041 | — | 未登记变更目的 |
| app/web/src/ui/CommentThread.svelte | 已提交且未修改 | 9844 | 06B7B0B29C87880A95A2CCFC33A397960B1FD18C87A1B9D3415B9D64FA6B39EE | — | 未登记变更目的 |
| app/web/src/ui/ViewStateBanner.svelte | 已提交且未修改 | 1744 | CDCF70EBD2645E5D545B03156F78DE55E40E8C0892911810A84507749A919AD7 | — | 未登记变更目的 |
| app/web/src/ui/eventStream.ts | 已提交且未修改 | 3113 | AFD042136CE927BC416BAB6DEA8F2F76630AACDEB7885BAB163082A43DEC78D2 | — | 未登记变更目的 |
| app/web/src/ui/requestGuard.test.ts | 已提交且未修改 | 3026 | CA2EA850F2638D84B63586EE85B57ABD710B54AB03FE0D4470B753026C06A163 | — | 未登记变更目的 |
| app/web/src/ui/requestGuard.ts | 已提交且未修改 | 3460 | BFBC0C2D07F7BF007B04724CDA891460C2B6B044FD0B75655913FFD2203544A5 | — | 未登记变更目的 |
| app/web/src/vite-env.d.ts | 已提交且未修改 | 38 | 65996936FBB042915F7B74A200FCDDE7E410F32A669B1AB9597CFAA4B0FADDB5 | — | 未登记变更目的 |
| app/web/svelte.config.js | 已提交且未修改 | 116 | 27B75E5640BB04CBBBDD131C7D7D0B27189D69080430F35D0EE9DAAD9CE99930 | — | 未登记变更目的 |
| app/web/tsconfig.json | 已提交且未修改 | 885 | C1E1388515163ECBD3FC021110A4AA0D38B4FF66AAEE45350C26D930A7862420 | — | 未登记变更目的 |
| app/web/vite.config.ts | M | 556 | 8AEF5798A9AB686FDA4AF8B69354CC58123462DE0263CA700C4EA1E2E591DFB8 | — | 未登记变更目的 |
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
| tools/nk-remote-e2e.mjs | 已提交且未修改 | 9469 | 2332E61C150A273136538B4866B975AAA02173122A503484BEC28EA46FC61C89 | — | 未登记变更目的 |
| tools/nk-remote-rust-test.mjs | 已提交且未修改 | 3297 | E289876E9EBBDA27E73DB7EAAFF57634E243486E1FE7781F5731059E5C7B16DF | — | 未登记变更目的 |
| tools/nk-secret-scan.mjs | 已提交且未修改 | 3268 | CC8B26331090535434918833674001A37FFDF3A5EC7AAF5E9020A3347A66FE75 | — | 未登记变更目的 |
| tools/nk-trace.mjs | 已提交且未修改 | 25941 | 8A0624BA6034EA5D3BCD82E883F14805D3F2A53C55B668AAAE0E57E49569BB3D | T002 | 需求追踪表核对与生成：PRD 切块、追踪行解析、零孤项零冲突核对、指定核对、语言登记、render 与 verify |
| tools/nk-workspace-check.mjs | 已提交且未修改 | 4445 | 9DD90886464E85FCDF8C9340CA7F8D10CFDD712A5B9A752D8369E74A81776975 | — | 未登记变更目的 |
| tools/test/arch-fetch-negatives.mjs | 已提交且未修改 | 6100 | 2E86CCDDA6C8A7C7F5AF3CDD19F612777F0A35B7A136AC8853A94A7D5EBAA03D | T003 | 抓取工具反例：查询失败不写快照并非零退出、compare 报出四类差异（需联网，只读公开元数据） |
| tools/test/arch-negatives.mjs | 已提交且未修改 | 16932 | 387DF37AD4059FBDC5AA8C51F6D875A9821530E3B2C4FB39F31E83ABEAE78F8E | T003 | 架构核对反例 48 类，在隔离副本上运行 |
| tools/test/conditions-negatives.mjs | 已提交且未修改 | 23185 | 295323DA84D3DC532B4C2B279097A7CEB51005748D8D0FC32A1F7EAFAF82D0C9 | T004 | 外部条件登记反例 63 类，在隔离副本上运行 |
| tools/test/gate-child.mjs | 已提交且未修改 | 658 | 18D64AAE79B682F53A18DE374148FF2B128B2C0AD2043575369E86F4F218D5AF | T001 | 并发闸门子进程 |
| tools/test/gate-negatives.mjs | M | 5574 | 1B84C5F65575429EA16770BDB5C9DC30FF56B6C4CBE41448031FD62B11A82FCF | — | 未登记变更目的 |
| tools/test/handoff.test.mjs | 已提交且未修改 | 9745 | 6C98222CAD82C763FDD466769D268FCC57C2868CC74232B39787C372C2EF0E05 | T003 | 交接工具协议测试 2 项，协议测试合计 12 项；在此补记 |
| tools/test/protocol.test.mjs | 已提交且未修改 | 23913 | 5631A95D2EF6A87209A3B355A7079BC7DD0267A731F57D2AAAFAC12D04363DD0 | T001 | T001 执行协议测试 10 项 |
| tools/test/t005-negatives.mjs | 已提交且未修改 | 6419 | FB85219588F5E767DF5849E656CB856BFFCCAEC64BA0A538B6E2DE70CF7C91E3 | — | 未登记变更目的 |
| tools/test/takeover-repro.mjs | 已提交且未修改 | 3280 | 66BCDE63DE6EB9F1168346CABFA904F6FED52F96E34F94EE7EABDC859CEC4C6D | T001 | 并发接管复现脚本 |
| tools/test/trace-negatives.mjs | 已提交且未修改 | 12072 | 906E20096ADE6879B5DE80712D6BCC93D7A4E1D258B2ADB7F92E06EDB9A7A320 | T002 | 追踪表核对器反例：隔离副本上 26 例偏差均被识别，恢复后通过 |
| tools/trace/i18n-surfaces.txt | 已提交且未修改 | 8838 | 6A2870D0598EA86716A8739B889F2F5B7CB65EAC7723C87FB31C83F9B4BBF3AA | T002 | PRD 2.3 语言与区域登记：表面 21、选择顺序 13、数据不变量 10 |
| tools/trace/requirements.txt | 已提交且未修改 | 142054 | 89479C280245ED691D2970A7CD17437C76D41B0EE8FC62E63DA5DD4FCE705D72 | T002 | 追踪表源：822 条追踪行，覆盖 346 个承载要求的 PRD 条款块 |

记录文件分别校验（内容随执行变化，不进入工作区摘要）：

- **执行锁**：持有中：NK-H-AGY-20261214-S03-02，任务 T080 尝试 1，心跳 2026-12-14T16:33:22.701Z
- **台账**：Nookrel-Progress.md：CFF7489228750862BC9433D8EA389A7237E82192987DD7AA01E9C492FB8C8819，记录 488 条，末条 REC-T080-0488
- **追踪表**：Nookrel-Traceability.md：254123 字节，SHA-256 4432F5C3104E14F0E57B523F850C60A3D2C7AA0EABCE3800DE5C282B3A4DDC9B；verify 退出 0
- **证据目录**：evidence/baseline-2026-12-13/：559 个文件，索引摘要 3896D266089CB93BAD807CECB99BC72C83F632AB176F7EAF33A7C1228B61233F

现有架构决策、接口契约、迁移与兼容限制：

- 块与字段稳定标识体系（V030–V036）：文档块使用稳定 blk_*（doc_documents/doc_blocks/doc_versions/doc_leases/doc_folders/doc_links/doc_block_comments），结构化表使用 tbl_*、fld_*、rec_*、view_*、rel_*、dref_*、fdep_*；字段改名与视图/公式/关联/快照引用全部按稳定 ID 绑定（规范公式以 {fld_xxx} 持久化，动态渲染显示名称）。
- 数据库迁移连续升至 V036：V030（doc_documents/doc_blocks/doc_versions/doc_leases）、V031（doc_folders/doc_links/doc_block_comments/task_rich_docs）、V032（tbl_tables/tbl_fields/tbl_records/tbl_leases）、V033（tbl_typed_indexes/tbl_field_dependencies/tbl_auto_counters）、V034（tbl_grid_layouts）、V035（tbl_record_history/tbl_record_comments/tbl_record_attachments/tbl_record_task_links/tbl_views/tbl_view_user_prefs/tbl_batch_jobs/tbl_batch_job_items）、V036（tbl_relations/tbl_relation_links/tbl_formula_defs/tbl_formula_deps/tbl_recalc_seq/tbl_computed_cache/doc_table_refs）。
- 依赖图与增量重算架构（T064/T075–T079）：统一依赖图覆盖 V033 tbl_field_dependencies（公式、全部 8 类视图子配置 view_filter/view_sort/view_group/view_column/kanban/calendar/gallery/form、跨表 relation/lookup/rollup）与 V036 tbl_formula_deps；保存公式执行同表与跨表环路检测并返回完整路径（422 拒存）；增量拓扑重算由项目级单调递增 recalc_seq 守卫，倒序旧 seq 拒写（RejectedStaleSeq），失败保留 last_valid_value 与 last_valid_at_ms 并标记 error，修复后自动恢复 fresh；删列前预览列出完整依赖，支持替换字段原子重写公式 AST/视图/跨表查找汇总或取消零写入。
- 金额与计算精度及空值语义（T061/T069/T076/T078）：十进制与货币全部使用无浮点漂移的 128 位定点十进制（FixedDecimal / Decimal128，0.10+0.20=0.30 USD）；跨币种无汇率严禁混合相加并返回 currency.mixed_without_fx；公式严格区分 Null、0、空字符串 ""、Error 与 Redacted，IFERROR 永不掩盖敏感列 Redacted。
- 五通道敏感列与撤权零泄露（T064/T067/T069/T070/T076/T078–T080）：敏感列按 View/Edit/Export/Outbound/Model/Agent 独立裁决，隐藏列不等于后端权限；筛选/排序/分组/查找/汇总/公式/缓存 last_valid_value 及文档实时与快照引用均实时复检成员身份与敏感策略；撤权或无敏感导出权时 Markdown/DOCX/PDF 三种导出均在导出前与发布前返回 403 EXPORT_REF_UNAUTHORIZED 阻断。
- 内存与首屏预算约束（T058/T065）：文档纯 Rust 有界排版与 PDF 导出内嵌 EC-09 Unifont 子集，取消与撤权实时中断；结构化表采用纯自研二维行+列虚拟网格（VirtualTableGrid.svelte + 10 页 LRU pageCache.ts），42×520 样本下 rendered-rows <= 30、rendered-cells <= 400、cached-pages <= 10，零工作簿分包；非登录页文案拆入懒加载 docs-{zh-CN,en}.json 与 tables-{zh-CN,en}.json，登录首屏 index Brotli 维持在 24,373 B（<= 30,720 B）。

## 验证

| 测试入口 | 命令 | 预期 |
| --- | --- | --- |
| 远程 Rust 全量格式/Clippy/单元测试与 79 套件集成测试（T001–T080） | `node tools/nk-remote-rust-test.mjs --out-dir .nk-work/T080/evidence --tag t080-c01 --fmt` | fmt=OK、clippy=OK（0 警告），21 项适配器单测与 79 个集成测试套件（含 t054–t080）全部 EXIT 0 |
| 远程 Web 校验/Vitest/生产构建与 Playwright 双语全栈 E2E（T054–T080） | `node tools/nk-remote-e2e.mjs --out-dir .nk-work/T080/evidence --tag t080-c02 --pull-dist --with-backend --spec e2e/t080-doc-table-refs.spec.ts` | svelte-check 0 错误、Vitest 18/18、vite build 与预压缩清单成功（index Brotli 24,373 B <= 30 KiB）、Playwright 与 axe-core 0 违规 |
| 本地全量门禁与追踪/台账/双语核验 | `node tools/nk-ci.mjs --task T080 --out .nk-work/T080/evidence/t080-c03-ci.json` | 17/17 门禁全绿（0 失败 0 警告 0 跳过） |

- **环境版本**：Node v24.12.0，win32 x64
- 本地工作机：Windows (Node v22+)，负责治理工具（nk-lock/nk-ledger/nk-trace/nk-ci/nk-handoff）与本地编辑。
- 远程构建与实测机：debian@51.161.87.152（Debian 13 x86_64，Rust 1.92+/cargo/clippy/rustfmt、Node/Playwright Chromium、EC-09 GNU Unifont 字体已就绪），仅存私钥路径引用不记秘密内容。

数据集：

- PRD §7.4 供应商/资产样例（T075–T076）：Suppliers <-> Assets 1:N 双向关联，$30.00 USD 资产新增与原子转移、两侧汇总精确核对、软删保留 stale 链接并按稳定 ID 恢复无重复。
- T065 42 列 × 520 行二维虚拟网格压测样本：验证滚动 400 行选区稳定、rendered-rows <= 30、rendered-cells <= 400、LRU 缓存 <= 10 页、中文 IME 保护、全屏原位返回与零工作簿分包。
- T069 20 条人工基准记录集：覆盖嵌套 AND/OR 条件组、in/not_in、空值、相对日期、$me、多级排序跨页无重漏、二级分组与多币种独立汇总。
- T078 全部 8 类函数目录示例全量对照集：100% 覆盖 GET /formulas/catalog 每个示例及常规/异常对照（0/""/Null/Error/Redacted、0.10+0.20=USD 0.30、跨币种报错、CJK 文本、月末日期钳位、IFERROR 敏感防泄露）。
- T058 中文分页与 PDF 排版样本（EC-09 Unifont 子集）：验证分页预览与 PDF 页数一致、中文字形子集嵌入（ToUnicode CMap 可解码）、页眉页脚/表格/引用渲染与撤权中断。
- T054 文档版本恢复与 T075 记录删除恢复样本：验证文档多版本差异、回放与恢复（保留稳定 blk_*）以及结构化记录软删标记 stale 后恢复无缝重连。
- T080 文档记录与视图实时/快照引用样本：Assets 表（含敏感列）与 Core Assets 视图在 Ops Report 文档中嵌入 live/snapshot 引用，验证改源更新与冻结过期提示、刷新快照、敏感列裁剪及撤权阻断 MD/DOCX/PDF 导出。

预期与实测：

- T054–T058（文档核心、块能力、组织/双向链接/评论锚点、Markdown/DOCX 双向转换与原件归档、纯 Rust 有界分页与 EC-09 Unifont PDF 导出）：全部独立通过并留证。
- T059–T064（结构化表核心、编辑租约与批量操作、精确数字/货币/日期/选择/引用/系统列、唯一键与类型转换、依赖登记及 5 通道敏感列）：全部独立通过并留证。
- T065–T074（二维虚拟网格、剪贴板 4 类预检粘贴/填充/撤销重做、网格布局/排序/条件格式/分组汇总、记录详情与任务双向联动、筛选排序嵌套分组、冻结快照批量更新与防公式注入错误 CSV、个人/共享保存视图、看板/日历/画廊/项目内表单五视图同记录标识互通）：全部独立通过并留证。
- T075–T080（同项目单双向关联 1:1/1:N/M:N、lookup/rollup、公式受限 AST 与环路路径检测、8 类函数实算与目录示例全验、增量拓扑重算/单调 recalc_seq/失败保留上次有效值与时间/全依赖删列替换取消、文档记录与视图实时/快照引用与撤权导出全拦截）：全部独立通过并留证。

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
总索引摘要 3896D266089CB93BAD807CECB99BC72C83F632AB176F7EAF33A7C1228B61233F（559 个文件，5630195 字节）。

- **锁归档（governance，另计）**：9 个文件，摘要 21FF9F21AC2BBCC1DFA29A3F85D4CF9A22A4B6C8D6CBEE61A684623CEF1FD5E7
- **最新失败**：无

必须重跑的回归范围：

- 进入会话 04（T081–T097）修改存储、导出、文档引用或前端懒加载分包时，须回归验证登录首屏 Brotli <= 30,720 B、普通表零工作簿分包隔离（T065/T082）及文档引用导出前鉴权（T080/T093）。

- **双语与部署覆盖**：双语覆盖：简体中文（zh-CN）与英语（en）全页面/全组件实测与实时切换（保留未保存输入与公式草稿），nk-i18n-check --src --dist 0 问题，全部 T054–T080 Playwright 用例在双语下 axe-core 0 违规；部署覆盖：远程 Debian 13 原生后端 + 嵌入式预压缩静态资源实测，单进程单端口边界未破坏。

## 外部状态

| 项目 | 状态 |
| --- | --- |
| 服务与进程 | 所有测试临时服务已随 Playwright / cargo test 退出清理；无常驻业务进程，无生产发布。 |
| 作业和租约标识 | 会话 03 执行锁 NK-H-AGY-20261214-S03-01（executor antigravity-s03）将于交接核验完成后停止心跳并正式释放；无未释放文档/数据表业务编辑租约。 |
| 已创建资源 | 无残留外部持久化资源；全部测试使用隔离临时目录与内存/临时 SQLite。 |
| 已提交副作用 | 已更新本地工作区代码（V030–V036、docs/tables 后端与前端、embedded 预压缩 dist）、台账（T001–T080）、追踪表与 evidence/baseline-2026-12-13/T054..T080 证据目录；未执行 git push 或生产部署。 |
| 幂等标识 | 表单提交幂等键（T074）、批量更新冻结作业标识（T070）、单调 recalc_seq（T079）与台账追加记录均具幂等与单调保护。 |
| 清理范围 | 已清理 .nk-work/drafts 临时草稿目录；.nk-work 各任务工作件与远程构建机 /work 缓存均隔离于受控产物之外。 |
| 暂停或恢复方式 | 会话 03 在 T080 通过后按边界正常收尾并释放锁；会话 04 启动时重新申请执行锁并从 T081 继续。 |
| 凭据引用（只记引用，不记秘密） | 远程构建机 SSH 私钥引用为环境变量 NOOKREL_SSH_KEY 指向的本地密钥文件路径（未记录私钥内容或口令）。 |
| 非适用字段及原因 | 无冻结候选（T160 未到达）；无外部 AI/SMTP/云端模型调用（会话 03 不涉及）。 |

## 待办与风险

待办：

- 会话 03 -> 会话 04 接续移交项（按 Nookrel-Session-Plan.md 第 2.3 节）：已向会话 04 完整提供文档分页与 PDF 排版接口（T058）、结构化字段/公式/依赖图与实时/快照引用样本（T059–T080）、存储/权限/版本与编辑租约基准；待会话 04 在 T081 建立独立 Excel 参考预期、T082 验证工作簿懒加载隔离、T093 接入文档及任务工作簿范围引用、T096 验证文件往返、T097 验证关页后台重算与导出。
- 后续到期联调保留在追踪表：T098–T102 导入导出与副本权限联动、T103–T104 FTS5 全文搜索、T105 项目主页整合、T110+ 内置 AI 与外部 Agent、T145 自动化规则字段依赖。

风险：

- T081 强制要求已授权的独立 Excel 参考环境生成预期值；会话 04 启动前须核实该外部条件（EC）是否就绪，若缺失须按实施计划于 T081 阻塞，禁止用被测引擎自造期望或跳过进入 T082。
- 登录首屏 index Brotli 当前为 24,373 B（预算 30,720 B，余量 6,347 B）；会话 04 引入工作簿 UI 与 WASM 计算核心时必须严格保持独立懒加载分包，严禁污染登录页与普通结构化表首屏。

下一项所需权限和环境：保持远程 Debian 13 构建机（51.161.87.152）SSH 可达、Rust/Playwright/WASM 构建工具链就绪，并准备 T081 所需的独立 Excel 参考环境。


## 恢复核验

- Nookrel-PRD.md（SHA-256 12F21B9862AB9BB51E3B0C0FC993E642F5C7BC4FB441ACB967C62D30D9663A66）
- Nookrel-Implementation-Plan.md（SHA-256 F3EA38C49BB6D53EEDA9E975DE4087E75FCBF19DCC7D6A3CF83E9398B2C63D78）
- Nookrel-Session-Plan.md
- Nookrel-Handoff.md
- Nookrel-Ledger.jsonl
- Nookrel-Traceability.md
- evidence/baseline-2026-12-13/T054..T080

恢复当前检查项的步骤：

- 运行 node tools/nk-handoff.mjs verify、node tools/nk-ledger.mjs verify、node tools/nk-trace.mjs verify 复核基线、台账、追踪表与交接完全一致。
- 确认 T001–T080 连续有效通过且会话 03 执行锁已释放后，申请会话 04 唯一执行锁并启动心跳。
- 核查 T081 外部参考环境条件，仅从唯一合法入口 T081 开始串行执行。

连续业务样例：T054–T080 全部自动化 Rust 集成测试（app/crates/nookrel-web/tests/t054..t080）与 Playwright 双语全栈 E2E 用例（app/web/e2e/t054..t080）及证据目录（evidence/baseline-2026-12-13/T054..T080）已固化并可独立重放；涵盖块与字段稳定标识、依赖图与 recalc_seq 恢复、PRD §7.4 $30 USD 转移、20 条筛选分组基准、100% 公式目录实算、EC-09 中文分页 PDF、版本恢复、42×520 有界 DOM/LRU 内存与文档实时/快照引用撤权拦截。

机器核对字段（verify 按此比对）：

```json
{
  "generated_at_utc": "2026-12-14T16:33:22.769Z",
  "reason": "会话 03（T054–T080）全面审查修复（4 项 P0 + 12 项 P1 安全与完整性加固）与全量回归通过，完成终版交接并放行 T081",
  "snapshot": "evidence/baseline-2026-12-13/handoff/handoff-20261214T163322Z-046.md",
  "session": "03",
  "task": "T080",
  "attempt": 1,
  "status": "通过",
  "contiguous_passed_through": "T080",
  "first_unpassed": "T081",
  "ledger_last_record_id": "REC-T080-0488",
  "ledger_sha256": "CFF7489228750862BC9433D8EA389A7237E82192987DD7AA01E9C492FB8C8819",
  "traceability_sha256": "4432F5C3104E14F0E57B523F850C60A3D2C7AA0EABCE3800DE5C282B3A4DDC9B",
  "trace_verify": true,
  "evidence_digest": "3896D266089CB93BAD807CECB99BC72C83F632AB176F7EAF33A7C1228B61233F",
  "evidence_files": 559,
  "workspace_digest": "AFFD40739B4B9CA46C768B1A3C82EC25B86983643FD0CF5563309F07F5C25A14",
  "workspace_file_count": 435,
  "git_head": "701b3d46f255c00d7d7de0e297e5e82e7f1f22d5",
  "dispatch": "接续下一段"
}
```

## 调度结果

| 项目 | 值 |
| --- | --- |
| 调度结果 | 接续下一段 |
| 判断依据 | 会话 03 范围内 T054–T080 共 27 项全部逐项独立实测、回归、留证并连续通过（累计连续有效通过 T001–T080 共 80 项），全量 79 个 Rust 集成测试套件与 21 项适配器单测、Vitest 18/18、Playwright 双语（zh-CN & en）全栈 E2E 与 axe-core 0 违规、登录首屏 Brotli 24,373 B <= 30 KiB 及 nk-ci 17/17 门禁全绿。按会话 03 边界止于 T080，未领取 T081，未发布生产。 |
| 下一次启动 | T081 |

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

