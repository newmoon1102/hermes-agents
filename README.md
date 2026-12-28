# Hermes-inspired agents

Ba agent bổ sung cho bộ orchestrate + 7 agent cốt lõi, theo cơ chế của Hermes Agent (NousResearch). Xem `WORK-LANES.md` để biết dùng agent nào cho mảng việc nào.

| Agent | Khi nào dùng | Model | Ghi file |
|---|---|---|---|
| `session-recall` | Đầu phiên / khi tiếp tục việc cũ | haiku | chỉ OUT |
| `learning-reviewer` | Sau mỗi run /orchestrate hoặc phiên dài | sonnet | chỉ OUT (đề xuất) |
| `skill-curator` | Định kỳ, khi thư viện skill phình ra | opus | chỉ OUT (kế hoạch) |

Cả ba theo `agent-contract.md` của /orchestrate (task card, OUT, `## Verification`, STATUS ≤ 15 dòng) và không sửa file nào ngoài OUT.

## Cài

- Chép `agents/*.md` vào `~/.claude/agents/` (mọi dự án) hoặc `<dự án>/.claude/agents/`. Trên Windows (PowerShell, chạy ở thư mục repo):

  ```powershell
  New-Item -ItemType Directory -Force "$env:USERPROFILE\.claude\agents" | Out-Null
  Copy-Item agents\*.md "$env:USERPROFILE\.claude\agents\"
  ```
- Khởi động lại Claude Code để agent được gọi đúng tên (khi đó danh sách tool mới bị khoá thật).
- Kiểm tra: `py -3 tools/lint_agents.py agents` phải báo PASS cho cả 3 (macOS/Linux: `python3`).

## Gắn vào /orchestrate (đề xuất)

- Bước Intake: thêm task T0 cho `session-recall` với chủ đề của yêu cầu.
- Bước Finish (sau task-verifier): thêm task cho `learning-reviewer`, Sources = `STATE.md`, `outputs/`, các report review.
- Ví dụ gọi trực tiếp: "dùng agent skill-curator rà ~/.claude/skills và ~/.claude/agents".

## Chưa kiểm chứng

Ba agent mới chỉ qua lint cấu trúc, chưa chạy trên dự án thật. Nên chạy thử `skill-curator` trước (rủi ro thấp, chỉ đọc).
