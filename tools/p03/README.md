# P03 大历史与长 diff 夹具

从项目根目录执行。需要 Rust 和支持 `git init --object-format=sha1` 的 Git，复跑时使用下文记录的工具版本。目标目录必须是新路径，脚本会检出 `main` 并打印可保存的验证证据。

```bash
set -e -o pipefail
scratch=$(mktemp -d)
rustc -D warnings -O tools/p03/large-fixture.rs -o "$scratch/large-fixture"

for count in 4 1003 2048; do
    bash tools/p03/run-large-fixture.sh "$scratch/large-fixture" "$scratch/repo-$count" "$count" |
        tee "$scratch/fixture-$count.txt"
done
bash tools/p03/run-large-fixture.sh "$scratch/large-fixture" "$scratch/repeat" 2048 |
    tee "$scratch/repeat.txt"
cmp "$scratch/fixture-2048.txt" "$scratch/repeat.txt"
git -C "$scratch/repo-2048" fsck --full
test -z "$(git -C "$scratch/repo-2048" status --porcelain)"
```

正式验收时省略提交数，使用默认的 100,000 提交。脚本预期验出 100 个双父合并及 4,096 行新增 diff。

```bash
bash tools/p03/run-large-fixture.sh "$scratch/large-fixture" "$scratch/large" |
    tee "$scratch/fixture-100000.txt"
```

版本 `p03-large-fixture-v1` 固定 SHA-1 对象格式、作者、UTC 起始时间 `1700000000` 和内容种子 `0x6a09e667f3bcc909`。每个提交的时间递增一秒。第 4、1004、2004 等提交将侧支合入主线。尾组若缺合并提交，则继续在主线上生成，确保所有提交均可从 `HEAD` 到达。末次提交新增 `long-diff.txt`。用 `git diff HEAD^1 HEAD -- long-diff.txt` 查看长 diff，四提交样本的末次提交也是合并。

脚本通过管道将 Rust 生成的历史交给 Git fast-import，并检查主线可达提交数、双父合并数和长 diff 的增删行数。证据中的 HEAD 标识整段历史，blob ID 标识长 diff 内容。失败后保留目标目录以供诊断，复跑请使用新路径。

## 小样本证据

Apple Silicon `arm64`，macOS 26.6（25G5057c），Git 2.50.1（Apple Git-155），Rust 1.81.0（eeb90cda1）。

```text
commits  merges  added  deleted  HEAD                                      long_diff_blob
4        1       4096   0        8bfffa4e4c2e52ec252749491563aaf50ff36842  4f3f07671062508c5673ba5729ac9f3ffaa814e8
1003     1       4096   0        303580aef62858bd6daaab467af231ac49d209e0  6350dcdc5eaa0543165fbef1714bf6d615919cfb
2048     3       4096   0        082b39962bb98b637963306ddb1de198283a3228  c7ac40aac80f5e3bcbfcacb2e0c11ed4c7b08259
```

两次 2,048 提交的输出一致，`git fsck --full` 通过且工作树干净。已检查三提交输入和已存在的目标目录均被拒绝。并行开发阶段的实测上限为 2,048 提交。默认规模导入及三方正式性能基准留待 P03 验收。
