# wps-rs

用 Rust 解析 WPS Office / MS Office 二进制文档的开源工具（净室实现）。

## 已实现

- `cfb-reader`：复合文档（CFB/OLE2）容器解析
  - 512/4096 字节扇区、DIFAT、FAT、miniFAT、目录红黑树、mini 流
  - API：`CompoundFile::parse`、`entries()`、`stream_by_path()`
- `wpsdump`：命令行检查器
  ```
  wpsdump detect <file>              # 识别 .doc/.xls/.ppt/.wps/.et/.dps
  wpsdump list <file>                # 列出全部存储与流
  wpsdump stream <file> <path> [n]   # 十六进制查看某个流
  wpsdump fib <file>                 # 打印 FIB 与 piece table
  wpsdump text <file> [--raw]        # 抽取正文文本
  wpsdump sheet <file> [idx] [rows]  # 列出工作表 / 按行列输出单元格
  wpsdump slides <file> [max]       # 按页输出幻灯片文字
  wpsdump records <file> [depth]    # 打印 MS-PPT 记录树
  ```

## 已验证

对 WPS Office 12.1.0.29690 自带模板实测通过：

```
newfile.wps  -> WordDocument / 0Table / Data
newfile.et   -> Workbook / ETExtData
newfile.dps  -> PowerPoint Document / Current User
newfile.doc  -> 与 .wps 流布局一致
newfile.xls  -> 与 .et 一致（含 ETExtData）
newfile.ppt  -> 与 .dps 一致
```

结论：WPS 自有格式是 CFB 容器 + MS 格式同构流，`.et` 额外带私有扩展流 `ETExtData`。
详见 [docs/REVERSE-WPS.md](docs/REVERSE-WPS.md)。

### 文本抽取实测

`secdoctemplate.doc`（WPS 自带私密文档模板）正文完整读出：

```
* 此文件仅WPS能打开，操作当前文件会造成文件损坏
• 此文件为私密文档，请使用WPS Office打开
个人用户：访问WPS官方网站下载  http://www.wps.cn
企业用户：请联系企业管理员获取最新版本
· 请勿对文件进行任何操作
对文件进行编辑或另存为操作，会导致数据丢失，无法恢复
```

### 表格读取实测

`family_deposit_management_system.ett`（WPS 自带家庭存款管理模板）：

```
$ wpsdump sheet family_deposit_management_system.ett
2 sheet(s):
  [0] 家庭存款管理系统   113 cell(s), 25 row(s) x 19 col(s)
  [1] 存款利率表        27 cell(s), 6 row(s) x 9 col(s)

$ wpsdump sheet family_deposit_management_system.ett 0 6
# 家庭存款管理系统 (113 cells)
          家  庭  存  款  管  理  系  统
          存款总计      利息合计    所有存款本息合计
          存款日期 月 日 存款类型   一年定期 二年定期 三年定期 五年定期 …
```

### 幻灯片抽取实测

`general.dpt`（WPS 自带通用演示模板）：

```
$ wpsdump slides general.dpt 3
8 slide(s):
  [1]
      通  用
      副标题
  [2]
      介 绍
      作简短的自我介绍
      以精炼且颇具创意的开场白引出所需讨论的主题
```

## 构建

```bash
# Windows 无 MSVC 时使用 GNU 工具链
rustup toolchain install stable-x86_64-pc-windows-gnu --profile minimal
RUSTFLAGS="-C link-self-contained=yes" cargo +stable-x86_64-pc-windows-gnu build --release
```

## 路线图

- [x] CFB 容器
- [x] 格式识别与流浏览
- [x] `.wps` / `.doc` 文本抽取（FIB / piece table）
- [x] `.et` / `.xls` 单元格读取（BIFF8 + SST）
- [x] `.dps` / `.ppt` 幻灯片文字（MS-PPT 记录流）
- [ ] OOXML 读写

## 许可

MIT OR Apache-2.0

本项目不含任何 WPS Office 的代码或资源，仅依据公开规范解析文件格式。
