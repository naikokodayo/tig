# Tig macOS 终端迁移计划

以固定的上游源码为基准，按实施计划完成原型实验、迁移与发布验收。

- [架构与行为契约](architecture.md)记录终端所有权、NSH 接入及安全边界。
- [任务与验收门](tasks.md)可按依赖领取，包含可复查的原型实验。
- [P01 性能基线](p01-baseline.md)记录同机 C 与旧 Rust 的 PTY 运行和复跑方法。
- [P02 终端原型](p02-prototype.md)记录 Rust 1.97 锁图、终端验收和可复用产物。
- [P03 采用决定](p03-decision.md)记录三方性能、10 万提交实测和采用门结论。
- [P04 优化后复跑](p04-retest.md)用相同夹具和三方动作复验流式历史，并给出冻结及同轮配对预算。
- [冻结证据](evidence/README.md)给出原始样本归档的解包及校验命令。
- [上游模块清点](upstream.md)将源文件、头文件、兼容代码、测试及手册映射到任务。

上游基线为 `jonas/tig` 的 `master` 提交 `d0e095978f15f90f273cb3dc7c496d65d290afe6`，建立计划时与只读查询的上游分支头一致。保留 C 实现及原始测试作为可执行差分基准。[上游固定提交](https://github.com/jonas/tig/tree/d0e095978f15f90f273cb3dc7c496d65d290afe6)

旧 Rust 对照取 `naikokodayo/tig` 的 `main` 提交 `4508bc0f8ea07ba7c6a38277774589f17bb90c87`。其清单声明入口 `rust/main.rs`、库 `rust/lib.rs`、Rust 1.81 和 GPL-2.0-or-later。它用于调查既有兼容难点和进行三方性能对照。差异以指定 C 基线裁定，旧分支仅作证据与性能参照。[旧 Rust 固定清单](https://github.com/naikokodayo/tig/blob/4508bc0f8ea07ba7c6a38277774589f17bb90c87/Cargo.toml)

范围覆盖终端 CLI/TUI、管道 pager、键盘分栏、只读视图、Git 写入、配置和终端兼容、独立二进制与手册。唯一交付平台为 macOS，首验 `aarch64-apple-darwin`。Intel、最低 macOS 版本及最低 Git 版本待工具链和实机验收。GPUI、AppKit、桌面应用包和其他操作系统均在范围外。
