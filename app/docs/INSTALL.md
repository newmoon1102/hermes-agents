# Athena – Hướng dẫn cài đặt

Athena là ứng dụng máy tính (Windows 11) để trò chuyện với một agent AI có thể đọc, sửa tệp và chạy lệnh trong các thư mục bạn cho phép. Mọi thay đổi đều qua thẻ duyệt của bạn.

> Trạng thái kiểm tra: bản dựng và cài đặt trên Windows **chưa được thử** trong quá trình phát triển (môi trường phát triển là Linux). Các bước dưới đây theo tài liệu của Tauri; nếu gặp lỗi, xem mục "Sự cố thường gặp".

## 1. Yêu cầu

| Thành phần | Ghi chú |
|---|---|
| Windows 11 (64-bit) | Windows 10 có thể chạy nhưng chưa được kiểm tra |
| WebView2 Runtime | Có sẵn trên Windows 11. Bộ cài tự tải nếu thiếu (cần mạng) |
| Khóa API | **Anthropic** (mặc định) hoặc **FPT Smart Cloud**; hoặc đã đăng nhập **Claude Code CLI** (chế độ không cần khóa) |
| Mạng | Tới `api.anthropic.com` (hoặc máy chủ FPT, `api.githubcopilot.com` nếu dùng GitHub) |
| Tùy chọn | Git (công cụ git của agent), Docker hoặc Podman (sandbox cho lệnh shell), Claude Code CLI |

## 2. Cách A – cài từ bộ cài (khuyến nghị)

1. Lấy tệp `Athena_<phiên bản>_x64-setup.exe`:
   * Từ trang GitHub của dự án: **Actions → "Build Windows installer" → Run workflow**, đợi chạy xong rồi tải artifact `athena-windows-installer`; hoặc
   * Tự dựng trên máy (mục 3).
2. Chạy tệp. Bộ cài cài **cho riêng người dùng hiện tại** (không cần quyền quản trị) vào thư mục của người dùng, và tạo lối tắt trong Start Menu.
3. Bộ cài **chưa được ký số**, nên Windows SmartScreen có thể báo "Windows protected your PC": chọn **More info → Run anyway** nếu bạn tin nguồn tệp.
4. Mở **Athena** từ Start Menu.

## 3. Cách B – dựng từ mã nguồn trên Windows

Cần cài một lần:
* **Node.js 22** (<https://nodejs.org>)
* **Rust** ≥ 1.94 qua <https://rustup.rs> (chọn bộ công cụ MSVC)
* **Visual Studio Build Tools** với workload "Desktop development with C++"
* **Git**

```powershell
git clone https://github.com/newmoon1102/hermes-agents.git
cd hermes-agents\app
npm ci
npm test                 # tùy chọn: chạy kiểm thử giao diện
npm run tauri build      # tạo bộ cài
```

Kết quả: `app\src-tauri\target\release\bundle\nsis\Athena_<phiên bản>_x64-setup.exe`. Lần dựng đầu mất vài phút vì biên dịch Rust và có thể tải công cụ NSIS.

Chạy ở chế độ phát triển (không cần bộ cài): `npm run tauri dev`.

## 4. Thiết lập lần đầu

1. Mở **Cài đặt**.
2. **Khóa bí mật**: dán khóa Anthropic và bấm *Lưu khóa*. Khóa được lưu trong **Windows Credential Manager** (dịch vụ `hermes-companion`), không ghi vào tệp cài đặt, nhật ký hay phiên. Có thể thay bằng biến môi trường `ANTHROPIC_API_KEY` (đặt trước khi mở ứng dụng).
   * Dùng FPT Smart Cloud: nhập khóa FPT (hoặc `FPT_API_KEY`), rồi chọn nhà cung cấp ở mục *Mô hình*.
   * Tìm kiếm web bằng Brave: khóa Brave (hoặc `BRAVE_API_KEY`), tùy chọn.
   * GitHub: bật mục GitHub (MCP) và nhập token (hoặc `GITHUB_PERSONAL_ACCESS_TOKEN`), tùy chọn.
3. **Thư mục làm việc**: thêm **ít nhất một thư mục** (ví dụ thư mục dự án). Nếu chưa có, công cụ tệp và shell sẽ từ chối chạy. Agent chỉ đụng được vào các thư mục này.
4. Quay lại **Trò chuyện** và gửi tin nhắn đầu tiên. Thử bằng một yêu cầu chỉ đọc, ví dụ "liệt kê các tệp trong thư mục và tóm tắt dự án".

### Dùng Claude Code CLI thay cho khóa API (tùy chọn)
1. Cài Claude Code, mở terminal chạy `claude` một lần và đăng nhập.
2. Cài đặt → *Nguồn mô hình* → chọn Claude Code. Nếu `claude` không nằm trong PATH, nhập đường dẫn đầy đủ ở ô *cliPath*.
3. Bấm kiểm tra để xác nhận. Lưu ý: chế độ này có đảm bảo yếu hơn chế độ API (không có thẻ duyệt từng lần, không có bản sao lưu trước khi sửa); xem `FEATURES.md`.

### Sandbox cho lệnh shell (tùy chọn)
Cài Docker hoặc Podman, bật *Sandbox cho lệnh shell* trong Cài đặt, nhập tên image (ví dụ `node:22`). Lệnh sẽ chạy trong container, mặc định không có mạng. Nếu container không khởi động được, lệnh **không** quay về shell của máy.

## 5. Dữ liệu nằm ở đâu

Thư mục dữ liệu: `C:\Users\<tên bạn>\AppData\Roaming\local.hermes-companion.app\`

| Mục | Vị trí |
|---|---|
| Cài đặt | `settings.json` (không chứa khóa) |
| Phiên trò chuyện, bộ nhớ, kỹ năng, lịch, điểm khôi phục | thư mục `agent\` (`sessions\`, `memories\`, `skills\`, `checkpoints\`, ...) |
| Nhật ký hoạt động, hộp đề xuất | các thư mục `audit\` và `inbox\` trong cùng thư mục dữ liệu; việc nền và phiên nằm trong `agent\` |
| Khóa API | Windows Credential Manager, dịch vụ `hermes-companion` |

Bản sao lưu khi agent sửa tệp nằm **cạnh tệp gốc** (`<tệp>.bak.<thời gian>`), tệp quay lại nằm cạnh với đuôi `.rewound.<thời gian>`.

**Sao lưu:** chép thư mục dữ liệu ở trên (khi đã đóng Athena).

## 6. Cập nhật và gỡ cài đặt

* **Cập nhật:** cài bộ cài của bản mới đè lên; dữ liệu và khóa được giữ nguyên (tên ứng dụng bên trong `local.hermes-companion.app` được giữ cố ý để không mất dữ liệu).
* **Gỡ cài đặt:** Settings → Apps → Athena → Uninstall. **Dữ liệu không bị xóa** (thư mục `AppData\Roaming\local.hermes-companion.app` và khóa trong Credential Manager); xóa tay nếu muốn dọn hẳn.

## 7. Sự cố thường gặp

| Hiện tượng | Cách xử lý |
|---|---|
| SmartScreen chặn bộ cài | Bộ cài chưa ký số: *More info → Run anyway* |
| Không lưu được khóa ("keychain") | Kiểm tra Credential Manager hoạt động; hoặc đặt biến môi trường `ANTHROPIC_API_KEY` rồi mở lại ứng dụng |
| "Chưa có thư mục làm việc" | Cài đặt → thêm thư mục |
| Lỗi 401/403 từ API | Khóa sai hoặc hết hạn; nhập lại |
| Claude Code CLI báo lỗi | Chạy `claude` trong terminal để đăng nhập lại; xem thông báo lỗi chi tiết trong khung chat |
| "sandbox unavailable" | Docker/Podman chưa chạy hoặc chưa có image; khởi động engine rồi `docker pull <image>` |
| Một thư mục chứa `&` hoặc `%` trong đường dẫn bị từ chối khi dùng CLI `.cmd` | Đổi tên thư mục hoặc dùng `claude.exe` |
| Hook không chạy như ví dụ | Hook trên Windows chạy qua `cmd /C`; dùng PowerShell trong lệnh (xem `FEATURES.md`, mục Hooks) |
