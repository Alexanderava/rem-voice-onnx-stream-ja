# 蕾姆音色 · 日语流式 ONNX 语音包

> 基于 GPT-SoVITS v2 蕾姆权重 + [gpt-sovits-onnx-rs](https://github.com/bailu-dev/gpt-sovits-onnx-rs) 流式导出。
> **仅限个人研究 / 非商用，版权声明见原仓库 `rem-voice-onnx/LICENSE`。**

## 实测性能（M2 Max，CPU）

| 指标 | 原整段包 | 本流式包 |
|---|---|---|
| 首音延迟（TTFA） | 3.0–4.1 s | **约 0.46–0.65 s** |
| 包体 | 2.3 GB | **761 MB** |
| RTF | — | 0.53–0.96 |
| 流式输出 | 否 | 是（每 8 token 一块 PCM） |

## 目录内容

```
rem-voice-onnx-stream-ja/
├── vits.onnx              ★ 流式 VITS（多了 stream_start_frame 输入）
├── t2s_encoder.onnx       GPT 编码器
├── t2s_fs_decoder.onnx    GPT 一阶段解码（INT8 量化）
├── t2s_s_decoder.onnx     GPT 二阶段解码（INT8 量化）
├── ssl.onnx               HuBERT 特征提取（360 MB）
├── bert.onnx              占位（日语不用 BERT，仅满足加载器签名）
├── g2pW.onnx              占位（日语不用中文多音字模型）
├── g2p_en/                占位（日语不用英文 G2P）
├── g2p_ja/                日语 Lindera 词典（76 MB，日语前端必需）
├── ref.wav / ref.txt      参考音及逐字转录
├── bin/
│   ├── gpt_sovits_demo    一次性合成（写 WAV）
│   └── gpt_sovits_serve   ★ 常驻 sidecar（边合成边吐 PCM，见 SIDECAR.md）
├── scripts/               源码与词典安装脚本
├── SIDECAR.md             常驻服务协议（App 集成看这个）
└── 试听样例_流式.wav       实测合成样例
```

> 占位文件只有几 KB，是为了让 Rust 加载器通过初始化；**日语合成不会调用它们**。
> 因此本包只能合成日语（含日文词典能处理的汉字混写），中英文会得不到正确读音。

## 两种用法

| 场景 | 用哪个 | 首音 |
|---|---|---|
| 一次性合成一段音频 | `bin/gpt_sovits_demo` | 合成完整句后写文件 |
| 边合成边播放（App / 实时对话） | `bin/gpt_sovits_serve` | **331–504 ms**（模型常驻） |

sidecar 的协议、帧格式和 App 集成建议见 [SIDECAR.md](SIDECAR.md)。

## 用法（一次性合成，开箱即用）

包内已带编译好的 arm64 推理器 `bin/gpt_sovits_demo`，直接跑：

```bash
cd rem-voice-onnx-stream-ja          # 解压 / clone 后的目录

./bin/gpt_sovits_demo \
  --model-path . --stream --block-tokens 8 --seed 42 \
  --ref-audio ref.wav --ref-text "$(cat ref.txt)" \
  --text "レムは、二二くんが大好きです。" \
  --output out.wav
```

首次从 GitHub clone 后先拉 LFS 大文件：`git lfs install && git lfs pull`。

> 二进制为 macOS arm64 构建（Apple Silicon）。Intel Mac / Linux / Windows 需自行从
> `gpt-sovits-onnx-rs` 源码 `cargo build --release --example gpt_sovits_demo` 重新编译。

关键参数：
- `--stream`：开启流式（逐块交付 PCM）；去掉则整段合成
- `--block-tokens 8`：首块 8 个语义 token（约 0.32 秒音频），越小首音越快但拼接开销越大
- `--ref-text`：必须与参考音逐字对应
- `--seed`：固定采样随机种子（注意：同 seed 下仍有轻微采样抖动，属正常）

## 制作过程（供复现）

1. 上游 `RVC-Boss/GPT-SoVITS` ref `04a44eb` + onnx-rs 补丁
2. `export_onnx_v2.py --version v2` 导出六张图（bert/ssl/t2s×3/vits）
3. `optimize_aio.py --profile compact` 量化 T2S 到 INT8（2.2 GB → 846 MB）
4. `vits_dynamic.py --split-reference-dir` + `vits_streaming.py` 生成流式 VITS
5. `validate_bundle.py --expect-streaming` 校验通过
6. 日语专用瘦身：bert/g2pW/g2p_en 换占位（日语前端不调用），846 MB → 761 MB

## 已知限制

- 流式拼接按 token 块交付，块边界可能有轻微韵律不连续（默认重叠 2 token 缓解）
- 长句（上百秒）可能出现重复/漏读，建议按自然句提交
- 相同 seed 仍有采样随机性（GPT-SoVITS 的 top_k/top_p 采样），波形不会逐样本一致，但音色稳定
- `-int8` 量化的 T2S 图在极少数文本上可能有轻微发音偏差；如需最高精度，保留 `onnx/rem_v2/` 原始 FP32 图
