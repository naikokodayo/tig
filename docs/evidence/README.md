# 冻结验收证据

P01–P04 的六份原始证据各自归档为标准 `tar.xz`，解包路径与 gzip 版本相同。归档中相似的样本文件相邻存放，以提高压缩率。每份归档都可单独下载及解包。逐一比对了 40,704 个解包文件的路径、SHA-256、权限和修改时间。

从仓库根目录独立提取一份证据。

```sh
evidence=docs/evidence/p03-arm64
scratch=$(mktemp -d)
(cd "$evidence" && shasum -a 256 -c SHA256SUMS)
tar -xf "$evidence/run.tar.xz" -C "$scratch"
```

各目录的 `ORIGINAL-SHA256SUMS` 保留原始校验清单。核对旧 gzip 容器时，可读取固定 v0.2.0 Git 对象中的同名文件。逐文件内容哈希仍在各证据包中。

```sh
git show b9da5e950e1af813b770bb3c71b8f92836b984d2:docs/evidence/p03-arm64/run.tar.gz |
  shasum -a 256
```

[P03 摘要及验收门的离线复算](../p03-decision.md#rust-编排等价性验证) · [P04 配对验收的离线复算](../l01-performance-retest.md)
