# 离线对比测试

在当前仓库根目录执行以下命令。另一个目录中的上游 v0.2.0 保持原样，单独编译它的 TypeScript 服务。要从源码复测，需要 Git、Python 3、Node.js、Rust 及原生依赖的编译工具。

```bash
baseline=$(mktemp -d)
git clone --branch v0.2.0 --depth 1 https://github.com/allocnode/oh-my-sage.git "$baseline"
(cd "$baseline" && npm ci --ignore-scripts && npm run build:mcp)
cargo build --release --locked --example offline_workload
for trial in 1 2 3 4 5; do
  python3 -I tests/rehearsal/workload.py "$baseline/dist/mcp" target/release/examples/offline_workload
done
```

两端通过 stdio 从共有的 32 个工具中选取相同的六个。每轮预置 39 条规则，创建第 40 条，读取、局部修改、重新读取、跨规则查变量，最后删除新规则。脚本先执行一次预热，再统计 12 次，各项指标取 5 轮中位数。只传 Rust 程序路径也能单独测试。脚本没有向真实中枢发送请求的入口。

Linux x64，Node.js 26.15.1，Rust 1.99.1。原始数字按运行顺序排列。

| Runtime | ready_ms | median_ms | peak_rss_bytes |
| --- | --- | --- | --- |
| 0.2.0 TypeScript | 230.862, 141.847, 138.960, 143.122, 143.502 | 4.801, 4.923, 4.949, 4.881, 4.790 | 120446976, 124510208, 125149184, 122478592, 125071360 |
| 0.3.0 Rust | 8.751, 9.251, 9.199, 9.073, 9.013 | 8.629, 8.565, 8.780, 9.732, 8.524 | 24014848, 24928256, 24387584, 22937600, 24268800 |

## English

Run the commands above in a checkout of v0.3.0. They build the unmodified v0.2.0 TypeScript server separately and the Rust release example locally. The harness supplies 39 synthetic rules, creates a 40th, reads it, patches it, reads it again, checks variable usage across rules and deletes the new one. Each run discards one warm-up sequence before sampling 12 full sequences.

`ready_ms` includes process launch, MCP initialization and listing all tools (32 in the original comparison, 47 on the Preview 5 Rust service). `median_ms` covers all six calls in a sequence. Linux reports `VmHWM` as peak resident memory. Take each column’s median across five fresh processes. Rust persists recovery records. Results depend on storage and CPU. Neither harness uses a real hub, network or model. The numbers exclude the npm launcher, downloads, the web app and the user's assistant.

## Device lookup in 0.4.0

Run `npm ci --ignore-scripts` and `npm run build:mcp` in separate checkouts of v0.3.0 and v0.4.0. From the v0.4.0 checkout, run the same driver against each build, with a fresh Node process for each sample.

```sh
node tests/rehearsal/devices.mjs ../oh-my-sage-030/dist/mcp
node tests/rehearsal/devices.mjs dist/mcp
```

Windows x64, Node 26.12.1, three runs per version, in order A B B A A B. Each process starts with a synthetic inventory of 100 devices sharing one model with 16 properties across four services. The lookup returns the in-memory device details. Validation checks 500 output cards separately. Both operations discard five warm-ups, then measure 50 iterations. Each row reports the median of the three nearest-rank percentiles or counts. The fixture uses no physical devices, network, model API or wall-clock gateway delays.

| TypeScript | Lookup P50 / P95, ms | Validate P50 / P95, ms | Peak RSS, KiB | One summary, UTF-8 bytes | Cold missing-ID list calls |
| --- | --- | --- | ---: | ---: | ---: |
| 0.3.0 | 3.729 / 6.221 | 0.119 / 0.220 | 106004 | 2342 | 2 |
| 0.4.0 | 0.038 / 0.097 | 0.118 / 0.284 | 78556 | 2469 | 1 |

The main difference is sharing immutable definitions instead of copying a full model per device. The validation P95 increased by 0.064 ms in this sample. The installed client still has to serialize and transport results. These are CPU-side measurements of a repeated-model workload, not end-to-end latency or a Rust comparison.
