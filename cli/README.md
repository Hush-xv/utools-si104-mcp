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

`build.rs` 在 macOS 目标上把 `@executable_path` 写进了 rpath，可执行文件旁边有 `libsi104_sdk.1.dylib` 和 `libsi104_sdk.1.0.5.dylib`（都在仓库的 `runtime/macos-arm64/`）就能加载 SDK，不需要 `DYLD_LIBRARY_PATH`。`SI104_LIBUSB` 目前还得给：SDK 按名字 `libusb-1.0.so.0` 找 libusb，mac 上没有这个名字，要用它指向 `libusb-1.0.dylib`；没设时每条命令和 shell 的启动画面都会提示设置它。分发时把 `si104`、两个 SDK 库和 `libusb-1.0.dylib` 放在同一目录，`SI104_LIBUSB` 指向后者。`cargo test --release` 的测试程序也要加载 SDK 库，所以两个 `libsi104_sdk*.dylib` 还要再复制一份到 `target/release/deps/`。

## 交互 shell

双击 `si104.exe`，或不带参数运行，进入交互 shell：

```
SI104 iic 0 M> scan
found=1  addresses=0x45
0x45 (0x8A W) (0x8B R)
addr = 0x45  (the one device that answered)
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
SI104 iic 0 M @0x45 400 kHz> ch 2
ch = 2
SI104 iic 2 M @0x45 400 kHz> slave configure 0x50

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
SI104 iic 2 S @0x45 400 kHz> reset
ch2 reset
SI104 iic 2 M @0x45 400 kHz>
```

- **启动标识**：交互 shell 启动时显示一行 `SI104 CLI  USB-to-I2C/SPI Adapter Debug Shell`，下面是会话摘要；不影响单条命令输出。
- **行编辑**：↑ ↓ 翻历史，Ctrl+R 搜索历史，Ctrl+A / E 跳到行首行尾，Ctrl+C 取消当前行。
- **Tab 补全**：子命令和选项。`ch`、`--ch=` 后列通道；`slave` 后列动作，`slave configure` 后列最近扫描到的地址；`map`、`source` 后补全文件路径，带空格的路径自动加引号。`--logic`、`spitx --bits` 等固定值也可补全（`spi --bits` 允许 1..32，不列取值）。`profile`、`addr`、`--addr=`、`sleep`、`watch` 后也会给出可选值。
- **灰字提示**：输入命令前缀时提示唯一补全项。命令后打空格显示用途；`slave ` 会显示各动作的参数格式。
- **语法高亮**：完整的命令名加粗绿色，存在的选项青色，拼错的命令或选项红色。还在输入中的前缀不染色。
- **提示符**：`SI104 iic <通道>` 开头。后面依次是：主从标志 `M` / `S`（进入 shell、切换适配器或通道，以及执行 `map`、`slave`、`reset`、`abort` 后查询角色）；适配器序列号末四位、目标地址和非默认速率。
- **启动摘要**：配置行合并配置文件和 profile，目标行合并适配器、通道和速率；另显示日志路径、通道角色和 VCC。每台已发现适配器显示完整序列号、型号、固件、协议和 UUID；用 `list` 查看 USB ID 与位置。
- **输入不是终端时没有提示符**：例如 `echo scan | si104`，或在 Git Bash 的 mintty 窗口里直接运行 `si104.exe`（原生程序在那里拿不到控制台，stdin 是管道）。这时没有提示符、不回显、没有补全和历史，启动摘要的最后一行会说明这一点，每条出错的命令后面带 `(exit code N)`。要交互使用，请在 cmd、PowerShell 或 Windows Terminal 里运行。
- **shell 专有的词**（`help` 里把 `ch`、`rate`、`addr` 列在 I2C 一组，其余列在 Shell 一组）：
  - `ch [0-3]`：`ch 2` 切换通道；单独 `ch` 显示当前通道。之后不带 `--ch` 的命令都作用于它。
  - `rate [RATE]`：单独 `rate` 显示速率；`rate 100000` 或 `rate 400k` 设置速率。`100k`、`400k`、`1m` 对应固件预设，纯数字按 Hz 算，其它 10 kHz～1 MHz 的值走自定义模式。命令里显式指定的 `--rate` 仍优先。
  - `addr [ADDRESS]`：单独 `addr` 显示地址；`addr 0x45` 设置目标器件地址。这是器件地址，不是寄存器地址，寄存器地址跟在 `read` / `write` 后面。设置之后，不带 `--addr` 的 `i2c`、`read`、`write` 都作用于它。单独一次 `scan` 只找到一个器件、且会话还没选过器件时，会自动把它设为当前器件，并打一行 `addr = 0x42  (the one device that answered)`；手动选过的地址不会被 `scan` 改掉。找到多个且还没选地址时，会提示用 `addr ADDRESS` 选择；在 shell 里输入 `addr ` 后按 Tab 可补全本次扫描到的地址。
  - `adapter`：列出当前适配器和可用设备；`adapter 1` 按列表编号选择，`adapter <完整序列号>` 精确选择，`adapter <末四位>` 按屏幕上显示的 `...21F0` 这样的尾巴选择（只有一台匹配时才生效），`adapter auto` 恢复自动选择。选中后会话保存该设备序列号，USB 枚举顺序变化不会改变目标。
  - `profile [NAME|none]`：显示或切换会话 profile，名字来自 `si104.toml` 的 `[profiles.<name>]`。不带参数时列出全部 profile 和各自解析出的通道、速率、器件地址、适配器；`profile none` 回到 profile 之外的默认配置。启动时带 `--serial` / `SI104_SERIAL`、用 `adapter` 选过（含 `adapter auto`），或加载了映射后，切换 profile 会保留当前适配器，并提示这一点。
  - `read REG [SIZE]`：读目标器件的寄存器，`SIZE` 省略时为 1；`--addr`、`--rate` 等参数仍用选项。
  - `write REG DATA...`：写目标器件的寄存器，字节可空格分开（如 `write 0x20 ca fe ba be`）；`--addr`、`--rate` 等参数仍用选项。
  - `map FILE`：配置文件指定的 register 从机并加载 256 字节映射；当前通道必须是另一条主机通道。写入后会读回核对，成功才设置 shell 的 `addr`，并将实际适配器固定为会话目标。示例：`map examples/slave-register.toml`。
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
# init.si104：在 cli 目录运行；将 IIC0 连到 IIC2
ch 0
map examples/slave-register.toml
read 0x00 4
write 0x00 11 22 33 44
read 0x00 4
```

- **一行一条**：每行就是一条 shell 命令，如 `ch`、`map FILE`、`read REG SIZE`。空行和 `#` 开头的整行是注释；Windows 的 CRLF 和 UTF-8 BOM 都认。
- **出错即停**：任何一行失败，文件就停在这一行，标准错误上给出 `文件:行号`，进程以那一行的退出码结束（1 设备错误，2 参数错误）。每一行都成功时退出码是 0，批处理里可以用 `&&` 把几个脚本串起来。

```
error: invalid argument: no device address is set; pass `--addr ADDRESS` (in the shell, run `scan`; if several answer, choose with `addr ADDRESS`)
bad.si104:1: stopped at `read 0x20 4` (exit code 2)
```

- **shell 里 `source FILE`**：在当前会话里执行文件，文件对 `ch`、`addr`、`rate` 的改动会保留。脚本不能再 `source` 别的脚本；文件里的 `exit` 只结束这个文件。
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

- **能盯的命令**：`read`、`scan`、`vcc`（只读）、`spist`、带 `--rx` 且不带 `--tx` 的 `i2c` 和 `spi`。会拒绝写命令，以及会改变设备状态的 `slave` 操作；其中 `slave read` 会取走从机接收缓冲，`slave pop` 会取走 mailbox 数据，因此不能用 `watch` 重复执行。要盯一个寄存器用 `watch read`。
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
si104 scan --ch 0
si104 scan --rate 400k
si104 read 0x20 4 --addr 0x45
si104 write 0x20 11223344 --addr 0x45
si104 spi --tx a55ac35c --rx 4
si104 spi --tx 00ff --rx 2 --hz 10M --bits 16
si104 slave configure 0x42 --ch 2 --logic raw
si104 slave write cafebabe --ch 2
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
| `info` | 默认显示总览；`--verbose` 显示完整诊断；`--iic N` 只看该 I2C 通道状态 | `--iic`、`--verbose` |
| `vcc` | 读共享 VCC 供电状态；用 `--on` 或 `--off` 设置并回读，`--persist` 必须与其中一个同用 | `--ch`、`--on`、`--off`、`--persist` |
| `scan` | 探测 7-bit 地址，列出应答的 | `--ch`、`--first`、`--last`、`--rate` |
| `read REG [SIZE]` | 寄存器读：指针相位 + 读 | `--ch`、`--addr`、`--addr10`、`--reg16`、`--rate`、`--timeout` |
| `write REG DATA...` | 寄存器写：指针相位 + 数据，数据字节可空格分开 | `--ch`、`--addr`、`--addr10`、`--reg16`、`--rate`、`--timeout` |
| `map FILE` | 按映射文件把一条通道配成寄存器从机并加载镜像；shell 里同时选中它的地址 | |
| `slave` | `configure [ADDR]`、`write/push DATA`、`read/pop [SIZE]` | `--ch`、`--logic`、`--reg16`、`--data16`、`--big-endian`、`--rate`、`--timeout` |
| `reset` | 复位通道并清除配置 | `--ch` |
| `abort` | 中止通道上的 I2C 传输 | `--ch` |
| `spi` | SPI 全双工传输 | `--tx`、`--rx`、`--hz`、`--bits`、`--cpol`、`--cpha`、`--lsb`、`--cs-high`、`--timeout` |
| `spitx` | 只发送数据字，不回读；超过 504 字节时分块上传 | `--tx`、`--bits 8/16/32`、`--hz`、`--cpol`、`--cpha`、`--lsb`、`--cs-high`、`--timeout` |
| `spist` | 长发送状态 | |
| `spistop` | 取消长发送或进行中的传输 | |

另有一个隐藏的 `i2c` 命令（I2C 主机事务：写任意字节，再 repeated START 读），给不带寄存器指针协议的器件和从机用；帮助、补全和 shell 命令列表里不出现，`si104 i2c --help` 查看用法。本文其余的 `i2c` 字样都是对它行为的描述。
| `raw IFACE CMD [HEX]` | 发送厂商请求 | |
| `watch` | 重复一条只读命令，有变化才打印一行 | `--interval`、`--count`，后面跟被重复的命令 |

所有命令都接受 `--serial` 指定适配器，也读环境变量 `SI104_SERIAL` 和配置文件，都没有时用找到的第一台。优先级：`--serial` > `SI104_SERIAL` > 配置文件。操作日志的三个开关 `--log`、`--log-file <FILE>`、`--no-log` 也是全局的，见「操作日志」；`--json` 同样是全局的，见「JSON 输出」。

- **速率**：I2C 用 `--rate`，如 `400k`、`1M`、`250k`；省略时用会话或配置，默认 100 kHz。SPI 的 `--hz` 支持 `k` / `M` 后缀。配置文件仍用 `mode`、`bus_hz`。
- **通道**：`--ch` 省略时用会话或配置，默认 0。
- **地址**：`--addr` 省略时用交互 shell 的 `addr`；单发命令必须自己给出。它取 7-bit 器件地址。0x80 以上按 10 位地址处理，`i2c`、`read`、`write` 要带 `--addr10`，不带时会提示；值落在 0x10..0xEF 时提示里还会给出对应的 7-bit 地址，因为数据手册常写 8-bit 形式。
- **`raw IFACE`**：接口号只能是 0–5（0–3 是 I2C 通道，4 是 SPI，5 是维护），超出按参数错误处理，退出码 2。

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
address = 0x42
```

`--profile` 是全局选项，写在命令前（`si104 --profile lab scan`）后（`si104 scan --profile lab`）都生效；省略 profile 时继续使用旧配置。单项设置按命令行参数、选定 profile、旧配置、内置默认值的顺序取值。`--serial` 和 `SI104_SERIAL` 优先于 profile 中的序列号。配置 profile 时如果遗漏某项，该项沿用旧配置或内置默认值。`address`（0..0x7F）给出一台器件：不带 `--addr` 的 `i2c`、`read`、`write` 都作用于它，交互 shell 启动时它就是当前器件；profile 没写时沿用 `[i2c]` 的，命令行上的 `--addr` 仍然优先。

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
    Output=yes
    Persisted=yes
    Threshold=1000 mV
    Measured=3096 mV
    ADC=3096 mV
    Fail reason=0
    Op result=0
2026-12-03 19:57:16.910  ok  0.05s  i2c --addr 0x45 --tx 20 --rx 2 --vcc-mon  (iic 2, addr 0x45, 400 kHz)  rx_hex=1122  rx_bytes=2
    VCC:
      ADC=3194 mV
      Threshold=1000 mV
      Valid=yes
      Output=yes
```

命令主行记录本地时间、状态、耗时和原始命令；shell 命令还会标出执行时的通道、地址和速率。单条结果和错误留在主行；`info` 和 profile 列表的多条结果逐行缩进。命令展示的块记在主行下面，一个字段一行：带标题的块先记标题，字段多缩进一格；`vcc` 的块没有标题，字段直接缩进一格。`ch`、`rate`、`addr`、`adapter`、`profile` 等设置命令也会记录。帮助和清屏不进日志。

- **交互 shell 默认就记**。文件在 `%LOCALAPPDATA%\utools\si104\data\logs\`，文件名含启动时间和序号，只保留最近 20 个；启动摘要的 `Log` 一行显示当前文件的路径。shell 里用 `log` 查路径，`log off` 暂停记录，`log on` 恢复，`log open` 打开文件。不想记就用 `si104 --no-log` 启动，它同时也关闭输入历史的保存，不留任何文件。`--no-log` 不能与 `--log` 或 `--log-file` 同时使用。
- **用管道喂命令的 shell 当脚本对待**：输入来自管道而不是终端时，不保存输入历史，操作日志写进当天的文件（`si104-20261204.log`，和单发命令的 `--log` 共用），不再一次运行一个文件。这样脚本批量启动 shell 不会把手动敲的会话日志挤出保留范围，也不会把脚本的命令混进 ↑ 键的历史。
- **单发命令默认不记**，免得在产线脚本里悄悄留文件。要记有两种办法：`--log` 记到上面的目录，一天一个文件（`si104-20261204.log`），同一天的单发命令都追加进去，所以脚本跑很多次也不会把会话日志挤掉；`--log-file <FILE>` 追加到指定的文件，适合按批次留档。当天文件里每次运行都追加一条 `# si104 … start …` 头，跑多少次就有多少条，按头可以分出每次运行的边界。
- 日志打不开时只在屏幕上提示一句，命令照常执行；原因用英文写，例如 `no such file or folder (os error 3)`。

## 输出

- 结果区块用青色粗体标题和字段名建立层级；脚本读取的 `key=value` 行保持纯文本不变。输出重定向到文件或设置了 `NO_COLOR` 时不带颜色。
- `info` 默认输出识别结果（`Detected adapter: UTools-SI104, protocol 1.3.3`）、一行总览（`iic 0 master  iic 1 master  iic 2 slave 0x42  iic 3 master  vcc on, 3090 mV`）和一句 `--verbose` 提示。总览里只有已初始化的从机算从机，其余通道都按主机显示，和主机命令的实际行为一致。`info --verbose` 分块输出适配器信息、运行时计数器、SPI、会话通道的能力与上限及状态、VCC。`info --iic N` 只查询并显示该通道状态；需要供电信息时用 `vcc`。查询失败会显示 `Unavailable`，退出码 1。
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

全局开关，写在命令前后都可以，也可以在启动 shell 时给出（`si104 --json`）。每个 JSON 对象都带 `schema_version: 1`、`ok` 和 `exit_code`。命令失败时还带 `error` 对象，包含机器可读的错误类别和消息；设备错误的数值码也有独立的数字 / 布尔字段。原有结果字段以及人类可读的 `errors`、`hints` 和设备错误文本字段继续保留。

JSON 模式下，命令结果和参数、配置、脚本、设备错误都只在标准输出写一行 JSON；帮助、补全脚本、shell 启动摘要以及 `ch`、`addr` 等 shell 命令仍输出文本。

```
{"data_hex":"11223344","exit_code":0,"ok":true,"schema_version":1,"size":4}
{"addresses":["0x42","0x45"],"exit_code":0,"found":2,"ok":true,"schema_version":1}
{"blocks":{"vcc":{"adc":"3162 mV","output":"yes","threshold":"1000 mV","valid":"yes"}},"exit_code":0,"ok":true,"rx_bytes":2,"rx_hex":"1122","schema_version":1}
{"backend":"0","code":"-10 (device rejected the request)","completion_unknown":"true","error":{"backend_code":0,"completion_unknown":true,"device_code":-10,"firmware_status":7,"kind":"device","messages":["[register read] device rejected command (status=7)"]},"errors":["[register read] device rejected command (status=7)"],"exit_code":1,"firmware_status":"7 (IO_ERROR)","hints":["the target did not ACK or the bus errored - check the address and wiring","completion_unknown=true - the transfer may have hit the bus; verify device state before re-sending"],"ok":false,"schema_version":1}
```

- **`ok` 和 `exit_code`**：每条命令都有，和进程退出码一致。
- **顶层键**：`key=value` 行和状态块的字段，键名是屏幕上的名字，块里的标签转成 snake_case（`Register width` → `register_width`）。只有一组输出时它就在顶层；有多组时 `key=value` 行留在顶层，带标题的块各成一个对象放进 `blocks`，以标题命名，例如 `blocks.i2c_channel_0_status.role`。
- **值**：命令给出的数量是数字（`size`、`found`、`written_bytes`、`words`），其余是屏幕上的原文（`"3218 mV"`、`"0x42"`）。类型不由文本推断，`data_hex` 的 `11223344` 是字符串。
- **数组**：`scan` 的 `addresses` 是数组。`list` 另有 `adapters`（每台一个对象：`serial`、`vid`、`pid`、`bus`、`device`），`info` 另有 `model`、`protocol`、`channels`、`vcc`，完整的 `info --verbose` 另有 `runtime_counters`，下标就是位置序号。
- **`results`**：不是 `key=value` 的结果行原样放进数组，例如 `["ch2 reset"]`，以及 `list` 的每一行。
- **`errors`、`hints`**：保留原有命令输出字段；一般命令的 `errors` 是消息数组，`watch` 汇总对象中的 `errors` 是错误次数。统一读取错误消息请用 `error.messages`。设备错误原有的 `code`、`backend`、`firmware_status`、`completion_unknown` 文本字段继续位于顶层。
- **`error`**：失败时的结构化错误对象。`kind` 可能是 `usage`、`argument`、`configuration`、`script`、`device`、`interrupted` 或 `command`；`messages` 始终是字符串数组。设备错误额外带数字类型的 `device_code`、`backend_code`、`firmware_status` 和布尔类型的 `completion_unknown`。原有顶层设备错误字段保持不变。
- **参数错误**（退出码 2）：命令行解析器错误（例如拼错选项或缺少必填项）和命令自身的参数检查都输出 JSON。例如 `si104 read --addr 0x45 --json` 返回 `error.kind = "usage"`；寄存器越界返回 `error.kind = "argument"`。

## 约定

- **数值**：地址、寄存器、命令和数量（`SIZE`、`--rx`、`slave read N`）接受十进制或 `0x` 前缀十六进制，只收数位，不带正负号。数据一律十六进制字节串：`0x` 可以写在整串开头，或者空格分开的每一段各带一个（`write 0x20 0xca 0xfe`），同一段里重复是笔误；中间带空格的 `--tx` 要整体加引号。地址不带 `0x` 且不小于 10 时，命令会提示它被按十进制读成了哪个十六进制值（`42` 是 `0x2A`），因为数据手册上的 I2C 地址是十六进制。
- **退出码**：0 成功，1 设备错误，2 参数错误。回复长度不足以解码时也算设备错误。
- **USB 接口号即功能面**：0-3 是 I2C 通道，4 是 SPI，5 是维护。VCC 和通道状态命令走 I2C 接口。
- **主机命令不碰从机通道**：`i2c`、`scan`、`read`、`write` 遇到从机通道会直接拒绝，并提示释放方法。固件可能让从机卡住总线；先用 `reset --ch N` 或重新配置从机恢复。实测过程见 `VERIFICATION.md`。
- **`--timeout`**：整笔事务的时间预算，必须覆盖线上传输时间。例如 100k 下传 512 字节约需 47 ms。I2C 命令（含 `slave`）的范围是 0..60000 ms，0 表示固件默认的 1000；纯数字是毫秒，也可以写 `500ms`、`2s`。越界按参数错误处理，退出码 2，SDK 自己也只接受到 60000。`i2c`、`read`、`write`、`spi`、`spitx` 等适配器回复的 USB 期限跟着它走（再加 1.5 s，默认仍是 3 s），为的是卡死的总线上先到期的是你设的超时，而不是第 3 秒的 USB 超时。厂商手册同样要求 USB 超时大于总线超时并留出余量。
- **从机拉住总线（时钟拉伸）**：主机不放弃，等到 `--timeout` 才报 `firmware_status=8 (TIMEOUT)`；在此之前线被放开，事务马上继续。2026-12-05 用固件的坏状态模拟“拉住再放开”实测过，见 `VERIFICATION.md`。手册说四路 I2C 由同一工作任务处理，某一路阻塞事务可能延后其他通道；实测等待期间复位另一条通道的命令没有被延后。还没验证的：拉住的是 SCL 还是 SDA，放开后数据是否正确，见「未验证」。
- **扫描**：只有 `code=-10` 且 `firmware_status` 为 7（官方名 `IO_ERROR`，扫描时就是没有器件应答）才算该地址无器件。超时也可能意味着总线卡死，所以会中止扫描并报告中止位置和此前找到的地址。这条固件的普通 NACK 都带 `completion_unknown=true`，所以它不作为中止条件。
- **错误计数**：`info --verbose` 里通道状态的 `Transactions` 行写成 `N (M errors)`，`M` 把 NACK 也算进去，每扫一个没人应答的地址加一，所以它后面会跟一句说明。实测总线上只有一个器件时，扫一遍全范围增加 111。
- **寄存器访问**：用一次 `i2c_transfer` 完成，先发指针字节，写后读靠 repeated START。没有使用 crate 的 `i2c_read_buffer` / `i2c_write_buffer`，固件 1.3 会拒绝它们。`write` 必须给出 `DATA`；只想设置指针、不写数据，用 `i2c --tx <指针字节>`。
- **SPI 参数**：时钟 50 kHz–40 MHz（`--hz` 可带 `k` / `m` 后缀）、`--timeout` 1..60000 ms、`--cpol` / `--cpha` 各为 0 或 1，和 MCP server 的入口校验一致；越界按参数错误处理，退出码 2。字长大于 8 位时，发送字节数和 `--rx` 必须是整字（每字 ⌈位数 / 8⌉ 字节）。
- **`--reg16`**：指针发 2 个字节，高字节在前。
- **`--addr10`**：`i2c`、`read`、`write` 对 10 位器件地址显式启用此选项；省略时仍按 7 位地址校验。当前回环夹具只覆盖 7 位地址，10 位寄存器访问尚未真机验证。
- **从机**：只有 `slave configure ADDRESS` 和 `map FILE` 会把通道变成从机。首次 `configure` 必须给出地址，模式默认 raw，速率默认会话速率。`slave` 不带 `--ch` 时作用于会话通道；会话通道是主机时，适配器上恰好只有一个从机通道就用它，并打一行说明用的是哪个通道，没有从机或有不止一个则报错并以 2 退出（有多个时列出各个从机通道）。`slave configure ADDRESS` 除外：它就是把会话通道配成从机。这样忘了写 `--ch` 也不会把正在用的主机通道变成从机。`slave write DATA`、`slave read [SIZE]`、`slave push DATA`、`slave pop [SIZE]` 只对已经是从机的通道生效，沿用当前设置；`slave configure ADDRESS` 改地址，`--rate` 改速率。指针宽度同模式时继承，换模式默认 8 位；`--reg16` 开 16 位。`--data16`、`--big-endian` 每次都重新配置。
- **寄存器映射文件**：TOML 文本包含 `[slave]` 和 `[[registers]]`。每个区块的 `address`、`len`、`access`、`data` 描述连续寄存器；`len` 必须等于数据字节数，区块不能重叠或超出 `0xFF`。`access` 可为 `rw`、`ro`、`wo`；未定义地址默认 `deny`，映射默认值是 `0x00`。`max_rate_hz` 配置从机的工作速率上限，主机加载和访问时不能超过它。加载时写入 256 字节并读回核对；不一致则报出首个地址，不启用 shell 映射。加载中途失败时通道可能已改变，先用 `info --iic N` 检查，再重试或复位。`ro/wo/deny` 是当前 shell 的 `read` / `write` 检查，并非硬件权限；底层 `i2c` / `raw` 和外部主机不受限制。新 shell 需重新加载映射。

```toml
[slave]
channel = 2
address = 0x42
mode = "register"
register_width = 8
max_rate_hz = 100000
default_value = 0x00
default_access = "deny"

[[registers]]
address = 0x00
len = 4
access = "rw"
data = [0xCA, 0xFE, 0xBA, 0xBE]
```

先把 shell 留在主机通道，再加载文件；加载会通过主机通道初始化从机寄存器：

```text
ch 0
map examples/slave-register.toml
write 0x00 11 22
read 0x00 4
```

加载映射后适配器固定在当前会话，切换 profile 不会改变它。对映射所属从机执行 `slave` 操作或 `reset`，以及用 `adapter` 切换适配器后，shell 会撤销已加载的权限映射；需要继续按文件权限读写时重新执行 `map FILE`。

- **raw 从机要先读再扫**：主机对 raw 从机做一次读操作（扫描时对它地址的那次 1 字节探测也算），会丢掉从机里还没被 `slave read` 取走的接收数据。实测主机写入 `feedface` 后，先探测一个空地址再读从机仍是 `feedface`；先对从机读 1 字节再读从机就是空的。这是固件行为，MCP server 同样如此。
- **从机缓冲的方向**：raw 从机上，主机读到的是 `slave write` 装进发送缓冲的数据（没装过就是 0），不是主机刚写进来的；主机写来的数据要用 `slave read` 取。所以要“写完回读”，用寄存器模式从机（`--logic register`）配 `read` / `write`。
- **`push` / `pop`**：属于 mailbox 操作。不带 `--logic` 时自动按 mailbox 模式配置；指定 `--logic 2`（寄存器模式）会报参数错误。mailbox 模式下主机纯写的第一个字节是指针，其余字节才进邮箱。
- **`NO_POWER`**（`firmware_status=11`）：共享 VCC 默认关闭，先执行 `si104 vcc --on`。带设置开关的 `vcc` 执行后会回读状态，回读与请求不一致时 exit 1。

对 SI104 自己的寄存器模式从机，16-bit 指针只有高字节为 `0x00` 的第 0 页默认可用。其它高字节要先用 `raw <通道> 0x1C <槽><高字节>` 做页映射，否则读为 0、写被忽略（技术手册 §8）。外部器件的 16-bit 寄存器地址不受此限。

真机上，对 SI104 自己的寄存器模式从机**单次写 320 B 以上**，可能让适配器进入设备级故障，几分钟后自行恢复（它的寄存器镜像按 256 字节一页寻址，自增不跨页）。工具不拦截：`write` 和 `i2c --tx` 写入 320 B 以上时先给一行 `hint:`。这是对 SI104 自身从机实测到的，对其它器件是否同样触发没有测过。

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

功能测试覆盖从机收发、寄存器读写、寄存器映射（`map` 的加载核对、权限和速率上限）、速率、profile、主机拦截、SPI、shell、日志、JSON、脚本、watch 和 VCC 错误等。脚本测试使用回环通道，结束时复位从机通道。

每次改动在硬件上验证了什么，按时间先后记在 [`VERIFICATION.md`](VERIFICATION.md)。

### 未验证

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
- **卡死总线上 `--timeout` 大于 3 秒**：在被拉住的总线上实测 `--timeout 500 / 2000 / 3000` 都在所设的时间报固件的 TIMEOUT（3000 时 USB 期限是 4.5 秒，先到期的是固件）；更长的超时没有测。
- **时钟拉伸的两点**：拉住的是 SCL 还是 SDA（没有示波器），放开后数据是否正确（实验用的从机本身返回的不是寄存器内容）。接一个会拉伸的器件，或用跳线把 SCL 对地短接再松开，就能确认。
- **功能测试在 Windows Git Bash 上**：命令语法整理之后整套只在 macOS 上跑过；`== scripts` 和 `== register map` 两节的路径转换分支没在 Git Bash 上跑过。
- **`watch --json` 和脚本在 Windows 批处理里的用法**：只在 POSIX shell 下验证过。
- **干净机器上的运行**：需要 VC++ Redistributable，未实测。
