# si104 CLI（Rust）

UTools-SI104 的命令行调试工具。每条命令打开设备、执行一次操作、关闭；不带参数启动则进入交互 shell。

行为与 MCP server（`mcp_server/server.py`）一致，关键语义都从它移植。

## 构建与分发

```bat
cd cli
cargo build --release
copy ..\sdk\runtime\windows-x64\bin\*.dll target\release\
```

产物是 `target\release\si104.exe`。分发时把三个文件放在同一目录：

```
si104.exe
si104_sdk.dll
libusb-1.0.dll
```

厂商只提供动态库，所以 exe 无法做成单文件。目标机器还需要 Microsoft Visual C++ 2015-2022 Redistributable (x64)：`si104_sdk.dll` 依赖 `MSVCP140.dll`、`VCRUNTIME140.dll`、`VCRUNTIME140_1.dll`，这是厂商 DLL 自带的依赖。

### macOS（Apple Silicon）

```bash
cd cli
cargo build --release
cp ../runtime/macos-arm64/libsi104_sdk*.dylib target/release/
export SI104_LIBUSB="$PWD/../runtime/macos-arm64/libusb-1.0.dylib"
./target/release/si104
```

`build.rs` 在 macOS 目标上把 `@executable_path` 写进了 rpath，可执行文件旁边有 `libsi104_sdk.1.dylib` 和 `libsi104_sdk.1.0.5.dylib`（都在仓库的 `runtime/macos-arm64/`）就能加载 SDK，不需要 `DYLD_LIBRARY_PATH`。`SI104_LIBUSB` 目前还得给：SDK 按名字 `libusb-1.0.so.0` 找 libusb，mac 上没有这个名字，要用它指向 `libusb-1.0.dylib`。分发时把 `si104`、两个 SDK 库和 `libusb-1.0.dylib` 放在同一目录，`SI104_LIBUSB` 指向后者。`cargo test --release` 的测试程序也要加载 SDK 库，所以两个 `libsi104_sdk*.dylib` 还要再复制一份到 `target/release/deps/`。

## 交互 shell

双击 `si104.exe`，或不带参数运行，进入交互 shell：

```
SI104 iic 0 M> scan
found=1  addresses=0x45
0x45 (0x8A W) (0x8B R)
SI104 iic 0 M> addr 0x45
addr = 0x45
SI104 iic 0 M @0x45> read 0x20 4
data_hex=11223344  size=4
  0020  11 22 33 44                                      |."3D|
SI104 iic 0 M @0x45> write 0x20 aabbccdd
written_bytes=4
SI104 iic 0 M @0x45> rate 400k
rate = 400 kHz
SI104 iic 0 M @0x45 400 kHz> read 0x20 1
data_hex=aa  size=1
```

把另一个通道配成从机后，切到它的提示符带 `S`，复位后又变回 `M`：

```
SI104 iic 0 M @0x45 400 kHz> channel 2
channel = 2
SI104 iic 2 M @0x45 400 kHz> slave --action configure --addr 0x50

I2C channel 2
-------------
Role              slave
Initialized       yes
Address width     7-bit
Speed             100 kHz
Address           0x50
Timeout           1000 ms
Transactions      5379 (3494 errors)
Logic mode        raw
Register width    8 bits
Register pointer  0x00
Mailbox RX        0 bytes
Mailbox TX        0 bytes
Events            0 pending, 0 dropped
Errors include NACKs: each address that does not acknowledge during a scan adds one.
SI104 iic 2 S @0x45 400 kHz> recover --action reset
ch2 reset
SI104 iic 2 M @0x45 400 kHz>
```

- **启动标识**：交互 shell 启动时显示一行 `SI104 CLI  USB-to-I2C/SPI Adapter Debug Shell`，下面是会话摘要；不影响单条命令输出。
- **行编辑**：↑ ↓ 翻历史，Ctrl+R 搜索历史，Ctrl+A / E 跳到行首行尾，Ctrl+C 取消当前行。
- **Tab 补全**：子命令和 `--选项`。带值的选项补成 `--channel=`，再按一次 Tab 列出取值。`--channel`、`--action`、`--slave-mode`、`--mode`，以及 `spitx` 的 `--bits`，这类固定取值可以补全（`spi` 的 `--bits` 允许 1..32，不列取值）。补全内容直接读自命令定义，和 `--help` 不会不一致；`profile ` 之后列出配置文件里的 profile 名；`addr ` 和 `--address=` 之后列出最近一次 `scan` 扫到的地址；`sleep ` 和 `watch --interval` 之后列出几种时长写法，`watch ` 之后列出它能重复的命令。
- **灰字提示**：输入命令的前几个字母时，后面灰字显示唯一匹配的剩余部分，按 End 或 → 补全。命令名后打一个空格，灰字显示这条命令的作用和必填选项，例如 `slave ` 后面是它的作用和 `required: --action`。
- **语法高亮**：完整的命令名加粗绿色，存在的选项青色，拼错的命令或选项红色。还在输入中的前缀不染色。
- **提示符**：`SI104 iic <通道>` 开头。后面依次是：主从标志 `M` / `S`（进入 shell，以及切换适配器或通道、执行 `slave` / `recover` 命令后查询角色；查不到就不显示）；会话适配器序列号末四位 `(21F0)`（来自 `--serial`、`SI104_SERIAL` 或配置文件）；目标地址 `@0x45`；速率不是 100 kHz 时显示当前速率。
- **启动摘要**：显示配置文件、profile、连接目标、I2C 默认值和操作日志的路径；`Channels` 一行是四个通道各自是主机还是从机（`2 slave 0x42`），`VCC` 一行是上拉供电开没开、多少毫伏；适配器列表只显示序列号末四位。用 `list` 查看完整序列号。
- **输入不是终端时没有提示符**：例如 `echo scan | si104`，或在 Git Bash 的 mintty 窗口里直接运行 `si104.exe`（原生程序在那里拿不到控制台，stdin 是管道）。这时没有提示符、不回显、没有补全和历史，启动摘要的最后一行会说明这一点，每条出错的命令后面带 `(exit code N)`。要交互使用，请在 cmd、PowerShell 或 Windows Terminal 里运行。
- **shell 专有的词**（`help` 里把 `channel`、`rate`、`addr` 列在 I2C 一组，其余列在 Shell 一组）：
  - `channel [0-3]`：`channel 2` 切换到指定通道；单独 `channel` 显示当前通道。之后不带 `--channel` 的命令都作用于它。
  - `rate [RATE]`：单独 `rate` 显示速率；`rate 100000` 或 `rate 400k` 设置速率。`100k`、`400k`、`1m` 对应固件预设，纯数字按 Hz 算，其它 10 kHz～1 MHz 的值走自定义模式。命令里显式指定的 `--rate` / `--mode` / `--bus-hz` 仍优先。
  - `addr [ADDRESS]`：单独 `addr` 显示地址；`addr 0x45` 设置目标器件地址。这是器件地址，不是寄存器地址，寄存器地址跟在 `read` / `write` 后面。设置之后，不带 `--address` 的 `i2c`、`read`、`write` 都作用于它。
  - `adapter`：列出当前适配器和可用设备；`adapter 1` 按列表编号选择，`adapter <完整序列号>` 精确选择，`adapter <末四位>` 按屏幕上显示的 `...21F0` 这样的尾巴选择（只有一台匹配时才生效），`adapter auto` 恢复自动选择。选中后会话保存该设备序列号，USB 枚举顺序变化不会改变目标。
  - `profile [NAME|none]`：显示或切换会话 profile，名字来自 `si104.toml` 的 `[profiles.<name>]`。不带参数时列出全部 profile 和各自解析出的通道、速率、适配器；`profile none` 回到 profile 之外的默认配置。手动选过的适配器优先：启动时带了 `--serial` / `SI104_SERIAL`，或在 shell 里用 `adapter` 选过（含 `adapter auto`），之后切换 profile 只改通道和速率，并提示适配器被保留。
  - `read REG [SIZE]`：读目标器件的寄存器，等同于 `read --reg REG --size SIZE`，`SIZE` 省略时为 1；后面可接 `--address`、`--rate` 等选项。
  - `write REG DATA`：写目标器件的寄存器，等同于 `write --reg REG --data DATA`；后面可接 `--address`、`--rate` 等选项。
  - `log [on|off|open]`：单独 `log` 显示日志文件的路径；`log off` 暂停记录，`log on` 恢复，`log open` 用系统默认程序打开日志文件。
  - `source FILE`：在当前会话里执行一个脚本文件，见「脚本」。
  - `sleep DURATION`：等待，例如 `sleep 200ms`、`sleep 1s`、`sleep 1.5s`。
  - `clear`：清屏。
  - `help`：按用途分组显示命令；`help quickstart` 查看常用操作示例；`help scan` 查看该命令的完整参数帮助。
  - `exit`（或 `quit`、`q`）：退出。

命令出错时 shell 继续运行，无论是设备出错、参数写错、命令拼错，还是 `read` 没设 `addr` 这类被拒绝的行。输入来自管道（脚本用法）时，每条出错的命令后面在标准错误上打一行 `(exit code N)`，给脚本读；在终端里交互使用时没有这一行，错误信息本身已经说明了问题。输入历史保存在 `%LOCALAPPDATA%\utools\si104\data\history`，下次打开 shell 时 ↑ 键能翻到之前敲过的命令；多个 shell 会话会追加各自的新命令，保存失败时会提示。敲过的每条命令和它的结果还会写进操作日志，见「操作日志」。两者都可以用 `si104 --no-log` 关掉。用管道把命令喂给 shell（脚本用法）时不保存输入历史，操作日志写进当天的文件，见「操作日志」。

`--profile` 在启动 shell 时生效；在 shell 里写到命令后面（如 `scan --profile lab`）会提示改用 `profile NAME` 切换当前会话。只输入 `--serial X` 而不带命令时不会改变会话，只提示给出一条命令。`comp` 是给外部终端用的，在 shell 里输入它只提示到外部运行，不会把脚本刷进会话。

## 脚本（`--script`、`source`、`sleep`）

把 shell 里的命令一行一条写进文件，就是脚本：

```bat
si104 --script init.si104
```

```
# init.si104：把回环台架的另一端配成从机，再从这一端读它
channel 2
slave configure 0x42
slave write cafebabe
channel 0
addr 0x42
sleep 200ms
scan
read 0x20 4
```

- **一行一条**：每行就是交互 shell 里的一条命令，`channel`、`addr`、`read REG SIZE`、`slave configure ADDR` 这些短写法都能用。空行和 `#` 开头的整行是注释；Windows 的 CRLF 换行和记事本加的 UTF-8 BOM 都认。
- **出错即停**：任何一行失败，文件就停在这一行，标准错误上给出 `文件:行号`，进程以那一行的退出码结束（1 设备错误，2 参数错误）。每一行都成功时退出码是 0，批处理里可以用 `&&` 把几个脚本串起来。

```
error: invalid argument: --address is required (in the interactive shell, `addr 0x45` sets a default)
init.si104:7: stopped at `read 0x20 4` (exit code 2)
```

- **shell 里 `source FILE`**：在当前会话里执行文件，文件对 `channel`、`addr`、`rate` 的改动在文件跑完后保留。脚本不能再 `source` 别的脚本。文件里的 `exit` 只结束这个文件，不退出 shell；`clear` 在文件里不起作用。
- **`sleep DURATION`**：必须带单位。`sleep 5` 会报错，因为看不出是 5 毫秒还是 5 秒。它是 shell 里的词，单发命令没有它。
- **Ctrl+C**：中断正在跑的那一行。`sleep` 和 `watch` 立刻停下，这一行的退出码是 130，脚本随之停止；交互 shell 回到提示符，不会退出。正在进行的 USB 事务会先做完，所以 Ctrl+C 在两条命令之间生效。
- **操作日志**：文件里的每一行各记一条，`source` 自己那一行记在它们后面，耗时是整个文件的总和。`si104 --script` 按自动化对待：日志写进当天的文件（`si104-20261204.log`），不保存输入历史，`--no-log` 可以关掉。
- **现成的脚本素材**：输入历史文件逐行保存了敲过的每条命令，复制一份、删掉不要的行就是一个脚本。

## `watch`：盯着一个值

重复一条只读命令，有变化才打印一行，变化的字节加粗黄色：

```
SI104 iic 0 M @0x45> watch read 0x20 4 --interval 200ms
every 200ms; Ctrl+C stops
00:38:11.590  data_hex=11223344  size=4
00:38:12.330  data_hex=1122aa44  size=4
00:38:12.851  data_hex=1122aabb  size=4
samples=30  changes=2  errors=0  duration=3.1s
```

在终端里，最新的一次采样另占一行原地刷新，后面带 `samples=`、`changes=`、`errors=` 计数，寄存器不变时也看得出它在跑。这一行最长 79 列，放不下时用 `...` 截断，完整数据在上面的变化记录里。输出重定向或设置了 `NO_COLOR` 时没有这一行。

- **能盯的命令**：`read`、`scan`、`vcc`（只读）、`spist`、带 `--rx` 且不带 `--tx` 的 `i2c` 和 `spi`、`slave` 的 `read` 和 `pop`。写类的会被拒绝，重复写会反复冲击器件：`write`、`raw`、`vcc --on`、`slave write`，以及带 `--tx` 的 `i2c` / `spi`，哪怕 `--tx` 只是一个寄存器指针字节。要盯一个寄存器用 `watch read`。
- **`--interval DURATION`** 是两次采样之间的间隔，默认 500ms；**`--count N`** 是采样 N 次后退出。两个写在命令前后都可以，`watch --interval 1s scan` 和 `watch scan --interval 1s` 等价。
- **什么算变化**：和上一次采样逐字段比较，`*_hex` 字段按字节标出来。`measured` 和 `adc`（电压的 ADC 读数会抖）、`transactions` 和 `events`（每次传输都在涨的计数）不算，所以 `watch vcc` 只在 Output、Persisted 这类状态变了时才打印。
- **出错不中止**：采样出错时打印一次（红色）并继续，连续相同的错误不重复打印，只在原地刷新的那行里累加 `errors=`。有过出错的 `watch` 退出码是 1。参数错误（退出码 2）重试也不会变，所以立即退出。
- **Ctrl+C** 在两次采样之间生效，`watch` 打印汇总后以 130 退出。
- **`--json`**：每次变化输出一个对象（多一个 `time` 字段），结束时输出一个汇总对象，没有原地刷新的那行。
- **每次采样都是一条完整的命令**：打开适配器、检查通道角色、配置、传输、关闭，和单发命令一样，所以「主机命令不碰从机通道」这些保护同样生效。采样率上限大约每秒 20 到 30 次。`watch scan` 每次都扫整个范围，适配器里「无人应答」的错误计数会随之增长。
- **日志和 profile 的选项写在 `watch` 前面**：`watch` 后面的内容都属于被重复的那条命令，所以是 `si104 --log-file run.log watch read ...`。操作日志里 `watch` 这一行记下每次变化的结果和最后的汇总，不记每一次采样。

## 单发命令

```bat
si104 list
si104 vcc
si104 scan --channel 0
si104 scan --rate 400k
si104 read --address 0x45 --reg 0x20 --size 4
si104 write --address 0x45 --reg 0x20 --data 11223344
si104 i2c --address 0x45 --tx 20 --rx 2 --rate 400k
si104 spi --tx a55ac35c --rx 4
si104 spi --tx 00ff --rx 2 --hz 10M --bits 16
si104 slave --channel 2 --action write --addr 0x42 --data cafebabe
```

每条子命令的 `--help` 末尾也带可复制的例子。

生成外部终端的补全脚本：

```bat
si104 comp powershell > si104.ps1
si104 comp bash > si104.bash
```

## 命令

| 命令 | 作用 | 主要选项 |
|---|---|---|
| `comp` | 为 Bash、Elvish、Fish、PowerShell 或 Zsh 生成补全脚本 | shell 名称 |
| `config` | 查看当前生效的配置和 I2C 默认值，不连接适配器 | `--profile`（全局选项，前后皆可） |
| `list` | 列出 USB 上的适配器 | |
| `info` | 默认输出识别结果和一行总览（各通道主从、上拉供电）；`--verbose` 输出完整诊断 | `--channel`、`--verbose` |
| `vcc` | 读共享 VCC 供电状态；用 `--on` 或 `--off` 设置并回读，`--persist` 必须与其中一个同用 | `--channel`、`--on`、`--off`、`--persist` |
| `i2c` | I2C 主机事务：写，再 repeated START 读 | `--channel`、`--address`、`--tx`、`--rx`、`--rate`、`--mode`、`--bus-hz`、`--timeout`、`--addr10`、`--vcc-mon` |
| `scan` | 探测 7-bit 地址，列出应答的 | `--channel`、`--first`、`--last`、`--rate`、`--mode`、`--bus-hz` |
| `read` | 寄存器读：指针相位 + 读 | `--channel`、`--address`、`--addr10`、`--reg`、`--size`、`--reg16`、`--rate`、`--mode`、`--bus-hz`、`--timeout` |
| `write` | 寄存器写：指针相位 + 数据 | `--channel`、`--address`、`--addr10`、`--reg`、`--data`、`--reg16`、`--rate`、`--mode`、`--bus-hz`、`--timeout` |
| `slave` | 从机通道：配置后读写缓冲 | `--channel`、`--action read\|write\|push\|pop\|configure`、`--addr`、`--slave-mode raw\|mailbox\|register`（也接受 0/1/2）、`--size`、`--data`、`--reg16`、`--data16`、`--big-endian`、`--rate`、`--mode`、`--bus-hz`、`--timeout` |
| `recover` | 中止或复位通道（复位清配置） | `--channel`、`--action abort\|reset` |
| `spi` | SPI 全双工传输 | `--tx`、`--rx`、`--hz`、`--bits`、`--cpol`、`--cpha`、`--lsb`、`--cs-high`、`--timeout` |
| `spitx` | 只发送数据字，不回读；超过 504 字节时分块上传 | `--tx`、`--bits 8/16/32`、`--hz`、`--cpol`、`--cpha`、`--lsb`、`--cs-high`、`--timeout` |
| `spist` | 长发送状态 | |
| `spistop` | 取消长发送或进行中的传输 | |
| `raw` | 厂商请求透传 | `--interface`、`--command`、`--payload` |
| `watch` | 重复一条只读命令，有变化才打印一行 | `--interval`、`--count`，后面跟被重复的命令 |

所有命令都接受 `--serial` 指定适配器，也读环境变量 `SI104_SERIAL` 和配置文件，都没有时用找到的第一台。优先级：`--serial` > `SI104_SERIAL` > 配置文件。操作日志的三个开关 `--log`、`--log-file <FILE>`、`--no-log` 也是全局的，见「操作日志」；`--json` 同样是全局的，见「JSON 输出」。

- **速率**：`--rate 400k`、`--rate 1M`、`--rate 250k` 直接写速率，100k / 400k / 1M 用固件预设，其它 10 kHz–1 MHz 的整数速率走自定义模式。也可以用 `--mode`（0 = 100k、1 = 400k、2 = 1M、3 = 自定义）加 `--bus-hz`，两者不能和 `--rate` 同时给。都省略时用会话速率和配置文件里的值，命令行下没有配置文件时是 100 kHz。SPI 的 `--hz` 同样接受 `k` / `m` 后缀，例如 `--hz 50k`、`--hz 10M`。
- **通道**：`--channel` 省略时用会话通道，命令行下来自配置文件，默认 0。
- **地址**：`--address` 省略时用交互 shell 的 `addr`；单发命令必须自己给出。它取 7-bit 器件地址。0x80 以上按 10 位地址处理，`i2c`、`read`、`write` 要带 `--addr10`，不带时会提示；值落在 0x10..0xEF 时提示里还会给出对应的 7-bit 地址，因为数据手册常写 8-bit 形式。
- **`raw` 的 `--interface`**：只能是 0–5（0–3 是 I2C 通道，4 是 SPI，5 是维护），超出按参数错误处理，退出码 2。

## 配置文件

配置文件名为 `si104.toml`，只手工编辑，没有写入命令。依次查找当前目录、父目录和系统配置目录（Windows 为 `%APPDATA%\utools\si104\config\si104.toml`），用找到的第一份。文件写错时每条命令都报错并以 2 退出，错误信息带文件路径；未知键会报错，键写在了节外面会提示它属于哪个节，例如 `'serial' should be under [connection]!`。`config` 和交互 shell 的启动摘要会显示当前生效的是哪一份。旧的 `[connection]` 与 `[i2c]` 默认配置继续有效；可用 profile 为不同适配器或总线保存一组设置：

```toml
[connection]
serial = "SI104_DEFAULT"

[i2c]
channel = 0
mode = 0

[profiles.lab]
serial = "SI104_LAB"
channel = 2
mode = 3
bus_hz = 250000
```

`--profile` 是全局选项，写在命令前（`si104 --profile lab scan`）后（`si104 scan --profile lab`）都生效；省略 profile 时继续使用旧配置。单项设置按命令行参数、选定 profile、旧配置、内置默认值的顺序取值。`--serial` 和 `SI104_SERIAL` 优先于 profile 中的序列号。配置 profile 时如果遗漏某项，该项沿用旧配置或内置默认值。

运行 `si104 config` 查看当前生效的配置文件、profile、适配器选择和 I2C 默认值；用 `si104 --profile lab config` 查看指定 profile。未找到配置文件时会注明使用内置默认值，适配器序列号只显示末四位。该命令不连接 USB 设备。在交互 shell 里用 `profile NAME` 切换，见「交互 shell」。

## 操作日志

记录敲过的每条命令和它的结果，一个会话一个文件，纯文本：

```
# si104 1.0.0  start 2026-12-03T19:57:15.025+08:00  serial=auto  config=(none)  profile=(none)
2026-12-03 19:57:15.133  adapters SI104153906582285140C0AD3CE4B6D8B21F0
2026-12-03 19:57:15.276  ok  0.00s  addr 0x45  (iic 2, addr -, 100 kHz)
2026-12-03 19:57:15.372  exit 1  0.05s  read 0x20 4  (iic 2, addr 0x45, 400 kHz)  error: channel 2 is configured as an I2C slave (addr 0x45); `read` needs it as a master
2026-12-03 19:57:15.694  ok  0.08s  scan --rate 400k  (iic 2, addr 0x45, 400 kHz)  found=1  addresses=0x45
2026-12-03 19:57:16.102  ok  0.05s  vcc
    Output=yes  Persisted=yes  Threshold=1000 mV  Measured=3096 mV  ADC=3096 mV  Fail reason=0  Op result=0
```

每行依次是：带日期的本地时间（shell 开过夜、或者 `--log-file` 跨天追加时也分得清）、结果（`ok` / `exit N`；参数错误和被拒绝的行记 `exit 2`）、耗时、敲的原始命令行。shell 里的命令后面带一个括号，里面是执行时的通道、地址和速率，所以 `read 0x20 4` 这种短命令事后也能看出是对谁做的。再后面是结果数据（扫描到的地址、收发的字节，`info` 和 `list` 的回答），出错时是错误信息和错误码。改设置的 `channel`、`rate`、`addr`、`adapter`、`profile` 也各占一行。分块显示的数据（`vcc`、`spist`、`slave` 的通道状态、`info --verbose` 的各块）记在命令行的下一行，缩进四个空格，写成 `标签=值`。查帮助（`help`、`--help`）和清屏不进日志。

- **交互 shell 默认就记**。文件在 `%LOCALAPPDATA%\utools\si104\data\logs\`，文件名含启动时间和序号，只保留最近 20 个；启动摘要的 `Log` 一行显示当前文件的路径。shell 里用 `log` 查路径，`log off` 暂停记录，`log on` 恢复，`log open` 打开文件。不想记就用 `si104 --no-log` 启动，它同时也关闭输入历史的保存，不留任何文件。`--no-log` 不能与 `--log` 或 `--log-file` 同时使用。
- **用管道喂命令的 shell 当脚本对待**：输入来自管道而不是终端时，不保存输入历史，操作日志写进当天的文件（`si104-20261204.log`，和单发命令的 `--log` 共用），不再一次运行一个文件。这样脚本批量启动 shell 不会把手动敲的会话日志挤出保留范围，也不会把脚本的命令混进 ↑ 键的历史。
- **单发命令默认不记**，免得在产线脚本里悄悄留文件。要记有两种办法：`--log` 记到上面的目录，一天一个文件（`si104-20261204.log`），同一天的单发命令都追加进去，所以脚本跑很多次也不会把会话日志挤掉；`--log-file <FILE>` 追加到指定的文件，适合按批次留档。当天文件里每次运行都追加一条 `# si104 … start …` 头，跑多少次就有多少条，按头可以分出每次运行的边界。
- 日志打不开时只在屏幕上提示一句，命令照常执行；原因用英文写，例如 `no such file or folder (os error 3)`。

## 输出

- 结果区块用青色粗体标题和字段名建立层级；脚本读取的 `key=value` 行保持纯文本不变。输出重定向到文件或设置了 `NO_COLOR` 时不带颜色。
- `info` 默认输出识别结果（`Detected adapter: UTools-SI104, protocol 1.3.3`）、一行总览（`iic 0 master  iic 1 master  iic 2 slave 0x42  iic 3 master  vcc on, 3090 mV`）和一句 `--verbose` 提示。总览里只有已初始化的从机算从机，其余通道都按主机显示，和主机命令的实际行为一致。`info --verbose` 分块输出适配器信息、运行时计数器、SPI 和所选 I2C 通道的能力与上限、通道状态、VCC；某个查询失败时那一项显示 `Unavailable`，其余照常输出，退出码 1。
- `list` 每台适配器一行：序列号、VID:PID、bus、device。适配器被别的程序占用时读不到序列号，显示 `(serial unavailable)`。
- `vcc`、`spist` 输出一个字段块（`spist` 的 `Result` 非零时附官方状态名）。`spist` 的标题是 `Long send`，后面跟一句说明：这条记录由适配器跨会话保留，可能来自更早的运行。
- `slave` 在这条命令配置了通道时附所选通道的状态块：`configure`，或者数据操作顺带改了配置（比如对 raw 从机 `push` 会切到 mailbox）。配置没变的数据操作只输出结果行。
- `scan` 输出应答的地址和数量，随后每个地址一行，同时列出 7-bit 地址和 8-bit 读写形式（`0x45 (0x8A W) (0x8B R)`），后者是数据手册和逻辑分析仪上的写法；这两行只上屏，不进操作日志。没有应答时显示 `found=0  addresses=`，并在标准错误上另加两行 `hint:`，说明扫的是哪个通道、什么速率、什么范围，以及回环台架上要先把另一端配成从机。扫描失败仍报告中止位置及此前找到的地址。
- 读取 4 字节及以上时，在 `data_hex=` 或 `rx_hex=` 行下面附一份 `xxd` 式转储，偏移就是寄存器地址，每个字节对得上号。
- 设备错误一行里带统一错误码和固件状态码的官方名称，例如 `code=-10 (device rejected the request)`、`firmware_status=8 (TIMEOUT)`，常见的几种后面跟一行提示。
- 打开适配器失败时只输出一句原因和一行 `hint:`，覆盖四种情况：找不到指定的序列号、一台适配器都没有、有多台却没指定 `--serial`、适配器被别的程序占用（Windows 上此时 SDK 报 `code=-8`、`backend_code=-3`）。其它情况保留带错误码的完整报告。
- 脚本解析用 `data_hex=`、`rx_hex=`、`size=`、`written_bytes=` 这些字段，它们不随显示样式变化。`i2c` 在 `--rx` 大于 0 时输出 `rx_hex=` / `rx_bytes=`；纯写（给了 `--tx`、没给 `--rx`）输出 `written_bytes=N`，不再打空的 rx 行。
- `spitx` 保留 `words=` 行，并额外显示 `transfer=direct` 或 `transfer=staged`。SDK 对 504 字节以内的数据走普通 SPI 传输，此时 `spist` 可能保持 idle；超过 504 字节才使用分块上传并留下完成记录。

## JSON 输出（`--json`）

全局开关，写在命令前后都可以，也可以在启动 shell 时给出（`si104 --json`）。一条命令在标准输出上只输出一行 JSON，本来用 `hint:`、`note:` 打印的提示和错误不再以文本出现。交互 shell 的专有词（`channel`、`addr` 等）照旧输出文本，所以 `si104 --json` 加管道可以一条命令一个对象地取结果。

```
{"data_hex":"11223344","exit_code":0,"ok":true,"size":4}
{"addresses":["0x42","0x45"],"exit_code":0,"found":2,"ok":true}
{"blocks":{"vcc":{"adc":"3162 mV","output":"yes","threshold":"1000 mV","valid":"yes"}},"exit_code":0,"ok":true,"rx_bytes":2,"rx_hex":"1122"}
{"backend":"0","code":"-10 (device rejected the request)","completion_unknown":"true","errors":["[register read] device rejected command (status=7)"],"exit_code":1,"firmware_status":"7 (IO_ERROR)","hints":["the target did not ACK or the bus errored - check the address and wiring","completion_unknown=true - the transfer may have hit the bus; verify device state before re-sending"],"ok":false}
```

- **`ok` 和 `exit_code`**：每条命令都有，和进程退出码一致。
- **顶层键**：`key=value` 行和状态块的字段，键名是屏幕上的名字，块里的标签转成 snake_case（`Register width` → `register_width`）。只有一组输出时它就在顶层；有多组时 `key=value` 行留在顶层，带标题的块各成一个对象放进 `blocks`，以标题命名，例如 `blocks.i2c_channel_0_status.role`。
- **值**：命令给出的数量是数字（`size`、`found`、`written_bytes`、`words`），其余是屏幕上的原文（`"3218 mV"`、`"0x42"`）。类型不由文本推断，`data_hex` 的 `11223344` 是字符串。
- **数组**：`scan` 的 `addresses` 是数组。`list` 另有 `adapters`（每台一个对象：`serial`、`vid`、`pid`、`bus`、`device`），`info` 另有 `model`、`protocol`、`channels`、`vcc`，`info --verbose` 另有 `runtime_counters`，下标就是位置序号。
- **`results`**：不是 `key=value` 的结果行原样放进数组，例如 `["ch2 reset"]`，以及 `list` 的每一行。
- **`errors`、`hints`**：命令报告的错误和提示。设备错误的 `code`、`backend`、`firmware_status`、`completion_unknown` 在顶层。
- **参数错误**（退出码 2）分两种。命令行解析器报的（拼错的选项、缺少必填项）仍是文本，写在标准错误上，标准输出为空，例如 `si104 read --address 0x45 --json`。命令自己检查出来的则有 JSON，例如 `read --reg 0x300`。

## 约定

- **数值**：地址、寄存器、命令接受十进制或 `0x` 前缀十六进制，只收数位，不带正负号。数据一律十六进制字节串，`0x` 前缀最多一个；中间带空格时要整体加引号。
- **退出码**：0 成功，1 设备错误，2 参数错误。回复长度不足以解码时也算设备错误。
- **USB 接口号即功能面**：0-3 是 I2C 通道，4 是 SPI，5 是维护。VCC 和通道状态命令走 I2C 接口。
- **主机命令不碰从机通道**：`i2c`、`scan`、`read`、`write` 遇到已配成从机的通道会直接拒绝，并提示怎么释放。原因是真机上固件虽然会拒绝那次配置（`status=5`），却把从机留在坏状态：它不再正常应答，后面的扫描在它的地址上超时，总线随之卡住。要先 `recover --channel N --action reset` 或重新配置从机才能恢复。
- **`--mode`**：0 = 100k，1 = 400k，2 = 1M，3 = 自定义（此时 `--bus-hz` 才生效）。
- **`--timeout`**：整笔事务的时间预算，必须覆盖线上传输时间。例如 100k 下传 512 字节约需 47 ms。I2C 命令（含 `slave`）的范围是 0..60000 ms，0 表示固件默认的 1000；越界按参数错误处理，退出码 2，SDK 自己也只接受到 60000。`i2c`、`read`、`write`、`spi`、`spitx` 等适配器回复的 USB 期限跟着它走（再加 1.5 s，默认仍是 3 s），为的是卡死的总线上先到期的是你设的超时，而不是第 3 秒的 USB 超时。
- **扫描**：只有 `code=-10` 且 `firmware_status` 为 7（官方名 `IO_ERROR`，扫描时就是没有器件应答）才算该地址无器件。超时也可能意味着总线卡死，所以会中止扫描并报告中止位置和此前找到的地址。这条固件的普通 NACK 都带 `completion_unknown=true`，所以它不作为中止条件。
- **错误计数**：`info --verbose` 里通道状态的 `Transactions` 行写成 `N (M errors)`，`M` 把 NACK 也算进去，每扫一个没人应答的地址加一，所以它后面会跟一句说明。实测总线上只有一个器件时，扫一遍全范围增加 111。
- **寄存器访问**：用一次 `i2c_transfer` 完成，先发指针字节，写后读靠 repeated START。没有使用 crate 的 `i2c_read_buffer` / `i2c_write_buffer`，固件 1.3 会拒绝它们。`write` 的 `--data` 必填；只想设置指针、不写数据，用 `i2c --tx <指针字节>`。
- **SPI 参数**：时钟 50 kHz–40 MHz（`--hz` 可带 `k` / `m` 后缀）、`--timeout` 1..60000 ms、`--cpol` / `--cpha` 各为 0 或 1，和 MCP server 的入口校验一致；越界按参数错误处理，退出码 2。字长大于 8 位时，发送字节数和 `--rx` 必须是整字（每字 ⌈位数 / 8⌉ 字节）。
- **`--reg16`**：指针发 2 个字节，高字节在前。
- **`--addr10`**：`i2c`、`read`、`write` 对 10 位器件地址显式启用此选项；省略时仍按 7 位地址校验。当前回环夹具只覆盖 7 位地址，10 位寄存器访问尚未真机验证。
- **从机**：通道上已经有从机时，`slave` 命令里没写的选项保持通道现有的值，只有明确写了的才会去改。所以配好 `slave --action configure --addr 0x42` 之后，直接 `slave --action write --data cafebabe` 就行，地址、逻辑模式、速率、超时都不会被改成默认值；`configure` 也是在这个基础上应用你写的选项，比如只改速率就 `slave --action configure --rate 400k`。只有通道上还没有从机时，没写的选项才取默认值（地址 0x30、raw 模式、会话速率）。寄存器指针宽度只在逻辑模式不变时继承，换了模式就用 8 位，除非写了 `--reg16`。固件跨 USB 会话保持通道配置，所以从机配置一次后，后续命令可以直接访问。状态查询不报告数据位宽，所以带 `--data16` 或 `--big-endian` 的请求每次都重新配置；已经按 16-bit 数据配好的通道，后来不带这些选项的请求会直接复用它。
- **raw 从机要先读再扫**：主机对 raw 从机做一次读操作（扫描时对它地址的那次 1 字节探测也算），会丢掉从机里还没被 `slave --action read` 取走的接收数据。实测主机写入 `feedface` 后，先探测一个空地址再读从机仍是 `feedface`；先对从机读 1 字节再读从机就是空的。这是固件行为，MCP server 同样如此。
- **从机缓冲的方向**：raw 从机上，主机读到的是 `slave --action write` 装进发送缓冲的数据（没装过就是 0），不是主机刚写进来的；主机写来的数据要用 `slave --action read` 取。所以要“写完回读”，用寄存器模式从机（`--slave-mode register`）配 `read` / `write`。
- **`push` / `pop`**：属于 mailbox 操作。不带 `--slave-mode` 时自动按 mailbox 模式配置；指定 `--slave-mode 2`（寄存器模式）会报参数错误。mailbox 模式下主机纯写的第一个字节是指针，其余字节才进邮箱。
- **`NO_POWER`**（`firmware_status=11`）：共享 VCC 默认关闭，先执行 `si104 vcc --on`。带设置开关的 `vcc` 执行后会回读状态，回读与请求不一致时 exit 1。

对 SI104 自己的寄存器模式从机，16-bit 指针只有高字节为 `0x00` 的第 0 页默认可用。其它高字节要先用 `raw --interface <通道> --command 0x1C --payload <槽><高字节>` 做页映射，否则读为 0、写被忽略（技术手册 §8）。外部器件的 16-bit 寄存器地址不受此限。

真机上，对 SI104 自己的寄存器模式从机**单次写 320 B 以上**，可能让适配器进入设备级故障，几分钟后自行恢复（它的寄存器镜像只有 256 B）。工具不拦截：`write` 和 `i2c --tx` 写入 320 B 以上时先给一行 `hint:`。这是对 SI104 自身从机实测到的，对其它器件是否同样触发没有测过。

## 测试

```bat
cd cli
set PATH=%CD%\target\release;%PATH%
cargo test --release
```

测试覆盖补全、灰字提示、语法高亮和提示符的内容，以及配置文件解析（含 profile）、shell 里切换 profile 时保留手动选的适配器、打开适配器失败时的提示、十六进制和整数解析的边界、速率写法的解析、各状态回复的解码，不访问设备。测试程序启动时要加载两个运行库 DLL，所以 PATH 里得有它们。

台架上的功能测试在仓库的 `tests/cli_func_test.sh`（用 Git Bash 跑）。前提是接好 IIC0↔IIC2 和 SPI D0↔D1 回环，并且没有别的程序占用适配器：

```bat
bash tests\cli_func_test.sh cli\target\release\si104.exe
```

它逐项断言退出码和输出内容，覆盖三种从机模式的收发、寄存器读写（含 16-bit 指针的区分性检查）、`--rate` 的几种写法、profile（单发前后、= 形式、未知名、文件默认值）、主机命令拦截、SPI 回环、长发送、shell 的 `channel` / `rate` / `addr` / `read` / `write`、操作日志、`--json`、脚本（`--script`、`source`、`sleep`）、`watch`、VCC 断电时的报错等 173 项。过程中会把共享 VCC 断开再恢复（以 `--persist` 方式打开），用通道 0 和通道 2 做回环，结束时复位通道 2。Ctrl+C 的两项靠发送 SIGINT，只在 POSIX 上跑，Windows 上标 `skip`。`== scripts` 一节要把临时目录写进脚本文件和管道，Git Bash 上那个目录是 MSYS 路径，原生程序打不开，所以先用 `cygpath -m` 转成 Windows 形式。

## 验证状态（2026-12-03）

已在硬件上与 MCP server 的结果对照通过：枚举、`info` 解码、VCC、跨进程从机读写、mailbox 的 `push` / `pop`、扫描、从机模式切换、寄存器读写、16-bit 指针（从机用 CLI 自己配置，含区分性检查）、从机的速率和超时选项、按速率判断是否复用从机配置、主机命令对从机通道的拦截、400k / 1M / 自定义速率、NACK 错误路径、参数错误路径。

管道输出确认不含颜色转义符，强制彩色时确认有。

输出排布和配置文件改动后（2026-12-03 下午）在硬件上补测过：配置文件在当前目录、父目录、系统配置目录三级都能找到且就近优先；`--serial` > `SI104_SERIAL` > 配置文件；profile 的通道和速率确实下到了设备；配置写错时带路径报错并以 2 退出；适配器被另一个进程占用时给出提示。改动前后各跑同一组 18 条命令，退出码全部一致，脚本读取的 `key=value` 行和设备错误报告逐字不变（VCC 实测值随 ADC 波动）。

本轮补测：D0↔D1 回环在 1 MHz、8/16/32 位下分别发收 `a55ac35c`、`1234abcd`、`12345678`，回读均逐字节一致。512 个 `0xA5` 字节走分块长发送，随后 `spist` 回报 done_ok、已接收 512/512 字节、result=0；4 字节样本则走普通传输，状态保持 idle。`vcc --off` 回读输出关闭、实测 92 mV；随后 `--on --persist` 恢复输出，回读约 3.1 V。ch0 从机与 ch2 主机的寄存器回环在 `--data16`、`--big-endian` 四种组合下均能读回写入的 `10213243`；结束后 ch0/ch2 均恢复原主机配置。Rust release 构建、格式检查和 27 项现有单元测试通过。

shell 的 `profile` 命令是用管道把命令喂给 shell 实测的：`profile fast` 之后通道 0 以 400 kHz 扫描，`info --verbose` 显示 `Speed 400 kHz`；`profile ch1` 之后通道 1 显示 `250 kHz (custom)`。`adapter 1` 或 `adapter auto` 之后再切 profile，适配器不变并提示被保留，`vcc` 正常；没有手动选择时，profile 里不存在的序列号会报 `The adapter 'SI104_OTHER' could not be found`。启动时带 `--serial` 再 `--profile`，切换后适配器仍是 `--serial` 指定的那台。此时构建零警告，31 项单元测试通过。

四路并行审查后的修正（2026-12-03 傍晚）：构建零警告，`cargo clippy --release --all-targets` 零警告，35 项单元测试通过。硬件上复测：SPI 的越界参数（`--hz 10`、`--cpol 5`、`--timeout 0` 和 `70000`）现在报参数错误并以 2 退出；`spi --tx a55ac35c --rx 4` 在 D0↔D1 回环上读回一致；18 条命令的回归对比退出码全部一致，脚本读取的 `key=value` 行逐字不变，设备错误报告只有第二行缩进对齐到 `error: ` 之下这一处变化。还没验证的：`info --verbose` 在识别查询本身失败时的降级显示（需要人为制造该查询失败）。

功能矩阵实测（2026-12-03 17:45，70 项全过）：IIC0↔IIC2 回环上 raw / register / mailbox 三种从机与主机双向读写、16-bit 指针的区分性检查、100k / 400k / 1M / 250k 自定义速率、四个主机命令对从机通道的拦截且从机不受影响、`--vcc-mon`；SPI D0↔D1 回环 8 / 16 / 32 位、50 kHz / 10 MHz / 40 MHz、模式 3、LSB first 逐字节一致，4 字节长发送走直发且不改动旧记录，512 字节走分块上传并留下 `done_ok` 记录；`vcc --off` 后事务报 `firmware_status=11 (NO_POWER)` 并带提示，`--on --persist` 恢复后总线恢复；15 项参数错误都以 2 退出。与 MCP server 交叉对照也一致：MCP server 配置从机、CLI 当主机读写，再反过来，寄存器内容、扫描结果、SPI 回环、识别信息和能力上限逐项相同。

易用性改动（2026-12-03 18 点）：`--rate 250k` 和 `--hz 10M` 已在硬件上确认生效（通道状态显示 `250 kHz (custom)`，SPI 回环读回一致）；shell 的 `addr` / `read` / `write` 通过管道实测，`--address` 仍然优先于会话地址；`tests/cli_func_test.sh` 82 项全过，38 项单元测试通过，clippy 零警告。提示符里显示目标和速率的效果只有单元测试，没在真终端里看过。

统一用词（2026-12-03 19:35）：选项 `--speed` 改名 `--rate`，shell 词 `speed` 改名 `rate`、`target` 改名 `addr`，三个 I2C 会话词在 `help` 里归入 I2C 一组。`rate 100000` 按 Hz 解析并识别成 100 kHz 预设，`--rate 250k` 在硬件上下到了通道，旧的 `--speed` 以 2 退出。选项一律保持两个横线，没有单字母简写。功能测试 85 项全过，38 项单元测试通过。

操作日志（2026-12-03 20:02）：在硬件上用寄存器从机实测，单发命令的 `--log-file` 和 shell 的默认日志都记下了命令、结果数据、退出码和错误原因；shell 里的短命令带着执行时的通道、地址和速率。在真实日志目录里放了 25 个旧文件再启动一次，剩下正好 20 个，最新那个在内。功能测试 90 项全过（新增 5 项日志检查），41 项单元测试通过，clippy 零警告。没验证的：Linux 上多线程进程里取不到本地时区时会退回 UTC，这条路径没在 Linux 上跑过；直接关掉控制台窗口时最后一行是否已经落盘（代码是每行直接写文件、不缓冲，但没有专门测）。

日志补全、`log` 词和跨会话历史（2026-12-04 10:07）：`vcc` 的数据块记在命令行的下一行。shell 里 `log` 显示路径，`log off` 到 `log on` 之间敲的命令确实没有写进日志，恢复后继续记。连续启动两次 shell 后，历史文件里有两边敲过的行；用 `--no-log` 启动不会改动这个文件。功能测试 92 项全过，43 项单元测试通过，clippy 零警告。没验证的：`log open` 会真的弹出系统默认的文本编辑器，没有在自动化测试里跑；↑ 键翻到上一次会话的命令要在真终端里看，单元测试只验证了历史能存盘再读回。

打磨（2026-12-04 11:53）：都是把出错路径实际跑一遍之后发现的。shell 里 `help read`、`scan --help` 以前在日志里被记成错误或正常命令，现在不进日志；`info` 和 `list` 的回答进了日志；`adapter 21F0` 能按屏幕上显示的尾巴选中适配器；`raw --interface 7` 从设备错误（退出码 1）改成参数错误（退出码 2）；10 位地址不带 `--addr10` 时提示加在错误行后面；单发命令的 `--log` 改成一天一个文件，连跑两次确认追加在同一个文件里；日志每行带上日期。功能测试 97 项全过，49 项单元测试通过，clippy 零警告。

使用体验（2026-12-04 12:20）：按“扫描、选地址、读写”这条最常用的路径实际走了一遍，改了这些。`slave` 命令不再因为漏写选项就把从机挪走：raw 从机配在 0x42，不带 `--addr` 的 `write` / `read` 之后地址还是 0x42，主机照常读到 `cafebabe`；寄存器从机（16 位指针、400k）不带选项 `read` 保持原样，`configure --rate 100k` 只改速率。第一版规则把 16 位指针也带到了 mailbox 从机上，功能测试当场抓到（`pop` 少了 1 个字节），已限定为只在逻辑模式不变时继承。`info` 多了一行总览，启动摘要多了 `Channels` 和 `VCC` 两行。`addr ` 和 `--address=` 之后按 Tab 列出最近一次扫描到的地址。读取 4 字节起就附偏移。复位后的通道在提示符里重新算主机。功能测试 102 项全过，50 项单元测试通过，clippy 零警告。没验证的：提示符主从标志的变化和 Tab 补全列表的显示要在真终端里看，管道里没有提示符。

模拟用户审查后的修正（2026-12-04 14:05）：两个只读代理在台架上分别按“第一次上手、不看文档”和“先读 README 的测试工程师”两种方式使用，报的问题逐条回到硬件和源码上复核后再改。

- `i2c` 帮助里的例子 `--tx 2000 --rx 2` 注释写的是“Write 0x2000”，实际 `--tx` 是字节串：实测它在寄存器从机上把寄存器 0x20 从 `aa` 改成了 `00`。例子改成 `--tx 20 --rx 2`（只设指针再读，等同 `read --reg 0x20 --size 2`），台架上确认读回 `11223344`；`--tx` 的说明补了一句“`20` 是一个字节，`2000` 是两个”。
- `--slave-mode` 接受 `raw` / `mailbox` / `register`，数字仍然可用。
- `slave` 只在这条命令配置了通道时输出状态块。地址保持没变，由随后主机照常读到 `cafebabe` 证明；不带选项的 `read` 之后用 `info --verbose --channel 2` 确认还是寄存器模式、16 位指针。
- `spist` 加了标题 `Long send` 和一句“记录由适配器跨会话保留”。
- shell 里出错的行一律以 `(exit code N)` 结束（之前只有设备出错才打印），日志里对应记 `exit 2`，不再有 `error` 这种结果。未知命令提示敲 `help`；`scan --profile lab` 提示改用 `profile NAME`；`slave --reg 0x10` 在参数解析器那句“相似参数 `--reg16`”之后补一行正确去向。
- `read` / `write` 没设 `addr` 时提示它读的是会话器件的寄存器。
- 9 条没有例子的子命令补了例子，16 条的 `--help` 现在都有 `Examples:`，功能测试逐条检查。新例子在台架上跑过：`scan --first` / `--last`、`spitx` 的两种写法、`recover`、`comp bash`。
- 日志或历史文件打不开时，原因用英文。
- 输入来自管道的 shell 不再保存输入历史，日志写进当天的文件。在真实日志目录里确认只生成了 `si104-20261204.log`、没有会话文件，历史文件保持原样；功能测试新增一项，检查管道 shell 跑完后历史文件逐字节不变。

功能测试 118 项全过，单元测试 54 项通过，clippy 零警告。没改的：只写不读的 `i2c --tx` 仍输出 `rx_hex=  rx_bytes=0`。

小打磨（2026-12-04 14:16）：只写不读的 `i2c --tx` 改为输出 `written_bytes=N`，不再打空的 `rx_hex=  rx_bytes=0`（`--rx` 大于 0 时输出不变，读写键保留）；从机 `--action read` / `pop` 读到空数据时在标准错误上补一行提示，讲清两个缓冲的方向；`--rate` 的 Tab 补全列出 `100k` / `400k` / `1m`；日志打不开的英文原因多翻两个常见错误（文件已存在、路径里有文件不是文件夹）。README 补了当天日志文件里"每次运行一条头"的说明。功能测试 120 项全过（新增纯写输出、空读提示两项），单元测试 54 项通过，clippy 零警告，正式 exe 已重建。

`--profile` 全局化与测试框架修复（2026-12-04 17:45）：`--profile` 改成全局选项，`si104 scan --profile lab`（写在命令后）和 `--profile=NAME` 形式都生效，真机确认解析出的通道/速率与写在前面完全一致，未知名字两个位置报同样的错；shell 里仍被拒绝并提示 `profile <敲的名字>`，拒绝后的 `config` 证明会话未被改动。参数提示里为旧行为准备的两条 `--profile` 分支删除。功能测试加了 `== profiles` 一节共 7 项；过程中抓到并修掉测试框架自身的两个缺陷：exe 相对路径在换目录的检查下失效（开头统一转绝对路径），以及 `(cd … && check …)` 在子 shell 里计数、失败不计入 `fail`（新增 `check_in` 只在执行命令时换目录）；用不存在的 exe 注入验证失败会被计数（`passed 2, failed 122`）。单元测试 55 项（新增 profile 解析位置测试），clippy、fmt 零警告，功能测试 125 项全过。

四个新功能（2026-12-05，macOS Apple Silicon，回环台架 IIC0 接 IIC2、SPI D0 接 D1）：`scan` 列出 8-bit 读写形式、`--json`、脚本（`--script`、`source`、`sleep`、Ctrl+C）和 `watch`，各一个提交。功能测试 164 项全过，单元测试 78 项，clippy 和 fmt 零警告。`--json` 逐条命令核对了 17 种形态，标准输出都恰好是一个对象，并用 Python 解析过。单元测试抓到一处设计错误并已改正：原先“纯数字的值输出成数字”会把 `data_hex` 的 `11223344` 当成数字，现在只有命令明确给出的数量才是数字。`watch` 的原地刷新在伪终端里看过转义序列，“ADC 抖动不算变化”有真机检查。Ctrl+C 在伪终端里按了三处：`sleep` 执行中（0.6 秒打断 3 秒的等待，shell 继续）、提示符处（取消当前输入）、`watch` 执行中（输出汇总后回到提示符）。功能测试脚本补了两处：通道 2 在做成从机前先复位（固件跨会话保持通道模式，之前这几项的结果取决于跑测试之前适配器留下的状态），Ctrl+C 的两项只在 POSIX 上跑。

评审修正（2026-12-05 深夜，macOS Apple Silicon，同一台架）：四路并行审查（实现正确性、硬件语义、终端与跨平台、测试与工程）报的发现，逐条回到源码核实后再改，每一项都能单独回退。

- `--timeout` 超过约 3 秒的部分以前不生效：等适配器回复的 USB 期限写死 3000 ms，SDK 到期报 USB 超时，并把有副作用的命令标成 `completion_unknown`。现在 `i2c`、`read`、`write`、`spi`、`spitx` 打开适配器后把期限设为 `--timeout` 加 1.5 秒（至少 3 秒）。正常总线上 `i2c --timeout 10000` 照常完成；卡死总线上的计时没有测，见下面的未验证。
- I2C 的 `--timeout` 上限从 65535 收到 SDK 接受的 60000（`i2c`、`read`、`write`、`slave` 四处），越界由参数解析器拒绝，退出码 2；以前要等到 SDK 报错，退出码是 1。
- `watch` 不再放行带 `--tx` 的 `i2c` / `spi`，哪怕只是一个指针字节。
- `write` 和 `i2c --tx` 写入 320 B 以上时先给一行 `hint:`（`--json` 下进 `hints`）。台架上这两项检查打向没人应答的 0x71，那 320 字节没有上总线。
- Ctrl+C 在终端里只回显一次：终端自己回显 `^C`，程序只补一个换行。输出进文件或管道时仍打 `^C` 标记给读它的脚本，单发命令不再打。伪终端里确认 `sleep` 被 Ctrl+C 打断后是一个 `^C` 加换行。
- stdin 不是终端时（管道，或 Git Bash 的 mintty 窗口），启动摘要如实说没有提示符、补全和历史，不再写 Tab 补全。
- 程序启动时开启 Windows 的 VT 处理，只在 Windows 上编译。

功能测试 173 项全过（新增 9 项，连跑三遍一致）。`== scripts` 一节现在在 Git Bash 上把临时目录转成 Windows 路径；按读代码的结论，之前那里有 3 项在 Git Bash 上必然失败，这一点没在 Windows 上跑过。单元测试 82 项（新增 `journal::unlogged` 不落日志、Ctrl+C 停脚本、I2C 超时上限、USB 期限计算；连跑六遍，确认共用 Ctrl+C 标志的测试互不干扰），clippy 和 fmt 零警告。

未验证：

- **一台适配器都没插、以及多台适配器没指定 `--serial` 时的提示**：只有单元测试覆盖映射，没有插拔验证；实测过的只有“被占用”这一条路径。
- **Linux 下的权限提示**（`SI104_DISABLE_SETUP_HINTS` 可关闭）：没有在 Linux 上编译运行过。
- **交互按键和灰字提示的显示**：↑ ↓ 历史、Tab 补全、Ctrl+R 搜索、灰字提示、输入行高亮都需要真人在终端里看。我只验证了补全、提示和高亮的逻辑本身（单元测试），以及管道输入下的命令分发。
- **`--data16` 和 `--big-endian` 的内部数据解释**：四组配置都能完成寄存器回环，线上回读字节相同；手册仅定义配置位，尚无能区分内部字节序的观测量。
- **长发送的线上数据**：512 字节分块上传的固件完成记录已确认；该接口只发送不回读，仍需外部 SPI 采集确认线上数据与 CS 时序。
- **VCC 回读与请求不一致的错误路径**：正常硬件操作未触发此故障。
- **Linux 构建**：`build.rs` 已配置 Linux x64 的仓库内动态库搜索路径，尚未实际构建验证。macOS（Apple Silicon）已构建并在真机上跑通，见「macOS」。
- **Windows 控制台下的 Ctrl+C**：`sleep`、`watch` 和脚本靠 `ctrlc` 接收控制台事件、在两次采样之间生效，这条路径只在 mac 上用 SIGINT 和伪终端验证过。Windows 控制台自己回显 `^C` 之后程序补的那个换行会不会多出一个空行，也没看过。
- **Windows 上的 VT 处理**：程序启动时开启 VT（传统 conhost 默认不开，`colored` 和 rustyline 都只在提示符处开）。这两行只在 Windows 上编译，本机只装了 mac 目标，没有交叉检查过；颜色和 `watch` 原地刷新那一行在 conhost 和 Windows Terminal 里的显示都没看过。
- **Git Bash（mintty）里的 Ctrl+C**：mintty 给原生程序的是管道而不是控制台，Ctrl+C 能否送达 `sleep` / `watch` 没有验证。那里没有提示符和补全，交互 shell 请在 cmd / PowerShell / Windows Terminal 里用。
- **卡死总线上 `--timeout` 大于 3 秒**：USB 期限跟着 `--timeout` 走，只核对了 SDK 源码并在正常总线上回归，没有在卡死的总线上计过时。
- **功能测试在 Windows Git Bash 上**：`== scripts` 一节的路径转换分支没在 Git Bash 上跑过。
- **`watch --json` 和脚本在 Windows 批处理里的用法**：只在 POSIX shell 下验证过。
- **干净机器上的运行**：需要 VC++ Redistributable，未实测。
