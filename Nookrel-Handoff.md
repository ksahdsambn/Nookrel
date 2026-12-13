# Nookrel 交接记录

生成于 2026-12-14T07:48:13+08:00（UTC 2026-12-13T23:48:13.192Z）。原因：会话 01（T001–T029）全量审查修复与回归通过，完成终版交接并放行下一段（T030）。本文件是当前唯一入口，历次副本保存在 evidence/baseline-2026-12-13/handoff/。

## 身份与版本

| 项目 | 值 |
| --- | --- |
| 会话号 / 尝试号 | 01 / 当前任务 T029 尝试 1 |
| 时间与时区 | 2026-12-14T07:48:13+08:00；UTC 2026-12-13T23:48:13.192Z |
| 执行者 | antigravity |
| 根路径 | D:/codex/Nookrel |
| 分支 / 提交 | main / 9c1f4158181811b2e32d938df1b4d361e6eb1e59 |
| 基线摘要（PRD） | 12F21B9862AB9BB51E3B0C0FC993E642F5C7BC4FB441ACB967C62D30D9663A66 |
| 基线摘要（实施计划） | F3EA38C49BB6D53EEDA9E975DE4087E75FCBF19DCC7D6A3CF83E9398B2C63D78 |
| 基线日期 / 证据目录 | 2026-12-13 / evidence/baseline-2026-12-13/ |
| 当前构建 | nookrel 0.1.0 (AMD64 2.7 MB / Docker 35.08 MB, ARM64 2.3 MB / Docker 35.54 MB; embedded precompressed web dist refreshed with Brotli/gzip, /__test/drafts gated off in production builds) |
| 冻结候选标识 | 无（冻结候选在 T160 建立，尚未到达） |

## 进度边界

| 项目 | 值 |
| --- | --- |
| 连续通过至 | T029（共 29 项） |
| 当前编号与状态 | T029：通过（尝试 1） |
| 首个未通过项 | T030 |
| 首个待做动作 | 开启会话 02（T030–T053），按 Nookrel-Session-Plan.md 第 2.1 节复核基线与台账、重新加锁后，从唯一恢复位置 T030（首次配置与正式双语登录/会话管理界面）领取并继续执行 |
| 允许的最后编号 | 未登记 |
| 应使用的提示词 | 同一执行权内继续用 Nookrel-Session-Plan.md 第 4 节“会话 01”提示词（上限 未登记）；中断或换执行者后用第 5 节通用续跑提示词 |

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

## 工作区

工作区摘要（排除锁、台账、追踪表、交接、证据、暂存与构建产物）：D0FBDC145FE258638C95D1CFB89D04432A47D50AD6000D22A91457ADE129E3D0，共 165 个文件。
Git 未提交变化 529 项（本次工作的文件均未提交）。

| 路径 | Git 状态 | 字节 | SHA-256 | 登记任务 | 变更目的 |
| --- | --- | --- | --- | --- | --- |
| .gitignore | ?? | 183 | DE67548E9ADBCEF60AAEB5B65084E66A4EB4250119BE2E13BFFD002A637612BC | — | 未登记变更目的 |
| Nookrel-Implementation-Plan.md | 已提交且未修改 | 79115 | F3EA38C49BB6D53EEDA9E975DE4087E75FCBF19DCC7D6A3CF83E9398B2C63D78 | — | 基线原件，未修改 |
| Nookrel-PRD.md | 已提交且未修改 | 76586 | 12F21B9862AB9BB51E3B0C0FC993E642F5C7BC4FB441ACB967C62D30D9663A66 | — | 基线原件，未修改 |
| Nookrel-Session-Plan.md | ?? | 32279 | 40A37AEC9A0D8B8728C125292E486CA9A122D00ED6B5049C2F262AE57B09EC1B | — | 基线原件，未修改 |
| app/Cargo.lock | ?? | 76671 | 72C9C7AB4A900B7307A98ACE9FDDEA50FE268EB1EF567D9D1C63C15A530C115B | — | 未登记变更目的 |
| app/Cargo.toml | ?? | 3926 | 35BAAE7C5EB42F71EE461455A37C07D759E3410577C9FAF6B275B249A30DE367 | — | 未登记变更目的 |
| app/LICENSE | ?? | 34523 | 0D96A4FF68AD6D4B6F1F30F713B18D5184912BA8DD389F86AA7710DB079ABCB0 | — | 未登记变更目的 |
| app/SOURCE-DISTRIBUTION.md | ?? | 1645 | 18383EC6A81FC09D27CC9AD07DC6074B25279374F0B0B8385DCFD9764E29147F | — | 未登记变更目的 |
| app/THIRD-PARTY-LICENSES.json | ?? | 72379 | 0B5F74EC0C0E4512721590C154247B69E95A4AD33197D00F0A2F151F79414F8B | — | 未登记变更目的 |
| app/THIRD-PARTY-NOTICES.md | ?? | 19644 | F0EEC7AEA70B9ADC0DA16F76CCEEF9B625FBB6E67DCA21521A1BE24B44303132 | — | 未登记变更目的 |
| app/contracts/api-contract.json | ?? | 520 | E8BAABCD6143AB05435FCD9F37A7B30B5EB8E8BC06C6C79344A8032A6BA02967 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/Cargo.toml | ?? | 812 | 1B9B62C1E0C1BBC9FFF1A74F4AE94C89CE4DCA2005A82A00312E408C7556AAED | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/account_recovery.rs | ?? | 30291 | E5C9B9D27FAE776628E0F1BD11DCFD99CAB7BE8772762E867F6287B32316C79C | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/agent_identity.rs | ?? | 13045 | F677328D391E63B7E6BA99AA63F382782B9D11DFEAE69044A09E688E1271EBFC | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/auth.rs | ?? | 16839 | C517A5025B924BD37F46A6CA3CCAAA87C7EC8ED7B29384BB365420EFDD7FB025 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/authz.rs | ?? | 19219 | 8ABFA821911FED3912134488DAE33C497FD233930145086DC39C56D1C12A7764 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/bootstrap.rs | ?? | 9729 | F9E146FD4779B2773B69D33B64CEB80BB05B606205CD7E8DC956013B87209F04 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/config.rs | ?? | 21517 | 1EEA149028144617D472B6374E058DACF7751EA64DB76F7021602383F9F87922 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/credentials.rs | ?? | 23349 | BB47231D45A697E1E782329312F462FBA0285AA4B00F04E4F67D89AC6D999A74 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/db.rs | ?? | 29183 | 08E053F8300153153EF76590AF75B3693E542CBF871C15F13105DE7C7E7A47B1 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/edit_lock.rs | ?? | 12766 | 607DC4FE59A42727377263B33CBE486A74F59CAB522DE630E8F514B8FACDC512 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/governance.rs | ?? | 21170 | 851D3700678BE6A2B4C65EBBE82A1F864CB42A55B3CDCFEC51891A053EF87E86 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/idempotency.rs | ?? | 5024 | 7EE4BAD8F1947837810C3CC1107263867D60895DAD3C2EF10404CD4C0885D824 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/identity.rs | ?? | 15764 | 17ED654E3DD1296ECF3B1C2E523FEFB9386D48C5A43AD472942CA49C089BF8C0 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/lib.rs | ?? | 2980 | A3B43DE008FB460656CADAE676C75D0872A360A647A41289DC85E9D511AD954D | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/limits.rs | ?? | 19591 | 1FFFA0D4FF7641A86EAAA4AD3D6E20DC22B07320BBC3B5FF0B4953C89E845124 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/observability.rs | ?? | 9196 | C8A981774D9E1BC81C8A9D2AF023E70D39CC57BCDC156D0EFCB6A4C4C8D83584 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/onboarding.rs | ?? | 18100 | 9DCA1106FFD2677D7A20B471CAB083300539909BDC4DD2A4BB85A1DE40213C9B | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/outbound.rs | ?? | 6278 | 9316A01488C78971B94694EFF5C4D532DECEBAB5BF3D773F2E720C6D8919B76B | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/queue.rs | ?? | 26217 | F2EBE8BD27AB17A490CED7C4C19CF6CA012E47AD62A54E343D490B57E4F6655A | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/recycle_bin.rs | ?? | 15452 | 846E34F6647A9BC9D507A823C8CF695FF788E37CA0DB5CB4807F93830E311D07 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/revocation_guard.rs | ?? | 10437 | 6428A87096A0EAC6A23F241143CE3BE8EA8CFD7641135EDCD7967F0B692EDE05 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/scope_guard.rs | ?? | 7707 | 5E06FBD4EF281CA15EE56D5F472511D3E6548F3014E40B663F4BFDA05EAA7B4B | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/session.rs | ?? | 21748 | 0844FE82197593008744CC2542726D79DD9092DEE79D6AA38BB98DC1D90A4088 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/src/versioning.rs | ?? | 18225 | 3230E333FA88FA085C3ED3E034077B836BFF2717DD60F767CA6BD7ED151183DA | — | 未登记变更目的 |
| app/crates/nookrel-adapters/tests/config_startup.rs | ?? | 11612 | 872B78C27566ECD6784C08F2B9283C0F4A65FADB5A6340C9689249877BD6D67F | — | 未登记变更目的 |
| app/crates/nookrel-adapters/tests/db_sqlite.rs | ?? | 8356 | 666F1C169BD7DB3143D7C4E207906461D90F82C24B8DE440345F12DDB926E564 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/tests/session01_audit_regressions.rs | ?? | 11044 | 1DC2343FA65DDF4244950C55F4EAE7E0A02CB3638712FBD5BE969CA903FC91C3 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/tests/t010_contracts_outbound.rs | ?? | 7764 | B4548448406B363D9681C300842305BE5CCCAFD24EE35847E56F8D7C561DD870 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/tests/t011_observability_audit.rs | ?? | 4900 | 9A3A26BE5294BE821CA0736327386ACC90F56968602D7F92A4E7638BB91FE9DF | — | 未登记变更目的 |
| app/crates/nookrel-adapters/tests/t012_job_queue.rs | ?? | 11209 | AD10954EB4F109C4AAB34B4838B40F3629245B3F68287D085ED51823DD56A815 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/tests/t013_resource_limits.rs | ?? | 6434 | B856A81F2A45F9B4C7259930AE60470E97D5B00346E20DDB0AF969BD68BE36A1 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/tests/t014_identity_argon2.rs | ?? | 6662 | 682797530BC360F9D6EC5BC941527FFA70329456ED550487D8CDDEA1ED0E03D4 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/tests/t015_bootstrap_root_team.rs | ?? | 6932 | 40607EE7F650F7A0D31F286F620936D745393CC7A9C3B3A15118AF1236CC6163 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/tests/t016_login_auth.rs | ?? | 6638 | B92AB2B58C44F992228761019A395875E372585FB67AF99BAC7831674EA3D305 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/tests/t017_sessions_csrf.rs | ?? | 8150 | B3E37134C4DE5321AE6004F25F1ADC420354E156ADDB1849C1D21200307EA943 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/tests/t018_admin_create_and_invites.rs | ?? | 7418 | C02C2458B74EDC12A16508FE4553E70DD53B3270D70F831FEEE3C3CDE0F1C5D3 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/tests/t019_recovery_and_mail.rs | ?? | 13295 | 6A1D1706790B033D7E0CEBE379B4FEC00D3C603EC258FCD1050368C5B6584E66 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/tests/t020_admin_governance.rs | ?? | 9691 | EF26342ACFEF7A8618665FAD74973664BAB38F6FB15C05C7EF63313CB8A5773B | — | 未登记变更目的 |
| app/crates/nookrel-adapters/tests/t021_rbac_policy.rs | ?? | 9413 | 3567B19F616A37798716D9E27E7D790C7B6C0945115C9368FAC28BAB63D98056 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/tests/t022_resource_field_scope.rs | ?? | 7791 | 7F44A33F249CCD1FB67BB6B0628A09283B89FFD605CF6C66831C2E192AF3E4D2 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/tests/t023_agent_identity.rs | ?? | 4623 | AB03DDF2ABDA0ED53E3DFFF591F582BFA585222558A4493CCD4F14F23EA8CBCD | — | 未登记变更目的 |
| app/crates/nookrel-adapters/tests/t024_credentials_envelope.rs | ?? | 5955 | B319D99B20D3B11EEA40D684431F918AC61413110C3C567A802FFAAFAE1F0590 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/tests/t025_revocation_propagation.rs | ?? | 7101 | 971FB15D8C0B8981284A9300F7D5EBE376B57878632692E0EA18A196FABA7D8F | — | 未登记变更目的 |
| app/crates/nookrel-adapters/tests/t026_single_edit_lock.rs | ?? | 5492 | EFFBB5F4402AD5937836690BB2B50EEF5EDB972B41EFA570F9DFFCE2C4F6EB88 | — | 未登记变更目的 |
| app/crates/nookrel-adapters/tests/t027_versions_and_restore.rs | ?? | 4155 | C4EB501A69CD20C37358F0AA0301749AC8E0E9B46278CF79C186D4D343F2B06E | — | 未登记变更目的 |
| app/crates/nookrel-adapters/tests/t028_recycle_bin.rs | ?? | 6540 | E2E53F054492FE1C5A1AA727FE582AB28ED3F585170BABB287C3393D2694C903 | — | 未登记变更目的 |
| app/crates/nookrel-contracts/Cargo.toml | ?? | 350 | 1BC9B89A43430BE642AEC9ADBB34560B467F2B6936048D58EC20F66F4BE874C6 | — | 未登记变更目的 |
| app/crates/nookrel-contracts/src/api.rs | ?? | 5034 | 1126DE4D73F4FFF370FD617991CFD9C4EFCDF5CA46C9150F8A2144EFBD0FC2BE | — | 未登记变更目的 |
| app/crates/nookrel-contracts/src/lib.rs | ?? | 5403 | D890EF8CCAD220C8AA8335128E5954B104BD84CFF695D86A253718C26113A6F5 | — | 未登记变更目的 |
| app/crates/nookrel-domain/Cargo.toml | ?? | 339 | 0314B6D32335BC7446F4139053E1C6B6453B36CBF5E0DA41045273EB3F5D8A15 | — | 未登记变更目的 |
| app/crates/nookrel-domain/src/lib.rs | ?? | 1841 | C4638DC7376E1B4A292E203E49B2FA35AFA22F9E0CDE67400B9E6A9A92BF020B | — | 未登记变更目的 |
| app/crates/nookrel-server/Cargo.toml | ?? | 463 | 02284D138A859860604AE11B337CE00BD7EA29EC4AB7920936AAB32503AFB62F | — | 未登记变更目的 |
| app/crates/nookrel-server/src/main.rs | ?? | 7712 | 21875194FC7E74DDC0F7D12CC7CD2EAE522E023F7EBDE43E8DBF9D46DEDD1762 | — | 未登记变更目的 |
| app/crates/nookrel-web/Cargo.toml | ?? | 536 | 51E82719A21307FE67515FF5EBE677E697720623DCFF18BF691C9E43C7AAF439 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/index-CmzErlQZ.css | ?? | 1283 | 0232179363C50253754F7BD8A5D2F5A89F4F26FCBC93C325137F6B19FB750B0E | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/index-CmzErlQZ.css.br | ?? | 534 | BA70D4DDA1BFABA20ADACC81AD6921C5CF7171AC873E83CF44A7852350F2A173 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/index-CmzErlQZ.css.gz | ?? | 599 | 409F3518AC71DFF27CFA5776B9B15B3DE07E81CB53E22552DD90D73C28424CE7 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/index-DY6R1XHe.js | ?? | 53475 | 180066567940D9C2690385989BF1FF7C2ECF234ECB9B87506E7B160674C89F70 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/index-DY6R1XHe.js.br | ?? | 19927 | 4D4EDA7D71CE89BE5F4C0D32288C7D4BFB39BA2837813F5124E9805286603743 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/index-DY6R1XHe.js.gz | ?? | 20562 | A71C07B2B5C167DFC93A2405F23D9C21C0DFEC20B366003AEE7D7D162689E3C0 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/locale-en-CX97knnM.js | ?? | 1088 | AB6E1F14BF5A3437C38C1A3DF2B1C5A0A6191554187402E89B50BCB033CA85B2 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/locale-en-CX97knnM.js.br | ?? | 449 | 19B4F161F7A8705C629343D77DE779606BDF7DCA15F45BC68164E15AE18C0946 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/locale-en-CX97knnM.js.gz | ?? | 530 | FFF2C62592AEF3D124322578F8377334A880403215B8308A827DFF6D5C5C0A20 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/locale-zh-CN-CHTwDYK2.js | ?? | 1064 | 722D66B48CE08043ECF46E4F8632B15ADF2C24C14F511410D13693F01BFFBFF0 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/locale-zh-CN-CHTwDYK2.js.br | ?? | 512 | 4B21476F19709E1255AD6DC18FF31693C3652B04E76B47D3F8AE6DDAD3A91FF3 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/assets/locale-zh-CN-CHTwDYK2.js.gz | ?? | 646 | B1FBE5B5B714523BB00FF6A6627990A8FB443E94587F9B5A792B72B3FC69805A | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/index.html | ?? | 394 | 6081D85F5BE704185A3951B690179433F7CADC5C5DD214360FD21D3A5B4C03E3 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/index.html.br | ?? | 176 | 148F41B41D47F98033D0018BDE69739C913E46D481C4DB50BEBF49170D303EB4 | — | 未登记变更目的 |
| app/crates/nookrel-web/embedded/index.html.gz | ?? | 268 | 250655DC5B1CFA3A641F9E918BC6E89C8B26FE92259C6CBB4DCD360F2C4BD4F4 | — | 未登记变更目的 |
| app/crates/nookrel-web/src/generated_assets.rs | ?? | 3431 | 2EA5E30791285586C3AB0CECE55BEE7D3ABBCD1E6ED8CC5618A12C1C17CC75C1 | — | 未登记变更目的 |
| app/crates/nookrel-web/src/lib.rs | ?? | 18746 | D3C6AA4E6A8DBA515895C91041AC8C58AB7C556922A659C3AE859DFE21EB6F82 | — | 未登记变更目的 |
| app/crates/nookrel-web/tests/health.rs | ?? | 7072 | 87E1A2B2A12409D324558C80F263C055679A495A648C54C4CD17B2C604F42047 | — | 未登记变更目的 |
| app/docs/architecture/T003-架构与依赖决策.md | ?? | 106807 | E94E59BFD9CA12F1DBC687D29970B8469B74286010586AC3CBEB29D7336229A2 | — | 未登记变更目的 |
| app/docs/architecture/T005-依赖锁定与漂移登记.md | ?? | 2748 | BF65C5EF7DF3171669CC9DCBEF0ECF12D4D400784BB0BD8A2AA075A265FF99D3 | — | 未登记变更目的 |
| app/docs/architecture/boundaries.json | ?? | 5197 | 72E8A08AD26A9512117D5F2C647E195C3FAB7063D27430DA65D45F87DC21DC9D | T003 | 单体边界 10 条规则、13 类常驻依赖禁止清单与按需启用特性策略 |
| app/docs/architecture/dependencies.json | ?? | 76827 | B489D8A504215C2C5B39F831FFDBCB019B08DE28B30DF56E64A906E21DBEFC29 | T003 | 依赖登记 91 项：领域、PRD 选型片段、许可、观察到的版本、再分发条件、启用特性与说明、限制、替代候选与验证编号；版本与许可由 sync 从快照回填 |
| app/docs/architecture/distribution.json | ?? | 3905 | 67BA083DB3B119205F2F04B7358DEB7C3B6CD98B17F7A4A364B4F638785D4233 | T003 | AMD64 与 ARM64 的分发物、镜像、静态资源与 TLS 终止方式 |
| app/docs/architecture/glossary.json | ?? | 17737 | EA29D4C4B3AFB251B600CC8B2243847F57922E32553DAEE66F55C2DF84F80B81 | T003 | 术语表 194 条，英文由翻译子智能体生成 |
| app/docs/architecture/i18n.json | ?? | 3383 | CD9494A33D48174DB93342280D9C09C0F0A846896CD922854A99F342AE2F27C4 | T003 | 双语消息标识、参数、复数、回退顺序、跨语言稳定清单与格式规则 |
| app/docs/architecture/layers.json | ?? | 20375 | 77D946EEBB2AFDD47A0B36B8B4D3EAEF743FC8BB9BEA80F3A19F46F3F83D9641 | T003 | 13 个领域的选型与职责边界（取 PRD 原文）、依据、限制、替代候选与验证编号 |
| app/docs/architecture/licensing.json | ?? | 13961 | F1A919C910BB75D7D7A15CA18CC34E630088BE45B95E518EEA01F1B4E776CB8C | T003 | 仓库许可、四项授权交付物、12 个许可族与再分发条件、禁止清单、商业组件边界、字体与 Excel 参考环境授权 |
| app/docs/architecture/mcp.json | ?? | 3121 | D30FF3F09DE84948F4EAFF030F9ACDDF7C338BB4BB5362B460595288477BE24F | T003 | MCP SDK 版本、协议版本、传输特性与授权规范依据 |
| app/docs/architecture/references.json | ?? | 11192 | 5BF4F866A516764F72E09ACECA9246B781439360E5A53105A705A92534A6B1A5 | T003 | 第 16 节官方资料的核对结论、依据与不可达地址的替代来源 |
| app/docs/architecture/registry-snapshot.json | ?? | 130275 | 801105E4A7D79E197A479783363C993ED6BBD11CE53B02D3451B84D056847819 | T003 | 注册表与官方资料快照：抓取时间、66 个包的版本许可与完整特性展开、125 个来源的状态与摘要 |
| app/docs/architecture/sqlite.json | ?? | 6524 | 8381F7CDDFC88305DA2436241DFEA9BD45F319C2B298C682C7869C098C911EE8 | T003 | SQLite 候选版本、WAL 具名修复、FTS5、在线备份接口与 WebAssembly 目标支持 |
| app/docs/conditions/T004-外部条件与预算登记.md | ?? | 92468 | BD0E7D584A7C4E33F38AF23234F45E81C08CA0948D8C16FD0D76D4A7BC532D7C | — | 未登记变更目的 |
| app/docs/conditions/budget.json | ?? | 9989 | 032F401FA7B79C3504DA530EA639944B429277A5841C8C09E68F47D7128AC01E | T004 | 运行费用构成 19 项、容量预警配置与 6 项服务配额登记位置 |
| app/docs/conditions/build-machine.json | ?? | 27894 | E96B81AF07B49DF269C6D80457B37FBE5A14E98BB8E8169D063602E7D5BAA0BA | T004 | 构建机两次只读预检的 35 项事实、3 把主机公钥与指纹、预检记录与出站结果；由原始输出生成 |
| app/docs/conditions/ec05-precheck.txt | ?? | 465 | BA889A2AF569AA049557D577233DCCEBF48862A9438923B6FE9C5193334607A5 | — | 未登记变更目的 |
| app/docs/conditions/ec06-ec07-arm64-verify.txt | ?? | 527 | 30E0E030039CED9A2383D0F9CABEEE6E50E587FEF4BC0ED6A936A9AD761F5128 | — | 未登记变更目的 |
| app/docs/conditions/ec08-mailpit-precheck.txt | ?? | 750 | A7200ECDFAE1D6691DB5F42F9ADC25CD4C4408611849E5C3115638A00FB2B7F2 | — | 未登记变更目的 |
| app/docs/conditions/external-conditions.json | ?? | 57905 | A6010F51E0C4AB73C48A43AE7889B08FAAA86C8D67CEEE1DAE76EC91C891623B | T004 | 外部条件 25 项（计划任务行 12 类与公共注册表只读查询）与 25 条 PRD 条款依据；每项有首次使用点、无交互入口、限额、清理、缺失影响、授权、状态与解决时限 |
| app/packaging/Dockerfile | ?? | 1190 | 728FBC41EB4A13890410945174AA9F9F5571530B231CBE58AD191B1AC0197703 | — | 未登记变更目的 |
| app/packaging/build-image.Dockerfile | ?? | 1072 | 89DAD6DD8929E966162ABA178B2487BFDDA1AF9089A921434014AF84057D602D | — | 未登记变更目的 |
| app/packaging/cross-build-image.Dockerfile | ?? | 686 | 4A1A0F1B77D4F47FE3493A84B9D67298501FDFA028A981AEEAD7A1C670F68C19 | — | 未登记变更目的 |
| app/packaging/docker-compose.yml | ?? | 779 | BB9735F442592310AF3B2BD751FBB3F8A15F45FDA2379990F677FE8D5F2B152A | — | 未登记变更目的 |
| app/packaging/systemd/install.sh | ?? | 1666 | F432BDE9844C2F825AFF5FB265B87AA4C65E6DA8E0EB61D576CBBFA9406342E3 | — | 未登记变更目的 |
| app/packaging/systemd/nookrel.service | ?? | 650 | 6F666AD85A2C65778ACA8ED00AA3D8AAD3D4B83541926DFDA1A3735F605CBC06 | — | 未登记变更目的 |
| app/packaging/web-test-image.Dockerfile | ?? | 808 | C3E0BEB2AB9C517E305B43D8D454CCCE4A8F4C2FEFA1BD62FC6D4C2A311E0357 | — | 未登记变更目的 |
| app/rust-toolchain.toml | ?? | 126 | D7A3DF16E407A047D1D8DEFFC38F73475F31D708DF8D9BB80649E2DA38487475 | — | 未登记变更目的 |
| app/web/.nvmrc | ?? | 8 | E0A62E13470199467D2410D16633B0A3438DD08104B6718461419482E280B331 | — | 未登记变更目的 |
| app/web/e2e/a11y.spec.ts | ?? | 1388 | 8A6DDAAB7E2B1BA6AB5A1599A3BB42386837205778065988300C6461B8FD5972 | — | 未登记变更目的 |
| app/web/e2e/t029-drafts.spec.ts | ?? | 2014 | F7F89945E5760AE2003ADD9AFA63E03700FD00ED9C9E0EF4EC9492E59ED58AA1 | — | 未登记变更目的 |
| app/web/index.html | ?? | 295 | 84FB9C7ADA293A9804B5DA4791A6241C26E8EB405A99C2B39F69233E39307CA4 | — | 未登记变更目的 |
| app/web/package-lock.json | ?? | 49676 | 1E6D400A71D0812238177C7E5C203FE68143481B1FE5DDB0E39EF7D01578BD29 | — | 未登记变更目的 |
| app/web/package.json | ?? | 679 | AC7DEE0A62CAD926550B895F631C8F0FFEF2B2B3E4E26F6AA29FAEC4F3BC0C71 | — | 未登记变更目的 |
| app/web/playwright.config.ts | ?? | 411 | 3675AB273225257A4EB42C92698F08640B2275DDB62A8784DC2DA98B7B3F36D2 | — | 未登记变更目的 |
| app/web/src/App.svelte | ?? | 2348 | B5147264E463C76924431615250A1271799547120ADAFEA530C500AF38F26B80 | — | 未登记变更目的 |
| app/web/src/contracts/types.ts | ?? | 724 | 8B6BED230E5D9895A9D6DFDBD68C6CF369D1B903D1F6D6D69636967CF6910104 | — | 未登记变更目的 |
| app/web/src/drafts/DraftTestPage.svelte | ?? | 3933 | E0B6122AD16B080E3095719397780211BBAD837D481C733ED9D656F1439DECC0 | — | 未登记变更目的 |
| app/web/src/drafts/draftStore.test.ts | ?? | 3918 | 7DD864C0DB0505D20169018E557DAFF42CF6095584ADF10386BEB281A0C87739 | — | 未登记变更目的 |
| app/web/src/drafts/draftStore.ts | ?? | 4431 | 42BCE8C0E2C1454AA373BE701105FA0D6DCF42B6CFAE8ED84FFA66A3195B461C | — | 未登记变更目的 |
| app/web/src/i18n/index.test.ts | ?? | 2337 | FE19FA9C3AF35D8786753C489A34CA3E995B8BA4B26EC5EDCF8DDE360ABEADE6 | — | 未登记变更目的 |
| app/web/src/i18n/index.ts | ?? | 4028 | ABD5288E9184EEA5B818C2114984636A6998EFB3D2BAE42D8311300DB0BA9509 | — | 未登记变更目的 |
| app/web/src/i18n/locales/en.json | ?? | 1150 | 7C4F125C62BE8C0EA29D6602932E1D9341F0D2C1535791818B5CACB38D2728DC | — | 未登记变更目的 |
| app/web/src/i18n/locales/zh-CN.json | ?? | 1126 | 37FE000D3BEBA0B18656D00EE2D74D04931BD44B9ADEDCCF80FB6F6AE4B5E27B | — | 未登记变更目的 |
| app/web/src/main.ts | ?? | 235 | A2C2B41A97441673F8BA77B96AF0D4C9DBB8A3FA60E7B8C75EC586EBD8C8AF0E | — | 未登记变更目的 |
| app/web/src/styles/tokens.css | ?? | 1516 | 10928886AF0B6C449002784CC1CFF05E101D0C28B2CC193128408D5242535809 | — | 未登记变更目的 |
| app/web/src/vite-env.d.ts | ?? | 38 | 65996936FBB042915F7B74A200FCDDE7E410F32A669B1AB9597CFAA4B0FADDB5 | — | 未登记变更目的 |
| app/web/svelte.config.js | ?? | 116 | 27B75E5640BB04CBBBDD131C7D7D0B27189D69080430F35D0EE9DAAD9CE99930 | — | 未登记变更目的 |
| app/web/tsconfig.json | ?? | 885 | C1E1388515163ECBD3FC021110A4AA0D38B4FF66AAEE45350C26D930A7862420 | — | 未登记变更目的 |
| app/web/vite.config.ts | ?? | 530 | DDFA8E7030F0B6EA5A8AAF0EB1A88FDAE0C9721852A6065E0A791D826D1031F3 | — | 未登记变更目的 |
| tools/feature-probes.json | ?? | 7029 | F86C3B7ADEC0ABBF8488BFE1B41F78A9C1996D7C97221B11CABF7CC746531884 | — | 未登记变更目的 |
| tools/nk-arch-fetch.mjs | ?? | 28005 | C50990731D6AC0B2120347044B6DFDCB713DD056880C42F8C6EFBF1ED3E8AF78 | T003 | 注册表与官方资料取证：fetch、sync、compare |
| tools/nk-arch-lib.mjs | ?? | 41452 | 8794C65A218C0AAEE489476C5CEE2E1F62335B7C0E59D885C2AA08352EF42115 | T003 | 架构与依赖决策核对：领域逐字比对、单体边界、依赖登记、快照一致性、许可族、商业边界、字体、SQLite、MCP、分发、双语规范与关联条款落点 |
| tools/nk-arch.mjs | ?? | 18655 | 4B97E6EFF1787FA88D18F6ED9BF933CFAB62CBCBDA57C02958783CF7497901EC | T003 | 决策记录的 check、render 与 verify：生成可读决策记录并从磁盘复核 |
| tools/nk-baseline.mjs | ?? | 2580 | 8BC41A9F43DAF1AAE0963427748EA58696BFEF3B4B5E77F8AF5A4581896575A8 | T001 | 基线核验：摘要、16 节、195 任务行、A01 至 A28 |
| tools/nk-ci.mjs | ?? | 3888 | DB961E17F1E33CD1A3C56A1F3DDA84B37463141347602B34E79991EA78BBEF65 | — | 未登记变更目的 |
| tools/nk-conditions.mjs | ?? | 46023 | EFC2EDF0C0BC91011543B9A232220606ABC8C7F85A927E2A808EB6DA1E9629FC | T004 | 外部条件与预算登记的核对、渲染、复核、到期核对与不含秘密的扫描：类别齐全、五项内容、任务编号、状态与验证记录、预检事实、条款原文与落点、费用覆盖、容量阈值、服务配额与 T003 一致 |
| tools/nk-contract-check.mjs | ?? | 3230 | 8F938F13708B40246112B12FD9E0285C4F1B224DA6E94E69CA8AC3F6E8DF0FD1 | — | 未登记变更目的 |
| tools/nk-gate.mjs | ?? | 4836 | 70B1D4EA5929B4EA81DD0C8E9CE1431A21E0768C3D3D1A2E15C9D1B08EE3BB26 | — | 未登记变更目的 |
| tools/nk-handoff.mjs | ?? | 23379 | 6F2F8B64F083F836196A6943D443A0FC1E51C6C0E25E2B63935C7E45462C5E19 | T003 | 交接文件写入与核验（会话计划第 3 节）；T002 登记之后建立，在此补记 |
| tools/nk-i18n-check.mjs | ?? | 7535 | 565C6EE523D6D7E081948A2C471775C0E0EA68B7BF1F0B11AC8AB59AEA065DCF | — | 未登记变更目的 |
| tools/nk-ledger.mjs | ?? | 19675 | 86B362716F88F7FC9806F2341A385D393A88AE8DFE1F1D6DB8F2C4413B0290D0 | T002 | 实施台账：导出读取与汇总函数供追踪表生成证据列，写入口径不变 |
| tools/nk-lib.mjs | ?? | 13392 | 7C1028694EF83B5BE42F311835CC5DDCF471C8A5B974E58CE908A1D2554996C2 | T001 | 基线、摘要、时间、锁状态、原子创建/替换/归档与互斥区、工作区摘要 |
| tools/nk-license-check.mjs | ?? | 7334 | F1E2AFBE22008BCE801CBFD7F88B7050B5D8EBE283F100961C8D9383488412B7 | — | 未登记变更目的 |
| tools/nk-lock.mjs | ?? | 10006 | 06A18DA4AA6C21D5AD1BCE7CA612328D2C40A47698FBBDC74092E04203766AF0 | T001 | 唯一执行锁：取得、核验、续期、心跳、换项、接管、释放 |
| tools/nk-precompress-web.mjs | ?? | 3565 | BF36E4D81616E72DE19660B345EE5A8D3948EA78005B5DF0B200DEB242FF2B1A | — | 未登记变更目的 |
| tools/nk-remote-rust-test.mjs | ?? | 3297 | E289876E9EBBDA27E73DB7EAAFF57634E243486E1FE7781F5731059E5C7B16DF | — | 未登记变更目的 |
| tools/nk-secret-scan.mjs | ?? | 3268 | CC8B26331090535434918833674001A37FFDF3A5EC7AAF5E9020A3347A66FE75 | — | 未登记变更目的 |
| tools/nk-trace.mjs | ?? | 25941 | 8A0624BA6034EA5D3BCD82E883F14805D3F2A53C55B668AAAE0E57E49569BB3D | T002 | 需求追踪表核对与生成：PRD 切块、追踪行解析、零孤项零冲突核对、指定核对、语言登记、render 与 verify |
| tools/nk-workspace-check.mjs | ?? | 4445 | 9DD90886464E85FCDF8C9340CA7F8D10CFDD712A5B9A752D8369E74A81776975 | — | 未登记变更目的 |
| tools/test/arch-fetch-negatives.mjs | ?? | 6100 | 2E86CCDDA6C8A7C7F5AF3CDD19F612777F0A35B7A136AC8853A94A7D5EBAA03D | T003 | 抓取工具反例：查询失败不写快照并非零退出、compare 报出四类差异（需联网，只读公开元数据） |
| tools/test/arch-negatives.mjs | ?? | 16932 | 387DF37AD4059FBDC5AA8C51F6D875A9821530E3B2C4FB39F31E83ABEAE78F8E | T003 | 架构核对反例 48 类，在隔离副本上运行 |
| tools/test/conditions-negatives.mjs | ?? | 23185 | 295323DA84D3DC532B4C2B279097A7CEB51005748D8D0FC32A1F7EAFAF82D0C9 | T004 | 外部条件登记反例 63 类，在隔离副本上运行 |
| tools/test/gate-child.mjs | ?? | 658 | 18D64AAE79B682F53A18DE374148FF2B128B2C0AD2043575369E86F4F218D5AF | T001 | 并发闸门子进程 |
| tools/test/gate-negatives.mjs | ?? | 5166 | C6759724B38354459994E64CECF8A8F1AC777F507696C46456576657D1223C04 | — | 未登记变更目的 |
| tools/test/handoff.test.mjs | ?? | 9745 | 6C98222CAD82C763FDD466769D268FCC57C2868CC74232B39787C372C2EF0E05 | T003 | 交接工具协议测试 2 项，协议测试合计 12 项；在此补记 |
| tools/test/protocol.test.mjs | ?? | 23913 | 5631A95D2EF6A87209A3B355A7079BC7DD0267A731F57D2AAAFAC12D04363DD0 | T001 | T001 执行协议测试 10 项 |
| tools/test/t005-negatives.mjs | ?? | 6419 | FB85219588F5E767DF5849E656CB856BFFCCAEC64BA0A538B6E2DE70CF7C91E3 | — | 未登记变更目的 |
| tools/test/takeover-repro.mjs | ?? | 3280 | 66BCDE63DE6EB9F1168346CABFA904F6FED52F96E34F94EE7EABDC859CEC4C6D | T001 | 并发接管复现脚本 |
| tools/test/trace-negatives.mjs | ?? | 12072 | 906E20096ADE6879B5DE80712D6BCC93D7A4E1D258B2ADB7F92E06EDB9A7A320 | T002 | 追踪表核对器反例：隔离副本上 26 例偏差均被识别，恢复后通过 |
| tools/trace/i18n-surfaces.txt | ?? | 8838 | 6A2870D0598EA86716A8739B889F2F5B7CB65EAC7723C87FB31C83F9B4BBF3AA | T002 | PRD 2.3 语言与区域登记：表面 21、选择顺序 13、数据不变量 10 |
| tools/trace/requirements.txt | ?? | 142054 | 89479C280245ED691D2970A7CD17437C76D41B0EE8FC62E63DA5DD4FCE705D72 | T002 | 追踪表源：822 条追踪行，覆盖 346 个承载要求的 PRD 条款块 |

记录文件分别校验（内容随执行变化，不进入工作区摘要）：

- **执行锁**：持有中：NK-H-AGY-20261214-05，任务 T029 尝试 1，心跳 2026-12-13T23:48:13.111Z
- **台账**：Nookrel-Progress.md：4DCDA68DADA83C1B78DC74D4B0F0CD173A15A3FCBC795D8968F6F627EE622F51，记录 203 条，末条 REC-T029-0203
- **追踪表**：Nookrel-Traceability.md：254500 字节，SHA-256 1EEDA30F219753418100169334C676D862B926546D209D7B4FA1C9149D855216；verify 退出 0
- **证据目录**：evidence/baseline-2026-12-13/：276 个文件，索引摘要 817FA1C21BDDE9AAB440892C0651590BDFB90027A69FDA5456677D8F7364D05B

现有架构决策、接口契约、迁移与兼容限制：

- 执行协议使用零依赖 Node ESM 工具（tools/nk-*.mjs，Node 22+），台账（Nookrel-Progress.md）、追踪表（Nookrel-Traceability.md）、交接（Nookrel-Handoff.md）与证据目录（evidence/baseline-2026-12-13/）分别校验
- 仓库许可为 GNU AGPL-3.0-only（app/LICENSE、app/THIRD-PARTY-NOTICES.md、app/THIRD-PARTY-LICENSES.json、app/SOURCE-DISTRIBUTION.md）
- Rust 5-crate 模块化单体（nookrel-contracts / nookrel-domain / nookrel-adapters / nookrel-web / nookrel-server），所有运行时 crate 关闭默认特性并锁定最小特性集；前端 Svelte 5 + Vite 8.4.2 + TypeScript 6.0.3（已登记相对 T003 7.0.2 的漂移，因 svelte-check 4.8.0 peer 范围要求）
- 双架构单端口 Axum 服务（支持直接 rustls TLS 1.2/1.3 与可信代理 ConnectInfo<PeerAddr> 真实对端校验、Brotli/gzip 按 q 值协商、/health/ready 绑定 SQLite 迁移与存储探针、/internal/* 全方法 404）
- SQLite 3.55.0 + FTS5 + WAL/FULL/外键，专用单写线程 + 限量读线程池（tokio 异步有界通道 + Drop 优雅汇合），已交付迁移快照 V001–V017（app/crates/nookrel-adapters/src/db.rs）
- 资源限额（PRD 13.3/13.4）：单核受限 Tokio 线程与连接预算、8 MiB 默认有界 LRU 缓存、7 类存储分类计量（StorageBreakdown）、75% 告警 / 90% 暂停 / 预留登录恢复空间 / 写满安全只读零部分发布、重型并发=1、AI 流=3、/proc/self/status VmRSS 计量
- T117–T121 审批闭环完成前，保持 Agent 业务写入默认关闭；Agent 角色上限强制锁定为 ProjectRole::Agent 且禁止升任 root_admin 或建项；通道默认关闭且按通道严格隔离（REST/MCP/Web）
- 生产嵌入网页关闭 /__test/drafts 测试路由（仅在 DEV 或 VITE_ENABLE_TEST_ROUTES=1 时开启供 T029 E2E 使用）

## 验证

| 测试入口 | 命令 | 预期 |
| --- | --- | --- |
| 统一治理门禁（17 项） | `node tools/nk-ci.mjs --task T029` | 退出 0；基线、串行门禁反例、执行协议 12 项、追踪表、架构、外部条件、工作区、前后端契约、双语、许可、凭据扫描、T005 反例与台账完整性 17/17 全绿 |
| Rust 格式化、Clippy 与全量工作区测试 | `NOOKREL_BUILD_HOST=<user@host> NOOKREL_SSH_KEY=<key-path> node tools/nk-remote-rust-test.mjs --out-dir .nk-work/audit --tag s01-audit` | 退出 0；cargo fmt --all --check、cargo clippy --workspace --all-targets --offline -- -D warnings 与 55/55 工作区单测/集成测试全绿 |
| 前端类型检查、Vitest 与 Playwright 双语 E2E | `npm run check && npm run test && VITE_ENABLE_TEST_ROUTES=1 npm run build && npx playwright test` | 退出 0；svelte-check 0 错误 0 警告、Vitest 6/6 通过、Playwright Chromium E2E 2/2 通过（含 zh-CN/en 0 axe-core 违规与离线草稿隔离） |
| 外部条件到期核对 | `node tools/nk-conditions.mjs due --task T029` | 退出 0（T001–T057 无到期缺口；下一个到期缺口为 T058 的 EC-09 中英文字体） |
| 交接完整性核对 | `node tools/nk-handoff.mjs verify` | 退出 0；入口与最新快照、台账、追踪表、工作区及证据摘要一致 |

- **环境版本**：Node v24.12.0，win32 x64
- 本地工作站：Windows x64、Node v24.12.0、git 2.52.0（本地无 Rust 工具链，Rust 与 Playwright 容器测试在授权构建机执行）
- 构建机镜像（已按 CH-01..CH-04 登记）：nookrel-build/rust:1.100.1-slim-trixie、nookrel-build/rust:1.100.1-cross、nookrel-build/web:24.23.0-playwright、nookrel:0.1.0-amd64、nookrel:0.1.0-arm64、axllent/mailpit（回环按需启停）

数据集：

- 全部使用合成测试数据，不含任何真实用户数据或外部生产凭据
- 会话 01 → 02 交接样本（见会话计划第 2.5 节）：合成 root_admin / member / project_admin / editor / viewer / 项目外成员 / 独立 Agent 身份；双语 zh-CN 与 en 偏好；V001–V017 迁移快照；编辑租约与管理员接管通知 outbox 样本；不可变版本/命名快照/批次条件恢复样本；30 天回收站样本；账户隔离离线草稿样本

预期与实测：

- T001–T029 全部 29 项任务连续通过@1（台账 203 条记录 REC-T001-0001 至 REC-T029-0203，276 份归档证据校验一致）
- 会话 01 收官审查与修复：完成 T001–T029 全量代码审计，修复直接 TLS 接线、/health/ready 绑定 SQLite 迁移探针、移除可伪造代理头改用真实 ConnectInfo<PeerAddr>、DbPool 异步有界通道与优雅退出、SSRF IPv4-mapped IPv6 与 URL 解析差异、CSPRNG 错误传播、作业过期租约死信封顶与事务外 outbox 投递、Argon2id 取消安全与并发守卫、登录用户名/邮箱切换限速绕过与有界内存、会话 auth_generation 校验与轮换防复活、change_password IDOR 防护、SMTP CRLF 注入与出站策略校验、Agent 角色上限与禁用联动、应急撤销全通道联动、LCS 真实行差异、草稿重连版本校验与生产路由隔离，并重新构建预压缩嵌入网页产物
- 审查后全量回归：Rust fmt/clippy -D warnings/55 项测试全绿（含 4 项新增审查回归测试）、Vitest 6/6、svelte-check 0 错误、Playwright Chromium E2E 2/2（0 axe-core 违规）、nk-ci.mjs 17/17 全绿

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
总索引摘要 817FA1C21BDDE9AAB440892C0651590BDFB90027A69FDA5456677D8F7364D05B（276 个文件，3646837 字节）。

- **锁归档（governance，另计）**：5 个文件，摘要 F27D9955985499BEE5F40911078493592C33F2A97A126E3145B15378A6C42C57
- **最新失败**：无

必须重跑的回归范围：

- 会话 02 开始前：运行 node tools/nk-baseline.mjs、node tools/nk-ledger.mjs verify、node tools/nk-trace.mjs verify、node tools/nk-handoff.mjs verify
- 每项任务提交前：运行 node tools/nk-ci.mjs --task <当前任务>、Rust fmt/clippy/test 与对应前端/Playwright 双语验证
- 自 T030 起每个新增页面、弹窗、空态、错误与读屏标签须分别在 zh-CN 和 en 下实测并核对切换不变量

- **双语与部署覆盖**：双语：前后端共享错误码与双语格式化、zh-CN/en 词典与按需分包已建立并通过缺译/硬编码/参数门禁及双语无障碍 0 违规检查。部署：AMD64/ARM64 原生 systemd 与多阶段单容器四组合已在 T008 实测通过（T008 ARM64 经授权采用 QEMU 模拟；T158/T182 仍须真实 ARM64 硬件主机独立验收）。

## 外部状态

| 项目 | 状态 |
| --- | --- |
| 服务与进程 | 无常驻后台进程或遗留测试容器；构建机保留已登记的构建与测试镜像（CH-01..CH-04），临时构建目录已清理 |
| 作业和租约标识 | 执行锁 NK-H-AGY-20261214-05 将在本交接核验通过后立即释放，锁状态归于空闲 |
| 已创建资源 | 构建机保留 /home/debian/nookrel-build/ 缓存及已登记镜像；本机 .nk-work/ 暂存目录已加入 .gitignore 不入库 |
| 已提交副作用 | 已按用户指令准备将已通过审核的会话 01 代码合并提交到 main 分支并推送至 GitHub 仓库 origin/main；未发布生产，未向外发送真实邮件或调用付费服务 |
| 幂等标识 | 容器镜像按摘要固定，SQLite 迁移 V001–V017 幂等，嵌入网页资产由 tools/nk-precompress-web.mjs 确定性生成 |
| 清理范围 | 核验完成后立即释放执行锁；不再续做时按 CH-01..CH-04 清理项移除构建机镜像与 /home/debian/nookrel-build/ |
| 暂停或恢复方式 | 会话 02 按第 2.1 节确认无他人持锁后重新加锁（--session 02 --task T030 --attempt 1） |
| 凭据引用（只记引用，不记秘密） | 构建机 SSH 连接信息与外部条件引用登记在 app/docs/conditions/（仅引用路径，不含任何口令或私钥内容）；tools/nk-remote-rust-test.mjs 已改为读取 NOOKREL_BUILD_HOST / NOOKREL_SSH_KEY 环境变量 |
| 非适用字段及原因 | 尚未到达 T160 冻结候选阶段，无冻结产物与长测后台采样作业 |

## 待办与风险

待办：

- 启动会话 02（T030–T053）：T030 首次配置与正式双语登录/会话页面、T031 四主导航、T032 统一状态、T034 邀请预授项目、T044 SSE 通知、T052 文件附件
- 后续真实环境需求（已登记于 app/docs/conditions/external-conditions.json）：T058 需 EC-09（可分发中英文字体）、T081 需 EC-10（独立 Excel 参考环境）、T107 需 EC-11（Tower 样本）、T110–T116 需 EC-12..15（受控模型接口）、T135–T143 需 EC-17..19（独立客户端与回调）、T148 需 EC-20（独立备份介质）、T153–T182 需 EC-21..24（真机、真实 ARM64 硬件主机与 72 小时连续长测资源）

风险：

- T008 的 ARM64 验证经用户授权采用 QEMU 用户态模拟（CH-03），不替代 T158/T182 的真实 ARM64 硬件主机验收
- T030–T057 无到期外部条件阻塞，首个后续外部条件到期点为 T058（EC-09）
- 构建机为共享主机，续做时保持限核低优先级执行

下一项所需权限和环境：未登记


## 恢复核验

- 台账 Nookrel-Progress.md：node tools/nk-ledger.mjs verify（203 条记录，末条 REC-T029-0203）
- 追踪表 Nookrel-Traceability.md：node tools/nk-trace.mjs verify（346/385 覆盖，0 孤项 0 冲突）
- 架构决策 app/docs/architecture/T003-架构与依赖决策.md：node tools/nk-arch.mjs verify
- 外部条件 app/docs/conditions/T004-外部条件与预算登记.md：node tools/nk-conditions.mjs verify
- 交接入口 Nookrel-Handoff.md 与副本 evidence/baseline-2026-12-13/handoff/

恢复当前检查项的步骤：

- 读取 Nookrel-PRD.md、Nookrel-Implementation-Plan.md、Nookrel-Session-Plan.md 与本交接文档
- 按会话计划第 2.1 节确认无他人未过期执行锁，执行 node tools/nk-lock.mjs acquire --holder <NEW_ID> --session 02 --task T030 --attempt 1 并启动心跳
- 运行基线、台账、追踪表、交接与 node tools/nk-gate.mjs --task T030 --mode claim 校验全绿
- 领取 T030 并按会话 02（T030–T053）串行推进

连续业务样例：合成身份、双语偏好、角色矩阵、编辑租约、不可变版本与草稿样本已封装在 app/crates/nookrel-adapters/tests/t014..t028 与 app/web/src/drafts/；时钟基准为本地 UTC+08:00 并同步记录 UTC

机器核对字段（verify 按此比对）：

```json
{
  "generated_at_utc": "2026-12-13T23:48:13.192Z",
  "reason": "会话 01（T001–T029）全量审查修复与回归通过，完成终版交接并放行下一段（T030）",
  "snapshot": "evidence/baseline-2026-12-13/handoff/handoff-20261213T234813Z-042.md",
  "session": "01",
  "task": "T029",
  "attempt": 1,
  "status": "通过",
  "contiguous_passed_through": "T029",
  "first_unpassed": "T030",
  "ledger_last_record_id": "REC-T029-0203",
  "ledger_sha256": "4DCDA68DADA83C1B78DC74D4B0F0CD173A15A3FCBC795D8968F6F627EE622F51",
  "traceability_sha256": "1EEDA30F219753418100169334C676D862B926546D209D7B4FA1C9149D855216",
  "trace_verify": true,
  "evidence_digest": "817FA1C21BDDE9AAB440892C0651590BDFB90027A69FDA5456677D8F7364D05B",
  "evidence_files": 276,
  "workspace_digest": "D0FBDC145FE258638C95D1CFB89D04432A47D50AD6000D22A91457ADE129E3D0",
  "workspace_file_count": 165,
  "git_head": "9c1f4158181811b2e32d938df1b4d361e6eb1e59",
  "dispatch": "接续下一段"
}
```

## 调度结果

| 项目 | 值 |
| --- | --- |
| 调度结果 | 接续下一段 |
| 判断依据 | 会话 01（T001–T029）全部 29 项任务连续有效通过（台账末条 REC-T029-0203），且已完成全面安全与需求审查修复：55/55 Rust 工作区测试（fmt + clippy -D warnings）、6/6 Vitest、svelte-check 0 错误、2/2 Playwright Chromium E2E（0 axe-core 违规）及 17/17 nk-ci 治理门禁全部通过，无失败、阻塞或待复验记录 |
| 下一次启动 | 仅启动相邻下一段：会话 02（T030–T053），从 T030 开始领取执行 |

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

