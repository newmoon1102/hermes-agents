# Định hướng công việc — áp dụng cơ chế Hermes Agent

## 1. Hermes Agent có gì đáng học

Hermes Agent (NousResearch/hermes-agent, MIT) là agent tự cải thiện. Bốn cơ chế đáng mang sang bộ công cụ Claude của bạn:

| Cơ chế Hermes | Cách Hermes làm | Bộ của bạn đang thiếu gì | Agent tương ứng |
|---|---|---|---|
| Background review (vòng học) | Sau mỗi lượt, fork agent đọc lại hội thoại, hỏi "có skill/memory nào cần lưu hoặc sửa?" | /orchestrate kết thúc là xong, bài học không quay lại skill | `learning-reviewer` |
| Curator + skill linter | Định kỳ gom skill hẹp thành skill "class-level", không bao giờ xoá, chỉ archive | Nhiều skill chồng nhau (4 skill tiếng Nhật, 2 skill USDJPY…) | `skill-curator` |
| Session search (FTS5 + tóm tắt) | Tìm lại các phiên cũ trước khi làm | Mỗi phiên mới phải đọc lại STATE.md, progress.md thủ công | `session-recall` |
| delegate_task | Subagent chạy song song, con không được gọi memory/clarify, giới hạn độ sâu | Đã có: /orchestrate + agent contract | (giữ nguyên) |
| Cron tích hợp | Báo cáo/kiểm tra chạy định kỳ | Dùng scheduled task của Claude | (không cần agent) |

## 2. Các mảng việc bạn hay giao và agent/skill dùng cho từng mảng

| Mảng | Việc điển hình | Dùng gì |
|---|---|---|
| A. Bộ công cụ AI (skill, agent, harness) | /orchestrate, /project-init, token-context-optimizer, đánh giá skill | orchestrator, task-verifier, **learning-reviewer**, **skill-curator** |
| B. COBOL migration | CRUD AIM, 方式設計書, RAG cho dự án, rule extraction | cobol-aim-crud-analyzer, mainframe-migration-design-doc, plugin code-modernization (legacy-analyst, business-rules-extractor…) |
| C. Tài liệu tiếng Nhật | Dịch, keigo, である調, bớt "AIっぽさ" | ja-business-translator, ja-internal-comms-translator, japanese-doc-style-checker, ja-ai-style-humanizer (→ ứng viên gộp, xem skill-curator) |
| D. Làm app | 要件定義, React, iPass (iOS), yoyakukanri (VPS) | app-requirement-analysis + 7 agent cốt lõi (requirements-analyst … security-auditor) |
| E. FDE / domain khách hàng | Energy domain Nhật, discovery, PoC | requirements-analyst + legacy-analyst; agent domain riêng chỉ tạo khi có dự án thật |
| F. Kho tri thức | Obsidian second brain, RAG, ontology cho agent | **session-recall** (đọc vault + .harness), harness-doc-analyst |

## 3. Luồng làm việc đề xuất (vòng học kiểu Hermes)

1. **Bắt đầu / tiếp tục việc** → `session-recall` lấy brief: đã quyết gì, đã xong gì, còn mở gì.
2. **Làm việc** → /orchestrate giao cho agent có sẵn như hiện nay.
3. **Kết thúc run** → `learning-reviewer` đề xuất sửa skill/agent/memory từ những gì bạn đã chỉnh trong run.
4. **Bạn duyệt** → lưu đề xuất qua thẻ đề xuất skill (skill đồng bộ là bản cache chỉ đọc).
5. **Mỗi tháng một lần** → `skill-curator` rà toàn bộ thư viện, đề xuất gộp/sửa mô tả. Có thể đặt thành scheduled task.

Nguyên tắc chung lấy từ Hermes: không agent nào tự kiểm việc của chính mình; không xoá skill, chỉ đề xuất; bài học viết thành quy tắc "mệnh lệnh + lý do", không kể lại sự cố; lỗi môi trường không bao giờ thành quy tắc.
