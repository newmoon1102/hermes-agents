# Skill library audit — ~/.claude/skills/, ~/.claude/agents/, ~/.claude/plugins/synced/2e31f4d2-…_9be60d2e-…/

Ký hiệu đường dẫn dùng trong báo cáo (để bảng gọn):
- `UP` = `C:\Users\ChungVD1\.claude\plugins\synced\2e31f4d2-ae95-41b7-a6ca-2882666972ed_9be60d2e-f645-4499-b803-31c81c894ac3` (skill user upload "My Uploads" + 3 plugin từ anthropic-plugin-directory)
- `SB` = `C:\Users\ChungVD1\.claude\skills\synced\2e31f4d2-ae95-41b7-a6ca-2882666972ed_9be60d2e-f645-4499-b803-31c81c894ac3` (built-in anthropic-skills của account hiện tại)
- `SO` = `C:\Users\ChungVD1\.claude\skills\synced\006fe39c-37d2-4ae6-8335-67852e802440_a32da2d1-3375-4670-90d2-e73e921cf434` (một thư mục sync khác, `manifest.json` lastUpdated cũ hơn; `fpt-slide-generator`, `token-optimizer` trong đây không có trong danh sách skill của session hiện tại)
- `AG` = `C:\Users\ChungVD1\.claude\agents`

## Summary
- Đã quét: **111 file** = 78 `SKILL.md` (63 đang load + 15 trong `skills/.trash`) + 33 file trong thư mục `agents/` (19 agent OMC trong `AG`, 8 agent plugin code-modernization, 6 file prompt phụ của built-in `skill-creator` ×2 bản sync). Chi tiết từng dòng ở Inventory.
- Theo owner: user-synced 22 (16 My Uploads trong `UP` + 6 trong `SO`), plugin 25 (engineering 10, design 7, code-modernization 8), plugin-copy OMC 20 (19 agent + `omc-reference`), built-in 29, `.trash` 15 (không load, không đánh giá).
- Cụm đã xét: 6 (4 cụm được giao + "bản sync 006fe" + "agent OMC"). Hành động đề xuất: 9 (3 merge, 5 fix description, 1 ghi nhận agent).
- **Top 3 hành động:**
  1. **A1** — Gộp `ja-business-translator` + `ja-internal-comms-translator`: cả hai cùng nhận đúng câu trigger "chuyển sang tiếng Nhật trong trao đổi nội bộ" → Claude chọn ngẫu nhiên giữa hai bộ quy tắc gần trùng.
  2. **A2** — Gộp `japanese-doc-style-checker` + `ja-ai-style-humanizer` thành `ja-doc-review` (2 pass): cùng trigger "rà soát trước khi gửi khách", và description của checker dài 1113 ký tự (> 1024).
  3. **A3** — Gộp `usdjpy-analysis` + `usdjpy-top-down-trade-analysis`: thân ~70 dòng giống hệt nhau, chỉ khác Bước 0 (tự lấy chart hay dùng ảnh user gửi).

### Quyết định cho các cụm được giao (C3)
| Cụm | Thành viên | Quyết định |
|---|---|---|
| Viết tiếng Nhật | ja-business-translator, ja-internal-comms-translator, japanese-doc-style-checker, ja-ai-style-humanizer | **merge** 4 → 2: dịch/viết câu (A1) và rà soát file tài liệu (A2). Không gộp thành 1 vì đầu vào khác hẳn (câu trong chat vs file Office cần sửa tại chỗ). |
| USDJPY | usdjpy-analysis, usdjpy-top-down-trade-analysis | **merge** (A3) |
| App requirement / docs | mainframe-migration-design-doc, rpa-bd-dd-jp, gyomu-flow-generator, cobol-aim-crud-analyzer, api-contract-generator, smart-document-chunker (+ built-in docs/docx) | **keep**; **fix description** `rpa-bd-dd-jp` (A4) và `smart-document-chunker` (A5). `app-requirement-analysis` **không nằm dưới root nào được giao** (đã `find` toàn bộ `~/.claude` — không có thư mục này) → không đánh giá được. |
| orchestrate / token-context-optimizer / project-init | 3 skill trong `UP` | **keep** — ranh giới rõ; chỉ **fix description** `token-context-optimizer` (A6) để thêm trigger tiếng Việt. |

## Inventory
Cột "desc chars" tính bằng `wc -m` trên giá trị `description` trong frontmatter; "body chars" = `wc -c` cả file; "support files" = số file khác trong thư mục skill (agent = 0).

| name | owner (user/plugin/built-in) | desc chars | body chars | support files | findings |
|---|---|---|---|---|---|
| analyst | plugin-copy (OMC 4.9.3) | 56 | 5443 | 0 | trùng byte với plugins/cache/omc/oh-my-claudecode/4.9.3/agents; không có tools:; không theo template orchestrate; |
| architect | plugin-copy (OMC 4.9.3) | 60 | 6886 | 0 | trùng byte với plugins/cache/omc/oh-my-claudecode/4.9.3/agents; không có tools:; không theo template orchestrate; |
| code-reviewer | plugin-copy (OMC 4.9.3) | 148 | 12055 | 0 | trùng byte với plugins/cache/omc/oh-my-claudecode/4.9.3/agents; không có tools:; không theo template orchestrate; |
| code-simplifier | plugin-copy (OMC 4.9.3) | 172 | 4423 | 0 | trùng byte với plugins/cache/omc/oh-my-claudecode/4.9.3/agents; không có tools:; không theo template orchestrate; |
| critic | plugin-copy (OMC 4.9.3) | 83 | 21449 | 0 | trùng byte với plugins/cache/omc/oh-my-claudecode/4.9.3/agents; không có tools:; không theo template orchestrate; |
| debugger | plugin-copy (OMC 4.9.3) | 99 | 9066 | 0 | trùng byte với plugins/cache/omc/oh-my-claudecode/4.9.3/agents; không có tools:; không theo template orchestrate; |
| designer | plugin-copy (OMC 4.9.3) | 57 | 5768 | 0 | trùng byte với plugins/cache/omc/oh-my-claudecode/4.9.3/agents; không có tools:; không theo template orchestrate; |
| document-specialist | plugin-copy (OMC 4.9.3) | 45 | 7192 | 0 | trùng byte với plugins/cache/omc/oh-my-claudecode/4.9.3/agents; không có tools:; không theo template orchestrate; |
| executor | plugin-copy (OMC 4.9.3) | 54 | 7441 | 0 | trùng byte với plugins/cache/omc/oh-my-claudecode/4.9.3/agents; không có tools:; không theo template orchestrate; |
| explore | plugin-copy (OMC 4.9.3) | 62 | 7401 | 0 | trùng byte với plugins/cache/omc/oh-my-claudecode/4.9.3/agents; không có tools:; không theo template orchestrate; |
| git-master | plugin-copy (OMC 4.9.3) | 84 | 4680 | 0 | trùng byte với plugins/cache/omc/oh-my-claudecode/4.9.3/agents; không có tools:; không theo template orchestrate; |
| planner | plugin-copy (OMC 4.9.3) | 60 | 8496 | 0 | trùng byte với plugins/cache/omc/oh-my-claudecode/4.9.3/agents; không có tools:; không theo template orchestrate; |
| qa-tester | plugin-copy (OMC 4.9.3) | 68 | 5093 | 0 | trùng byte với plugins/cache/omc/oh-my-claudecode/4.9.3/agents; không có tools:; không theo template orchestrate; |
| scientist | plugin-copy (OMC 4.9.3) | 47 | 5386 | 0 | trùng byte với plugins/cache/omc/oh-my-claudecode/4.9.3/agents; không có tools:; không theo template orchestrate; |
| security-reviewer | plugin-copy (OMC 4.9.3) | 84 | 9023 | 0 | trùng byte với plugins/cache/omc/oh-my-claudecode/4.9.3/agents; không có tools:; không theo template orchestrate; |
| test-engineer | plugin-copy (OMC 4.9.3) | 76 | 6502 | 0 | trùng byte với plugins/cache/omc/oh-my-claudecode/4.9.3/agents; không có tools:; không theo template orchestrate; |
| tracer | plugin-copy (OMC 4.9.3) | 132 | 11162 | 0 | trùng byte với plugins/cache/omc/oh-my-claudecode/4.9.3/agents; không có tools:; không theo template orchestrate; |
| verifier | plugin-copy (OMC 4.9.3) | 70 | 5806 | 0 | trùng byte với plugins/cache/omc/oh-my-claudecode/4.9.3/agents; không có tools:; không theo template orchestrate; |
| writer | plugin-copy (OMC 4.9.3) | 73 | 4264 | 0 | trùng byte với plugins/cache/omc/oh-my-claudecode/4.9.3/agents; không có tools:; không theo template orchestrate; |
| architecture | plugin (engineering) | 282 | 2410 | 0 | — |
| code-review | plugin (engineering) | 250 | 4285 | 0 | — |
| debug | plugin (engineering) | 260 | 4074 | 0 | — |
| deploy-checklist | plugin (engineering) | 244 | 2389 | 0 | — |
| documentation | plugin (engineering) | 270 | 1507 | 0 | — |
| incident-response | plugin (engineering) | 266 | 5669 | 0 | — |
| standup | plugin (engineering) | 248 | 3315 | 0 | — |
| system-design | plugin (engineering) | 248 | 1310 | 0 | — |
| tech-debt | plugin (engineering) | 234 | 1458 | 0 | — |
| testing-strategy | plugin (engineering) | 236 | 1279 | 0 | — |
| architecture-critic | plugin (code-modernization) | 179 | 3426 | 0 | — |
| business-rules-extractor | plugin (code-modernization) | 230 | 3781 | 0 | — |
| legacy-analyst | plugin (code-modernization) | 224 | 3707 | 0 | — |
| scaffolder | plugin (code-modernization) | 231 | 2282 | 0 | — |
| security-auditor | plugin (code-modernization) | 153 | 4916 | 0 | — |
| test-engineer | plugin (code-modernization) | 151 | 4691 | 0 | — |
| uplift-migrator | plugin (code-modernization) | 397 | 4889 | 0 | — |
| version-delta-analyst | plugin (code-modernization) | 559 | 7823 | 0 | — |
| accessibility-review | plugin (design) | 260 | 4278 | 0 | — |
| design-critique | plugin (design) | 271 | 3923 | 0 | — |
| design-handoff | plugin (design) | 241 | 3953 | 0 | — |
| design-system | plugin (design) | 271 | 5600 | 0 | — |
| research-synthesis | plugin (design) | 265 | 3014 | 0 | — |
| user-research | plugin (design) | 246 | 1751 | 0 | — |
| ux-copy | plugin (design) | 271 | 3436 | 0 | — |
| api-contract-generator | user-synced (My Uploads) | 561 | 4961 | 3 | — |
| cobol-aim-crud-analyzer | user-synced (My Uploads) | 953 | 9752 | 5 | — |
| gyomu-flow-generator | user-synced (My Uploads) | 658 | 10659 | 8 | — |
| ja-ai-style-humanizer | user-synced (My Uploads) | 479 | 7957 | 2 | — |
| ja-business-translator | user-synced (My Uploads) | 803 | 6450 | 0 | — |
| ja-internal-comms-translator | user-synced (My Uploads) | 263 | 5816 | 0 | — |
| japanese-doc-style-checker | user-synced (My Uploads) | 1113 | 8207 | 2 | desc>1024; |
| jp-receipt-extractor | user-synced (My Uploads) | 744 | 8206 | 4 | — |
| mainframe-migration-design-doc | user-synced (My Uploads) | 262 | 22243 | 0 | — |
| orchestrate | user-synced (My Uploads) | 388 | 20714 | 3 | — |
| project-init | user-synced (My Uploads) | 241 | 13299 | 0 | — |
| rpa-bd-dd-jp | user-synced (My Uploads) | 892 | 8869 | 4 | — |
| smart-document-chunker | user-synced (My Uploads) | 743 | 8213 | 2 | — |
| token-context-optimizer | user-synced (My Uploads) | 281 | 5536 | 0 | — |
| usdjpy-analysis | user-synced (My Uploads) | 474 | 8245 | 0 | — |
| usdjpy-top-down-trade-analysis | user-synced (My Uploads) | 164 | 5681 | 0 | — |
| mainframe-migration-design-doc | trash (không load) | 262 | 22243 | 0 | bản cũ trong .trash; |
| gyomu-flow-generator | trash (không load) | 658 | 10659 | 8 | bản cũ trong .trash; |
| usdjpy-analysis | trash (không load) | 474 | 8245 | 0 | bản cũ trong .trash; |
| ja-internal-comms-translator | trash (không load) | 263 | 5816 | 0 | bản cũ trong .trash; |
| artifact-emulator | trash (không load) | 733 | 20331 | 8 | bản cũ trong .trash; |
| japanese-doc-style-checker | trash (không load) | 1113 | 8207 | 2 | bản cũ trong .trash; desc>1024; |
| api-contract-generator | trash (không load) | 561 | 4961 | 3 | bản cũ trong .trash; |
| ja-ai-style-humanizer | trash (không load) | 479 | 7957 | 2 | bản cũ trong .trash; |
| ja-business-translator | trash (không load) | 803 | 6450 | 0 | bản cũ trong .trash; |
| cobol-aim-crud-analyzer | trash (không load) | 953 | 9752 | 5 | bản cũ trong .trash; |
| rpa-bd-dd-jp | trash (không load) | 892 | 8869 | 4 | bản cũ trong .trash; |
| smart-document-chunker | trash (không load) | 743 | 8213 | 2 | bản cũ trong .trash; |
| project-init | trash (không load) | 262 | 13978 | 0 | bản cũ trong .trash; |
| orchestrate | trash (không load) | 217 | 34314 | 0 | bản cũ trong .trash; body>24k; |
| usdjpy-top-down-trade-analysis | trash (không load) | 164 | 5681 | 0 | bản cũ trong .trash; |
| omc-reference | plugin-copy (OMC) | 208 | 5639 | 0 | — |
| docs | built-in (sync 006fe…) | 1011 | 1249 | 0 | — |
| docx | built-in (sync 006fe…) | 934 | 8216 | 60 | — |
| fpt-slide-generator | user-synced (sync 006fe…) | 561 | 10076 | 4 | — |
| google-workspace | built-in (sync 006fe…) | 945 | 15354 | 8 | — |
| gyomu-flow-generator | user-synced (sync 006fe…) | 658 | 11286 | 7 | — |
| import-memory | built-in (sync 006fe…) | 141 | 10689 | 0 | — |
| ja-ai-style-humanizer | user-synced (sync 006fe…) | 479 | 7957 | 2 | — |
| mainframe-migration-design-doc | user-synced (sync 006fe…) | 262 | 22243 | 0 | — |
| morning | built-in (sync 006fe…) | 339 | 18163 | 2 | — |
| pdf | built-in (sync 006fe…) | 437 | 8058 | 11 | — |
| pptx | built-in (sync 006fe…) | 962 | 29204 | 57 | body>24k; |
| skill-creator | built-in (sync 006fe…) | 319 | 36447 | 17 | body>24k; |
| analyzer | built-in | 0 | 10528 | 0 | file prompt phụ của skill-creator, không có frontmatter (không phải agent đăng ký); |
| comparator | built-in | 0 | 7287 | 0 | file prompt phụ của skill-creator, không có frontmatter (không phải agent đăng ký); |
| grader | built-in | 0 | 9030 | 0 | file prompt phụ của skill-creator, không có frontmatter (không phải agent đăng ký); |
| smart-document-chunker | user-synced (sync 006fe…) | 743 | 8213 | 2 | — |
| token-optimizer | user-synced (sync 006fe…) | 673 | 6613 | 3 | — |
| xlsx | built-in (sync 006fe…) | 954 | 9770 | 52 | — |
| built-in-browser | built-in | 819 | 6987 | 1 | — |
| chrome-browser | built-in | 751 | 5865 | 1 | — |
| computer-use | built-in | 936 | 12969 | 1 | — |
| deep-research | built-in | 570 | 13132 | 2 | marketing word; |
| docs | built-in | 1011 | 1249 | 0 | — |
| docx | built-in | 934 | 9347 | 61 | — |
| google-workspace | built-in | 958 | 17168 | 8 | — |
| import-memory | built-in | 141 | 10679 | 0 | — |
| mcp-builder | built-in | 277 | 11129 | 10 | — |
| morning | built-in | 339 | 18163 | 2 | — |
| pdf | built-in | 437 | 8058 | 11 | — |
| pptx | built-in | 962 | 29195 | 58 | body>24k; |
| skill-creator | built-in | 319 | 38455 | 17 | body>24k; |
| analyzer | built-in | 0 | 10528 | 0 | file prompt phụ của skill-creator, không có frontmatter (không phải agent đăng ký); |
| comparator | built-in | 0 | 7287 | 0 | file prompt phụ của skill-creator, không có frontmatter (không phải agent đăng ký); |
| grader | built-in | 0 | 9030 | 0 | file prompt phụ của skill-creator, không có frontmatter (không phải agent đăng ký); |
| xlsx | built-in | 954 | 10637 | 54 | — |

## Actions (ranked)

### A1 — merge (dịch / viết câu tiếng Nhật cho công việc)
- Members: `UP\ja-business-translator\skills\ja-business-translator\SKILL.md`, `UP\ja-internal-comms-translator\skills\ja-internal-comms-translator\SKILL.md`
- Why:
  - Trùng trigger trực tiếp: `ja-business-translator/SKILL.md:3` liệt kê "chuyển sang tiếng Nhật trong trao đổi nội bộ"; `ja-internal-comms-translator/SKILL.md:3` cũng dùng đúng câu đó → rủi ro chọn sai skill cao nhất trong thư viện.
  - Quy tắc lặp lại: văn phong です・ます vừa phải (`ja-business-translator:17-19` ≈ `ja-internal-comms-translator:16,23`); 検討 không dùng 研究, 本日中に/本日の終業までに (`ja-business-translator:55-57` ≈ `ja-internal-comms-translator:31,35`); không thêm romaji (`:45` ≈ `:48`); chế độ viết tài liệu (`ja-business-translator:26-38` ≈ `ja-internal-comms-translator:59-62`).
  - Kiểm tra merge: một maintainer sẽ viết đây là MỘT skill với 3 chế độ (chat/email, tài liệu, kiểm tra câu), không phải 2 skill.
- Proposed result: umbrella giữ tên **`ja-business-translator`** (tên đã ở mức class). Section map:
  - `SKILL.md` §1 Bối cảnh user (offshore VN, onsite, domain) ← `ja-internal-comms-translator:10-13`
  - §2 Chọn chế độ: chat/email · viết tài liệu · kiểm tra câu ← `ja-business-translator:10-15,26-27` + `ja-internal-comms-translator:8`
  - §3 Chat/email: です・ます, mẫu nhờ/hỏi/báo, オフショア側/お客様/オンサイト側 ← gộp `ja-business-translator:16-19` + `ja-internal-comms-translator:15-24`
  - §4 Ngữ pháp & chọn từ (viết đủ, không rút gọn khẩu ngữ, không thiếu trợ từ) ← `ja-internal-comms-translator:26-36`
  - §5 Giữ nguyên dữ liệu/thuật ngữ/ngày ← `ja-internal-comms-translator:38-42`
  - §6 Trình bày kết quả (dịch ngay, ghi chú tiếng Việt khi cần, 1 biến thể có nhãn, không bịa) ← hợp nhất `ja-business-translator:40-46` + `ja-internal-comms-translator:44-50`, mỗi quy tắc giữ 1 lần
  - §7 Kiểm tra/sửa câu tiếng Nhật ← `ja-internal-comms-translator:52-57`
  - §8 Viết tài liệu (である調, không keigo, 体言止め, giữ số thứ tự, ：/－) ← `ja-business-translator:26-38` + `ja-internal-comms-translator:59-62`
  - `references/glossary.md` ← bảng thuật ngữ `ja-business-translator:48-64` hợp nhất với danh sách từ `ja-internal-comms-translator:30-35` (bỏ dòng trùng)
- Description mới (EN, 590 ký tự):
  > Translate, write or fix Japanese for VN–JP IT offshore work: chat/email to Japanese clients or onsite (です・ます, light business keigo), technical document lines (である調, 体言止め), and grammar/vocabulary checks of Japanese sentences. Use when the user says "chuyển sang tiếng Nhật", "dịch sang tiếng Nhật", "chuyển sang tiếng Nhật trong trao đổi nội bộ", "chuyển sang tiếng Nhật trong viết tài liệu", "kiểm tra ngữ pháp, từ vựng câu tiếng Nhật", "viết mail tiếng Nhật", "日本語にして", or pastes a Vietnamese/English sentence to put into Japanese. Not for reviewing whole .docx/.pptx/.xlsx files (use ja-doc-review).
- Knowledge at risk: các ví dụ đã dùng thật (`ja-business-translator:21-24,34-38`); quy tắc "không bịa thêm thông tin" (`ja-internal-comms-translator:50`); tên người giữ chữ Việt + さん (`:36`); chuyển ngày 6/11 → 11月6日 (`:41`); quy tắc trả lời khớp câu hỏi (`:57`).

### A2 — merge (rà soát file tiếng Nhật trước khi gửi khách)
- Members: `UP\japanese-doc-style-checker\skills\japanese-doc-style-checker\SKILL.md` (+ `references/style-conversion.md`, `references/real-examples.md`), `UP\ja-ai-style-humanizer\skills\ja-ai-style-humanizer\SKILL.md` (+ `references/patterns_ja.md`, `scripts/detect_ai_patterns.py`)
- Why:
  - Trùng trigger: "rà soát trước khi gửi khách hàng" (`japanese-doc-style-checker/SKILL.md:3`) và "rà soát trước khi gửi khách Nhật" (`ja-ai-style-humanizer/SKILL.md:3`); "check văn phong" (checker:3) vs "check văn phong AI" (humanizer:3).
  - Hai skill tự mô tả là bổ sung nhau và nên chạy nối tiếp (`ja-ai-style-humanizer:15`); `mainframe-migration-design-doc/SKILL.md:10` cũng yêu cầu chạy cả hai → thực tế là một quy trình 2 pass trên cùng file, cùng định dạng báo cáo (bảng 位置 | 修正前 | 修正後 | lý do: checker:47-51, humanizer:75).
  - Mâu thuẫn tiềm ẩn: checker ép である調 cho mọi câu (`:23-29`) trong khi humanizer giữ です・ます cho メール (`:21`). Gộp lại buộc phải có một quy tắc "loại tài liệu quyết định 文体".
  - Description checker 1113 ký tự > 1024 (`japanese-doc-style-checker/SKILL.md:3`) → phần đuôi có thể bị cắt.
- Proposed result: umbrella **`ja-doc-review`**. Section map:
  - `SKILL.md` §Nguyên tắc: không đổi nghĩa/sự thật, giữ thuật ngữ dự án, giữ format, lưu `_reviewed` không ghi đè, loại tài liệu quyết định 文体 (設計書/報告書 → である調; メール → です・ます) ← checker:45-46, humanizer:20-25,31
  - §Pass 1 文書規範 (bỏ さま/様, ですます→である, 用語統一 theo 用語集/親文書, từ ngữ đơn giản) + checklist ← checker:14-37, 55-61
  - §Pass 2 AIっぽさ (立場, 主体, 構造, 語彙, 記号; chạy script; tự chấm 5 trục, < 35/50 sửa tiếp) ← humanizer:34-70
  - §Báo cáo chung + chế độ detect-only ← checker:47-53 + humanizer:72-79
  - `references/style-conversion.md` (giữ), `references/patterns_ja.md` (giữ), `scripts/detect_ai_patterns.py` (giữ); `references/real-examples.md` → chưng cất thành quy tắc trong Pass 1, bỏ phần kể lại biên bản review.
- Description mới (EN, ~720 ký tự):
  > Review and fix Japanese documents before sending them to a Japanese client (設計書, 仕様書, 報告書, 議事録, 計画書, メール; .docx/.pptx/.xlsx/.md). Pass 1 文書規範: remove keigo/さま, ですます→である調 for documents, 用語統一 against 用語集/親文書. Pass 2 AIっぽさ: remove LLM-style phrasing. Use when the user says "kiểm tra tiếng Nhật", "check văn phong", "sửa keigo", "chuẩn hóa である/だ", "bớt giọng AI", "cho giống người viết", "AIっぽさを消す", "humanize", "review wording", "rà soát trước khi gửi khách Nhật", "文体統一", "用語統一", or attaches a Japanese file asking to polish it. Detect-only when the user just asks whether a text looks AI-written. Not for translating sentences (use ja-business-translator).
- Knowledge at risk: lý do "vì sao" của 常体 (checker:10-12); ngoại lệ trích dẫn nguyên văn không bỏ さま (checker:18); 体言止め hợp lệ (checker:30); quy tắc >30 chỗ sửa thì tóm theo nhóm (checker:53); placeholder `【← 要記入】` (humanizer:20); không xóa máy móc つまり/まず (humanizer:24); **cập nhật tham chiếu tên skill** ở `mainframe-migration-design-doc/SKILL.md:10` và `ja-ai-style-humanizer:15`.

### A3 — merge (USDJPY top-down)
- Members: `UP\usdjpy-analysis\skills\usdjpy-analysis\SKILL.md`, `UP\usdjpy-top-down-trade-analysis\skills\usdjpy-top-down-trade-analysis\SKILL.md`
- Why: `usdjpy-analysis:23-89` gần như trùng từng dòng với `usdjpy-top-down-trade-analysis:10-75` (chỉ thêm bước "(Tự động) Lấy chart" ở `usdjpy-analysis:63`) (nguyên tắc, Bước 1–3, quản lý lệnh, Iron Rules, sai lầm thường gặp). Khác biệt duy nhất: Bước 0 tự lấy chart qua trình duyệt (`usdjpy-analysis:10-21`) và mốc thời gian (`:97`). Description của bản top-down chỉ 167 ký tự, thiếu cụm trigger thực tế (`usdjpy-top-down-trade-analysis:3`). Hai skill phân nhánh theo "có ảnh hay không" — đó là một `if`, không phải hai skill.
- Proposed result: giữ tên **`usdjpy-analysis`** (user đã quen gõ `/usdjpy-analysis`, `usdjpy-analysis:3`). Section map: §0 Đầu vào — user có đính kèm ảnh 4H/1H/15M → dùng ảnh; không có → tự lấy chart qua trình duyệt (`usdjpy-analysis:10-21`); không có trình duyệt → xin ảnh; §1–§3 4H/1H/15M (chung); §Quản lý lệnh, Iron Rules, Sai lầm (chung); §Cách phản hồi (`usdjpy-analysis:91-98`, ghi mốc thời gian chỉ khi tự lấy chart).
- Description mới (EN, ~520 ký tự):
  > Top-down forex trade analysis 4H→1H→15M (USDJPY by default, any pair) to decide whether there is an entry and give Entry/SL/TP/R:R. Use when the user says "phân tích USDJPY", "xem hộ chart USDJPY", "tìm entry USDJPY", "check USDJPY giúp", types /usdjpy-analysis, or sends 15M/1H/4H chart screenshots asking for analysis or an entry. If screenshots are attached, analyse them; otherwise fetch the three timeframes in the browser first.
- Knowledge at risk: câu nhắc "phân tích kỹ thuật tham khảo, không phải lời khuyên đầu tư" (`usdjpy-analysis:98`, `usdjpy-top-down-trade-analysis:82`); thứ tự bắt buộc 4H trước (`usdjpy-analysis:14`); nhánh fallback khi không có trình duyệt (`:18`).

### A4 — fix description (`rpa-bd-dd-jp`)
- Members: `UP\rpa-bd-dd-jp\skills\rpa-bd-dd-jp\SKILL.md`
- Why: description ra lệnh "必ず使用" khi xuất hiện bất kỳ từ 「BD」「DD」「基本設計」「詳細設計」 (`rpa-bd-dd-jp/SKILL.md:8-9`), trong khi skill chỉ dành cho RPA của chuỗi cửa hàng đồ cũ (`:5`). User có dự án migration mainframe viết 方式設計書 (`mainframe-migration-design-doc/SKILL.md:3`) → yêu cầu 基本設計 cho hệ thống khác có thể kích hoạt nhầm skill RPA.
- Proposed result (EN, ~560 ký tự):
  > Create RPA 基本設計書 (BD) and 詳細設計書 (DD) in Japanese as .xlsx for recycle-shop / 中古品チェーン店 automation (仕入・棚卸, 販売・POS・締め処理, レポート集計), covering 業務フロー, 例外処理, 画面仕様, データ仕様. Use when the user asks for RPA BD/DD, "RPAの基本設計書", "RPA詳細設計", "viết BD/DD cho RPA", or documents a リサイクルショップ RPA flow. Not for 方式設計書 of a mainframe migration (use mainframe-migration-design-doc) or for 基本設計 of non-RPA systems.
- Knowledge at risk: không (chỉ đổi frontmatter).

### A5 — fix description (`smart-document-chunker`)
- Members: `UP\smart-document-chunker\skills\smart-document-chunker\SKILL.md` (bản trùng nội dung: `SO\smart-document-chunker\SKILL.md`)
- Why: "Luôn dùng skill này bất cứ khi nào tài liệu đầu vào lớn hoặc người dùng muốn phân tích có cấu trúc" (`smart-document-chunker/SKILL.md:9`) quá rộng — tranh với mọi skill phân tích tài liệu; trigger "tiết kiệm token" (`:6`) trùng vùng với `token-context-optimizer` (`UP\token-context-optimizer\skills\token-context-optimizer\SKILL.md:3`).
- Proposed result (EN, ~560 ký tự):
  > Split a large document (over ~20 pages: BRD/FRS/SRS, 要件定義書, 設計書, long PDF/DOCX) into meaningful chunks, process each, then merge — requirement extraction, executive summary, contradiction finding, multi-document comparison. Use when the user says "tài liệu lớn", "file dài", "nhiều trang", "chia nhỏ tài liệu", "phân tích từng phần", "chunking", "phân tích BRD/FRS/SRS lớn", "so sánh nhiều tài liệu". For general session token/context hygiene use token-context-optimizer instead.
- Knowledge at risk: không.

### A6 — fix description (`token-context-optimizer`)
- Members: `UP\token-context-optimizer\skills\token-context-optimizer\SKILL.md`
- Why: description chỉ có tiếng Anh (`token-context-optimizer/SKILL.md:3`) trong khi skill trả lời tiếng Việt (`:14`) và user gõ tiếng Việt; các cụm "tiết kiệm token", "context quá dài" hiện lại nằm trong description của `smart-document-chunker` (`:6`) và `SO\token-optimizer\SKILL.md:5` → dễ trigger nhầm sang skill kia. Ranh giới với `orchestrate` (`UP\orchestrate~g2\skills\orchestrate\SKILL.md:3`) và `project-init` (`UP\project-init~g2\skills\project-init\SKILL.md:3`) rõ, không cần merge; orchestrate đã tự trỏ sang file trạng thái của mình (`token-context-optimizer:68`).
- Proposed result (EN, ~420 ký tự):
  > Keep context lean and save tokens in long sessions: offload heavy reading to sub-agents, suggest /compact or /clear at the right moment, save progress for recovery. Use when context is bloating or the user says "tiết kiệm token", "context đầy", "tốn token", "AI bị quên", "chuyển sang việc khác", when switching to a new task, or when an orchestrating skill calls it at a checkpoint.
- Knowledge at risk: không.

### A7 — fix description + đối chiếu bản sync `SO` (`fpt-slide-generator`, `token-optimizer`, bản trùng)
- Members: `SO\fpt-slide-generator\SKILL.md`, `SO\token-optimizer\SKILL.md`, `SO\gyomu-flow-generator\SKILL.md` vs `UP\gyomu-flow-generator\skills\gyomu-flow-generator\SKILL.md`
- Why:
  - `fpt-slide-generator/SKILL.md:3` tự nhận "pptxファイルの作成・編集に関わるリクエスト全般で使用する" → tranh mọi yêu cầu .pptx với built-in `pptx`.
  - `token-optimizer/SKILL.md:3-8` (cùng vùng "tiết kiệm token", "context quá dài") chồng lấn `token-context-optimizer`.
  - `gyomu-flow-generator` có 2 phiên bản khác nhau (11286 byte trong `SO` vs 10659 byte trong `UP`) → lệch phiên bản nếu cả hai được load ở account nào đó.
  - Các skill này ở thư mục sync không được load trong session hiện tại; giá trị thực tế phụ thuộc user còn dùng account/org đó hay không.
- Proposed result:
  - `fpt-slide-generator` (nếu còn dùng) — description mới (EN): "Generate FPT JAPAN-branded presentation decks (.pptx) with PptxGenJS using the FPT background images, logo, colours and fonts. Use when the user asks for slides 'theo template FPT', 「FPTテンプレートで」, 'slide FPT', or a 提案書/発表資料 that must follow FPT JAPAN branding. For reading or editing a generic .pptx without FPT branding, use the built-in pptx skill."
  - `token-optimizer`: chưng cất các mẫu terse prompt / nén history (`SO\token-optimizer\references\`) thành 2–3 quy tắc trong `token-context-optimizer`, sau đó **lưu trữ (archive) nếu user xác nhận** — không xóa.
  - `gyomu-flow-generator`: user chọn bản chuẩn (bản `UP` là bản account hiện tại) rồi đồng bộ bản kia.
- Knowledge at risk: bảng "tình huống → kỹ thuật" của `token-optimizer:17-25`; asset thương hiệu FPT trong `SO\fpt-slide-generator\` (4 file hỗ trợ).

### A8 — fix description (built-in / plugin: chỉ ghi nhận, không sửa)
- Members: `SB\deep-research\SKILL.md`, `SB\skill-creator\SKILL.md`, `SB\pptx\SKILL.md`
- Why: `deep-research` có từ marketing "comprehensive" trong frontmatter; `skill-creator` (38455 byte) và `pptx` (29195 byte) vượt ~24k.
- Proposed result: không đề xuất sửa (built-in). Ghi nhận chồng lấn: built-in `docs` / `docx` vs các skill tài liệu của user — các skill user đều có domain hẹp (方式設計書, RPA BD/DD, CRUD COBOL, 業務フロー) nên không chồng lấn thực sự.
- Knowledge at risk: không.

### A9 — fix agent (agent OMC trong `AG`: chỉ ghi nhận)
- Members: 19 file `AG\*.md` (ví dụ `AG\executor.md`), so với `C:\Users\ChungVD1\.claude\plugins\cache\omc\oh-my-claudecode\4.9.3\agents\`
- Why: cả 19 file trùng từng byte với bản trong plugin cache OMC 4.9.3 (`cmp` → identical=19) → mỗi agent được đăng ký hai lần (ví dụ `executor` và `oh-my-claudecode:executor`). So với template agent của orchestrate: không có trường `tools:` (ví dụ `AG\executor.md:1-5`) nên kế thừa toàn bộ tool kể cả `Agent`; model ghim ID cụ thể (`model: claude-sonnet-4-6`, `AG\executor.md:4`); không có các mục Start/Knowledge/Procedure/Technical checks/Common mistakes (dùng khối `<Agent_Prompt>` XML).
- Proposed result: **không sửa tay** — file do OMC cài và quản lý (omc-setup ghi đè). Nếu muốn bớt trùng lặp, hỏi lại luồng `/oh-my-claudecode:omc-setup` xem bản sao trong `AG` còn cần không. Không áp template orchestrate cho các agent này (template chỉ dành cho `gen-*`).
- Knowledge at risk: không.

## No action
- `orchestrate` — description nêu rõ lớp việc, trigger "tiếp tục", "làm tiếp" và loại trừ việc 1–2 bước (`UP\orchestrate~g2\skills\orchestrate\SKILL.md:3`); thân 20714 byte < 24k (bản cũ 34314 byte đã nằm trong `.trash`).
- `project-init` — trigger tiếng Việt có sẵn ("khởi tạo", "quét folder", "tạo CLAUDE.md"), ranh giới rõ với orchestrate.
- `mainframe-migration-design-doc` — 22243 byte, gần ngưỡng 24k: theo dõi; nếu thêm nội dung, đẩy Phần B (B1–B7) sang `references/`. Phải cập nhật tham chiếu tên skill ở dòng 10 khi làm A2.
- `cobol-aim-crud-analyzer`, `api-contract-generator`, `gyomu-flow-generator` (bản `UP`) — domain hẹp, trigger cụ thể, không chồng lấn.
- `jp-receipt-extractor` — tạo 2026-12-13 (< 30 ngày), description tốt với trigger thực tế.
- Plugin engineering (10), design (7), code-modernization (8 agent) — plugin, không thuộc phạm vi sửa; tools của 8 agent code-modernization không chứa `Agent`/`Task`.
- Built-in trong `SB`/`SO` (docs, docx, pdf, xlsx, google-workspace, import-memory, morning, mcp-builder, computer-use, built-in-browser, chrome-browser) — built-in, không đề xuất.
- `omc-reference` — bản sao OMC, description rõ.
- 15 file trong `C:\Users\ChungVD1\.claude\skills\.trash\` — đã trong thùng rác, không load; liệt kê cho đủ C1.
- File prompt phụ `skill-creator\agents\{analyzer,comparator,grader}.md` — không có frontmatter vì không phải agent đăng ký; đúng thiết kế của built-in.

## Verification
- Checks run:
  - Frontmatter `name` = tên folder/file (vòng lặp Bash `grep -m1 '^name:'` trên 111 file) → PASS cho mọi SKILL.md và agent đăng ký; chỉ 6 file prompt phụ `skill-creator/agents/*.md` (built-in) không có frontmatter — đúng thiết kế.
  - Description ≤ 1024 và không có từ marketing (`grep -iE 'powerful|comprehensive|seamless|robust|cutting-edge|state-of-the-art'` trên frontmatter) → 1 FAIL user-owned: `japanese-doc-style-checker` 1113 ký tự (xử lý trong A2); 1 từ marketing ở built-in `deep-research` (A8, chỉ ghi nhận).
  - Body > 24000 (`wc -c`) → finding: built-in `skill-creator` (36447/38455), `pptx` (29195/29204); bản `orchestrate` 34314 chỉ nằm trong `.trash`. Không skill user-owned nào đang load vượt 24k.
  - Agent tools không chứa Agent/Task (`grep -E '^tools:.*\b(Agent|Task)\b'`) → không tìm thấy (exit 1) = PASS; lưu ý 19 agent OMC không có `tools:` (A9).
  - Placeholder `<...>` ngoài code fence trong agent file → 0 ở agent OMC trừ 1 khớp giả (`chub search <topic>` trong mô tả tool, `AG\document-specialist.md:38`); agent plugin code-modernization có vài khớp — là plugin, không xét.
  - Mọi đường dẫn trích dẫn trong Actions tồn tại (`test -e` sau khi bỏ hậu tố `:line`) → PASS, 0 MISSING.
  - Không file nào trong các root bị sửa (`find … -newer <mốc bắt đầu>` → 0 file); trong ROOT chỉ có OUT là file mới.
- Criteria: C1 PASS (bảng Inventory 111 dòng = 111 file từ `find` trên 3 root, kể cả 15 file `.trash`); C2 PASS (mỗi action A1–A9 trích đường dẫn tồn tại + `file:line`); C3 PASS (bảng "Quyết định cho các cụm được giao": viết tiếng Nhật → merge, USDJPY → merge, app requirement/docs → keep + fix description, orchestrate/tco/project-init → keep + fix description); C4 PASS (`find -newer` = 0 file đổi trong root; chỉ ghi OUT, file tạm nằm ở scratchpad của session).
- Assumptions:
  - assumed: `skills/synced/006fe…` là thư mục sync của account/org khác — suy từ `manifest.json` (lastUpdated cũ hơn) và việc `fpt-slide-generator`, `token-optimizer` không có trong danh sách skill của session hiện tại; owner xác định theo trường `source` trong manifest (`plugin` = skill user, `anthropic`/`anthropic-example` = built-in).
  - assumed: 3 plugin trong `UP` có `marketplace_name: anthropic-plugin-directory` (engineering, design, code-modernization) là plugin, không phải skill user; các mục `My Uploads` là user-synced.
  - assumed: `app-requirement-analysis` (có trong danh sách skill của session) nằm ngoài các root được giao — không đánh giá.
  - Ngày tạo dùng mtime file (lần sync), không phải ngày tạo gốc trên server.
