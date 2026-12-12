# WPS Office 静态分析记录

分析对象：`D:\WPS Office\12.1.0.29690`（v12.1.0.29690）
分析方式：纯静态——文件结构、导入表、容器格式。未运行、未调试、未抓网络。

## 1. 安装拓扑

```
D:\WPS Office\12.1.0.29690\
├── office6\        主程序与全部模块（wps.exe / et.exe / wpp.exe / wpspdf.exe）
├── utility\        卸载器、crcmap.dat、installfilelist.dat、diffbase\（上一版本备份）
├── wtoolex\        更新器（wpsupdate.exe / updateself.exe / updatepolicy.exe）
└── clitool\
```

## 2. 技术栈

| 证据 | 结论 |
|---|---|
| `libEGL.dll`、`libGLESv2.dll`、`*.rcc`、`*.kuip` 皮肤/主题包 | UI 是 **Qt**（Qt 资源 `.rcc` + 自研皮肤格式 `.kuip`） |
| `addons\cef\icudtl.dat`、`v8_context_snapshot.bin` | 内嵌 **CEF/Chromium**，承载网页型组件 |
| 主程序仅 1.2 MB，导入表只有 371 个函数、15 个 DLL | **薄启动器**，真实逻辑在核心 DLL |
| `krpt.dll` 被 wps.exe 导入 | 启动期走自研运行时/保护层 |

## 3. 核心模块（按体积）

| 模块 | 大小 | 推测职责 |
|---|---|---|
| `wpscore.dll` | 29.8 MB | 文字排版引擎核心 |
| `kso.dll` | 27.6 MB | 公共框架（对象模型/UI 基础） |
| `etcore.dll` | 26.8 MB | 表格计算引擎 |
| `kufepdfcommon.dll` | 26.5 MB | 固定版式（PDF）公共层 |
| `kshell.dll` | 25.7 MB | Shell 集成 |
| `wpsmain.dll` | 16.0 MB | 文字主逻辑 |
| `etmain.dll` | 18.3 MB | 表格主逻辑 |
| `qingnse64.dll` | 15.9 MB | 命名空间 Shell 扩展（云文档） |
| `ufdcore.dll` / `ufdmain.dll` | 5.0 / 11.6 MB | 固定版式文档（PDF）引擎 |

辅助进程：`wpscloudsvr.exe`（登录/云存储）、`wpscenter.exe`、`kcrashdumper.exe`、`transerr.exe`。

## 4. 文件格式（重点）

用 `wpsdump` 解析安装包自带模板（`office6\mui\zh_CN\templates\newfile.*`）：

| 文件 | 容器 | 流 |
|---|---|---|
| `newfile.wps` | CFB | `WordDocument` 3635、`0Table` 1838、`Data` 0、`SummaryInformation`、`DocumentSummaryInformation` |
| `newfile.doc` | CFB | 同上（与 .wps **完全一致**） |
| `newfile.et` | CFB | `Workbook` 16747、**`ETExtData` 594**、`SummaryInformation`、`DocumentSummaryInformation` |
| `newfile.xls` | CFB | `Workbook`、`ETExtData`、`CompObj`、`SummaryInformation`… |
| `newfile.dps` | CFB | `PowerPoint Document` 3841、`Current User`、`SummaryInformation`… |
| `newfile.ppt` | CFB | 同上 |

**结论：**

1. `.wps` 与 `.doc` 的流布局一致 → WPS 文字格式是 **MS-DOC 结构**（FIB + 表流），不是独立私有容器。
2. `.dps` 与 `.ppt` 一致 → 基于 **MS-PPT** 记录流。
3. `.et` 与 `.xls` 一致 → 基于 **BIFF8**，并额外带一个 WPS 私有流 **`ETExtData`**（表格扩展数据）。
4. 因此“重写 WPS 格式”可以复用公开规范：[MS-CFB]、[MS-DOC]、[MS-XLS]、[MS-PPT]。

## 5. Rust 重写路线

| 阶段 | 内容 | 状态 |
|---|---|---|
| 1 | `cfb-reader`：复合文档容器（header/DIFAT/FAT/目录树/miniFAT/mini 流） | ✅ 完成，6 个真实模板全部解析成功 |
| 2 | `wpsdump`：容器检查 CLI（list / detect / stream） | ✅ 完成 |
| 3 | `.wps` 文本抽取：FIB → piece table → 文本 | ✅ 完成（中文正文已验证） |
| 4 | `.et` 单元格读取：BIFF8 BOF/BOUNDSHEET/SST/LABELSST/NUMBER/RK + `ETExtData` | ✅ 完成（中文表头与数值已验证） |
| 5 | `.dps` 幻灯片遍历：MS-PPT 记录流 | ✅ 完成（`general.dpt` 8 页文字已验证） |
| 6 | OOXML（docx/xlsx/pptx）读写 | 🚧 待做 |

## 6. 边界

- 不复制 WPS 的二进制、皮肤资源、字体、字符串表。
- 不还原授权/激活/云服务鉴权。
- 只依据公开文件格式规范与可观察的文件结构实现解析器。

[MS-CFB]: https://learn.microsoft.com/openspecs/windows_protocols/ms-cfb/
[MS-DOC]: https://learn.microsoft.com/openspecs/office_file_formats/ms-doc/
[MS-XLS]: https://learn.microsoft.com/openspecs/office_file_formats/ms-xls/
[MS-PPT]: https://learn.microsoft.com/openspecs/office_file_formats/ms-ppt/
