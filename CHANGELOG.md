# Changelog

## [0.8.1](https://github.com/beingbalveer/Vantage/compare/v0.8.0...v0.8.1) (2026-12-28)


### Bug Fixes

* **ci:** run release-please when its PR is auto-merged ([#30](https://github.com/beingbalveer/Vantage/issues/30)) ([abe6b43](https://github.com/beingbalveer/Vantage/commit/abe6b4342fd581ca58fcbc7aaa9d851332320c2b))

## [0.8.0](https://github.com/beingbalveer/Vantage/compare/v0.7.0...v0.8.0) (2026-12-28)


### Features

* **app:** add signed in-app update installer ([#25](https://github.com/beingbalveer/Vantage/issues/25)) ([4416e19](https://github.com/beingbalveer/Vantage/commit/4416e196020dcd374937ff5662f9fdb9f1cf5124))
* **overview:** add manual drag ordering and polish overview interactions ([#22](https://github.com/beingbalveer/Vantage/issues/22)) ([da88560](https://github.com/beingbalveer/Vantage/commit/da885600943d730a5fe6f548b24decad94b8cdd0))


### Bug Fixes

* **ci:** repair release pipeline and workflow drift ([#24](https://github.com/beingbalveer/Vantage/issues/24)) ([c4f7175](https://github.com/beingbalveer/Vantage/commit/c4f717558bc0001243e95126390f3aa09d1ebc15))
* **tests:** stabilize flaky git signing and clone cancellation tests ([#15](https://github.com/beingbalveer/Vantage/issues/15)) ([6c16cc6](https://github.com/beingbalveer/Vantage/commit/6c16cc68ed2ef0e884c68f714154fd81c9227247))
* **text:** render text on macOS with gpui 0.3 ([bd3f42a](https://github.com/beingbalveer/Vantage/commit/bd3f42a0db474e36720c7aedd8ef4496d6672677))
* **ui:** pass app context to draw clear after gpui 0.3 merge ([1d67d27](https://github.com/beingbalveer/Vantage/commit/1d67d279e22f579c4ebee29941de76e9a3140380))

## [0.7.0](https://github.com/beingbalveer/Vantage/compare/v0.6.0...v0.7.0) (2026-12-21)


### Features

* **clone:** stream progress and allow cancellation ([b03bbbd](https://github.com/beingbalveer/Vantage/commit/b03bbbddde8721706e27b7cb5775c67b11b3f685))
* **repos:** scan a folder and add selected repositories ([a18d7fa](https://github.com/beingbalveer/Vantage/commit/a18d7faee2300f35ad71f766f5044fe664c7d775))
* **settings:** add per-area font sizes and a rounded macOS app icon ([6a9095a](https://github.com/beingbalveer/Vantage/commit/6a9095acffbf96d3423ecaeb5ef82ef8e40db04c))
* **ui:** add activity rail, workspace rail, workbench, and status bar ([08fbb81](https://github.com/beingbalveer/Vantage/commit/08fbb81eeb1343db295a9f25b047de0289217588))
* **ui:** add visible view navigation ([bce879a](https://github.com/beingbalveer/Vantage/commit/bce879a27d3dc4bd436724ef1bff5ae085b26410))
* **ui:** apply the RepoGlance v2 overview design ([7c5c67c](https://github.com/beingbalveer/Vantage/commit/7c5c67c11939981fa4665bfb5e70b72e2f0da9e6))
* **ui:** expose branch actions and sync counts ([8935aea](https://github.com/beingbalveer/Vantage/commit/8935aeaa129529ff80fec938f53400faad01e11a))
* **ui:** improve contrast and surface hierarchy ([927949f](https://github.com/beingbalveer/Vantage/commit/927949f9443ae94d70f678e805c5a30e432ad87d))


### Bug Fixes

* **avatars:** only attribute proven identities ([726b70f](https://github.com/beingbalveer/Vantage/commit/726b70f91a9fad244496367e20e982b16e573ba7))
* **ci:** use admin PAT for cask sync on protected main ([aa3443a](https://github.com/beingbalveer/Vantage/commit/aa3443a46b794b03571c03395aeeaa8dfef86be8))
* **commit:** preserve bodies and support clean-tree amend ([4c06ad3](https://github.com/beingbalveer/Vantage/commit/4c06ad3d6cdc88eb6a0bfbb6f9034b152b544b61))
* **commit:** run hooks and signing on root commits ([c90070b](https://github.com/beingbalveer/Vantage/commit/c90070b155a391846610e488206177b91efc29ef))
* **git:** handle force-delete, detached push and merge pulls ([1672d4c](https://github.com/beingbalveer/Vantage/commit/1672d4c8138fc0c4e8faaa851ae9b01f1a7df5e5))
* **icon:** size the rounded tile to the macOS icon grid ([c02014c](https://github.com/beingbalveer/Vantage/commit/c02014c8e763e9d9e31a3a1c76d59976745940e1))
* **lint:** clear main clippy dead-code and div_ceil errors ([7b18c81](https://github.com/beingbalveer/Vantage/commit/7b18c8125f7cf51c106fa1aca1a450771a4d7844))
* **platform:** route external actions through platform helpers ([fb4406a](https://github.com/beingbalveer/Vantage/commit/fb4406aadf3d216e9a48541ed16b4cf0d1fec2a2))
* **release:** staple the app bundle instead of the submission zip ([38c1479](https://github.com/beingbalveer/Vantage/commit/38c1479484ce76ac61d2a59ce481ad8eea123178))
* **release:** stop bypassing Gatekeeper in the cask ([02a3dd9](https://github.com/beingbalveer/Vantage/commit/02a3dd97c6bab558d34ed318de6e83cc8ebf3ce2))
* **state:** surface corrupt-state and save failures ([6be261c](https://github.com/beingbalveer/Vantage/commit/6be261c3d260c60dc68f4e23515af4d845126a95))
* **ui:** clip and scroll long text fields ([3f8f63c](https://github.com/beingbalveer/Vantage/commit/3f8f63c1d1341eb814fb1f905dfe569243d08be2))
* **ui:** discard stale commit and stash loads ([1ccd8e8](https://github.com/beingbalveer/Vantage/commit/1ccd8e8fcacef04406a8969133cd55e42fc7d2bd))
* **ui:** improve contrast, targets and labels ([a4b00f9](https://github.com/beingbalveer/Vantage/commit/a4b00f91b7fcc20fff73aa1f5a498bd170b86895))
* **ui:** keep branch actions in the context menu and move commit SHAs beside authors ([0ef7c63](https://github.com/beingbalveer/Vantage/commit/0ef7c63ebf6eb1d5d569cee6b9257e5e34df34fe))
* **ui:** keep the dashboard usable at minimum width ([b80314b](https://github.com/beingbalveer/Vantage/commit/b80314b1d708709dd4cda12652058f9ccbea7bf2))
* **ui:** keep Ungrouped reachable ([c61d847](https://github.com/beingbalveer/Vantage/commit/c61d84795f5f5305b2bc32b4bbceaed5bb4ca412))
* **ui:** make error toasts readable and copyable ([246e485](https://github.com/beingbalveer/Vantage/commit/246e4858b2628536d629dba5d7ffc891fe6b4fd8))
* **ui:** make reset confirmation match hard-reset behaviour ([da53cbc](https://github.com/beingbalveer/Vantage/commit/da53cbc5c24fbaf71f10310f5ad99293fb4d13f8))
* **ui:** mark local-only commits by SHA ([5fecdb2](https://github.com/beingbalveer/Vantage/commit/5fecdb224ab04419913de92bb18df59da5f77705))
* **ui:** pin branch prompts to their repository ([c6213cf](https://github.com/beingbalveer/Vantage/commit/c6213cf8bbc940756537c8e0782d5cd02a235a36))
* **ui:** preserve the running operation while rejecting a second ([f3329c7](https://github.com/beingbalveer/Vantage/commit/f3329c7b63f84e1cfb00bcb9d46f09fb40c585be))
* **ui:** raise default type scale and secondary-text contrast ([7473dcc](https://github.com/beingbalveer/Vantage/commit/7473dccbfc8758332726d6923dfb5895e21e9933))
* **ui:** scope commit composer state to repositories ([c2d4f69](https://github.com/beingbalveer/Vantage/commit/c2d4f6983089f5f3559324cee27f65ca0d17a405))
* **ui:** scope list keys and manage modal focus ([907e0ba](https://github.com/beingbalveer/Vantage/commit/907e0ba646d8f748947364f64d886f58bb735aab))
* **ui:** show git failures instead of empty views ([df7fee4](https://github.com/beingbalveer/Vantage/commit/df7fee4c31c4d8ceab324e8502bb5dee70eee283))
* **ui:** show only branch names in the branch list ([aa25951](https://github.com/beingbalveer/Vantage/commit/aa2595180f06edb8baff891259030e6300229d0a))
* **watcher:** detect external git metadata changes ([bc7d560](https://github.com/beingbalveer/Vantage/commit/bc7d560095a7d5c7d466ebbaff26dd286fdc2874))


### Performance

* **scan:** load repository details only when selected ([d285008](https://github.com/beingbalveer/Vantage/commit/d285008f806ec2887c1c82b718b328bc6835f5fd))
* **scan:** parallelize repository mapping and bound details ([de2b46c](https://github.com/beingbalveer/Vantage/commit/de2b46cb0e92eb1e2cdc3d61f4456d5d62337766))
* **state:** cache the persistence path ([d65b40e](https://github.com/beingbalveer/Vantage/commit/d65b40e890176e42e450de3cdf3582f1d344c5c3))
* **state:** debounce hot-path saves and cache persistence ([84a71fa](https://github.com/beingbalveer/Vantage/commit/84a71fab7d29f51ba457f4ce1f9ee8faa30a91c1))


### Refactoring

* remove dead engine and UI code ([b5b1dec](https://github.com/beingbalveer/Vantage/commit/b5b1dec2222906fbdd30f7a7743c09ed5623d809))
* split dialogs and inspector views into modules ([9e8a3c7](https://github.com/beingbalveer/Vantage/commit/9e8a3c777fcfc053462561b811d8a45dd4f2f12a))
* **ui:** dispatch context menus by typed action ([9331ab8](https://github.com/beingbalveer/Vantage/commit/9331ab8f51362dcba09f0b53c456dfe7d1062734))


### Documentation

* add bundled font licenses ([eb7bc77](https://github.com/beingbalveer/Vantage/commit/eb7bc77868c78a69c050e190099bbaf69a1df685))
* align architecture with the current app ([8b25f32](https://github.com/beingbalveer/Vantage/commit/8b25f323a4092659c106d3ec5a5fae7c2d7a6ed1))
* align README with actual write surface ([da1c454](https://github.com/beingbalveer/Vantage/commit/da1c454c7549e43b34e9c2a8c0cd72d44e54859f))
* all review branches integrated ([3e520a2](https://github.com/beingbalveer/Vantage/commit/3e520a24717f31ff6a1174ea6d4daedd223baf99))
* correct integrated test count ([9bf39b6](https://github.com/beingbalveer/Vantage/commit/9bf39b6c0fbd948a6d6b139947db0fd0a3425a8c))
* **perf:** add reproducible budgets and benchmark harness ([437c86a](https://github.com/beingbalveer/Vantage/commit/437c86a5b53dc1f19481f1e54d69b1a74700c45e))
* plan the GPUI upgrade ([085f9b8](https://github.com/beingbalveer/Vantage/commit/085f9b83c2e34dfb4ca05b670d77fe9433d551d0))
* record completed review branches and merge order ([e1621cf](https://github.com/beingbalveer/Vantage/commit/e1621cf2c6a17d6c29ff358c279499541454baf9))
* record final branch integration ([15f91cf](https://github.com/beingbalveer/Vantage/commit/15f91cf876368a9f81a9ae84b1cfb252e52f2fed))
* record final integrated branch set ([189cd55](https://github.com/beingbalveer/Vantage/commit/189cd5585ddb524edd97a8e6611f88dbd731db8b))
* record integrated safety merge set ([df24849](https://github.com/beingbalveer/Vantage/commit/df248491c430700f2da809a4e19473c3b0c9f240))
* record safety matrix commit hash ([fa8c3fc](https://github.com/beingbalveer/Vantage/commit/fa8c3fcd3332fad53c152429f3b3a8136b85d63e))
