# 来源与使用限制

本包是个人研究项目，**不是商业化语音服务**。

## 代码

- `gpt-sovits-onnx-rs`：MIT License，Copyright (c) 2025 null-define  
  https://github.com/bailu-dev/gpt-sovits-onnx-rs
- `GPT-SoVITS`：MIT License，Copyright (c) 2024 RVC-Boss  
  https://github.com/RVC-Boss/GPT-SoVITS

包内的 `gpt_sovits_demo` / `gpt_sovits_serve` 是基于上述项目构建的 macOS arm64 二进制。

## 语音模型

- 蕾姆（Rem）音色权重来自个人训练的 GPT-SoVITS v2 模型，仅用于**个人研究 / 非商用**。
- 本包不提供商业使用授权。不得将模型、合成音频或本包整体用于付费产品、商业服务、广告、公开演出或其他盈利场景。
- 角色「蕾姆 / Rem」及相关设定的权利归其原作者、出版社、动画制作委员会等权利方所有；本包与权利方无关联，也不代表其授权。

## 参考音频与数据

- `ref.wav` 为个人制作的参考音，仅用于本包内 GPT-SoVITS 推理。
- `g2p_ja/` 为日语分词/发音词典，来源与许可证见 `scripts/prepare_japanese_dictionary.sh` 中的下载地址。

## 再分发

允许原样再分发本包用于个人研究，但必须保留本 `NOTICE.md`、`README.md` 及来源链接；不得单独售卖模型权重或合成音频。商业使用请自行联系相关权利方取得授权。

## 免责声明

本包按“现状”提供，不保证合成质量、稳定性或特定用途适用性。使用本包产生的任何后果由使用者自行承担。
