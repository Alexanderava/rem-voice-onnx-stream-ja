# 常驻 sidecar 协议（`bin/gpt_sovits_serve`）

一次加载模型，之后持续服务请求。用于 App 边合成边播放。

## 为什么用 sidecar

一次性 CLI（`gpt_sovits_demo`）每次都要重启进程、重载模型，那 1.8–3 秒省不掉。
sidecar 把模型常驻内存，**后续每次请求只剩合成时间**。实测（M2 Max）：

| 场景 | 首块 PCM |
|---|---|
| 冷启动 ready（只发生一次） | ~1.8 s |
| 第 1 句 | 399 ms |
| 第 2 句 | 331 ms |
| 长句（20 字） | 504 ms |

## 启动

```bash
./bin/gpt_sovits_serve \
  --model-path . \
  --ref-audio ref.wav \
  --ref-text "$(cat ref.txt)" \
  --ref-lang ja \
  --block-tokens 8 \
  --seed 42
```

- `--ref-audio` / `--ref-text` 只在启动时加载一次，之后所有请求共用
- 日志走 **stderr**；stdout 是纯二进制帧，不要往里打印任何东西

## 请求格式（stdin，每行一个 JSON）

```json
{"id":1,"text":"レムは、二二くんが大好きです。","lang":"ja"}
{"id":2,"text":"おかえりなさい。","lang":"ja","block_tokens":8}
```

- `id`：自增 u32，客户端自己维护
- `lang`：本包只装了日语前端，请固定传 `ja`；`zh` / `en` / `auto` / `yue` 会读音错误
- `block_tokens`：可选，覆盖启动时的默认块长；有效范围 **8–128**，小于 8 会返回 error（不要传 4）

## 帧格式（stdout，小端）

```
magic "RMP1"(4) | kind(1) | req_id(u32) | payload_len(u32) | payload
```

| kind | 含义 | payload |
|---|---|---|
| 1 | ready | JSON `{"sample_rate":32000,"channels":1,"bits":32}` |
| 2 | audio | raw **f32le** 交织 PCM（32 kHz 单声道） |
| 3 | done | JSON `{"id":..,"chunks":..,"first_ms":..,"audio_ms":..,"rtf":..}` |
| 4 | error | UTF-8 错误文本 |

## 取消

发一个新 `id` 的请求即取消正在合成的那条：旧请求的后续 PCM 不再输出，也不会补发 done。
**进程不退出、模型不重载**——这正是 App 里「新回复覆盖旧回复」需要的行为。

## 最小 Python 客户端

```python
import json, struct, subprocess

p = subprocess.Popen(
    ["./bin/gpt_sovits_serve", "--model-path", ".", "--ref-audio", "ref.wav",
     "--ref-text", open("ref.txt").read().strip(), "--ref-lang", "ja"],
    stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=None,  # stderr 交给终端/日志
)

def read_exact(n):
    buf = b""
    while len(buf) < n:
        part = p.stdout.read(n - len(buf))
        if not part:
            raise EOFError
        buf += part
    return buf

def read_frame():
    head = read_exact(13)
    kind = head[4]
    rid = struct.unpack("<I", head[5:9])[0]
    ln = struct.unpack("<I", head[9:13])[0]
    return kind, rid, read_exact(ln) if ln else b""

kind, rid, payload = read_frame()          # ready
assert kind == 1

p.stdin.write((json.dumps({"id": 1, "text": "レムは、二二くんが大好きです。",
                           "lang": "ja"}, ensure_ascii=False) + "\n").encode())
p.stdin.flush()

while True:
    kind, rid, payload = read_frame()
    if kind == 2:
        pcm_f32 = payload                        # 直接喂 AVAudioPlayerNode / sounddevice
    elif kind == 3:
        break
```

## App 侧建议（macOS）

1. App 启动时拉起 `gpt_sovits_serve`，二进制放 `Contents/MacOS/`
2. 读到 kind=1 才认为就绪
3. `AVAudioEngine` + `AVAudioPlayerNode`：每收到一块 PCM 就 `scheduleBuffer`，
   维护 100–200 ms 预缓冲，避免块边界卡顿
4. 采样率固定 32 kHz；若播放链路是 44.1/48 kHz，用 `AVAudioConverter` 转
5. 新回复直接发新 `id`，旧结果丢弃——**不要杀进程**
6. sidecar 的 stderr 接到日志文件，方便排查
