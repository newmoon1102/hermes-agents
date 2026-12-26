# Athena – Tài liệu chức năng

Athena ("Think Smarter. Work Better.") là ứng dụng Tauri 2 + React cho Windows. Nó chạy một **agent AI** trong máy bạn: agent đọc, tìm, sửa tệp và chạy lệnh **chỉ trong các thư mục bạn cho phép**, và mọi thao tác thay đổi đều dừng chờ bạn duyệt. Ứng dụng **không bao giờ xóa dữ liệu của bạn**.

Tài liệu này mô tả chức năng theo từng tab. Cài đặt: xem `INSTALL.md`. Chi tiết kỹ thuật và giới hạn: `README.md`.

## 1. Tổng quan

| Tab | Việc làm được |
|---|---|
| **Trò chuyện** | Hội thoại với agent, thẻ duyệt, danh sách việc, nút Quay lại |
| **Giao việc** | Giao việc chạy nền, có giới hạn và thông báo |
| **Phiên làm việc** | Xem và mở lại các cuộc trò chuyện |
| **Bộ nhớ** | `MEMORY.md` và `USER.md` đưa vào mọi cuộc trò chuyện |
| **Kỹ năng** | Quy trình `SKILL.md` của bạn, tải lên được |
| **Lịch chạy** | Prompt chạy theo chu kỳ hoặc hằng ngày (chỉ đọc) |
| **Hộp đề xuất** | Duyệt đề xuất sửa kỹ năng, bộ nhớ (xem diff, áp dụng, hoàn tác) |
| **Nhật ký** | Mọi thay đổi và hành động của agent |
| **Cài đặt** | Khóa, thư mục, mô hình, shell, sandbox, GitHub, hooks, CLI |

### Ba nguồn mô hình
* **API Anthropic** (mặc định): vòng lặp công cụ của ứng dụng, đầy đủ thẻ duyệt, sao lưu, nhật ký.
* **FPT Smart Cloud**: cùng vòng lặp, gọi API kiểu OpenAI. Không có prompt caching, tìm kiếm máy chủ của Anthropic và ảnh. Hội thoại và nội dung tệp agent đọc được gửi tới FPT.
* **Claude Code CLI**: dùng tài khoản Claude đã đăng nhập, ứng dụng chạy `claude -p`. Đảm bảo yếu hơn (xem mục 11).

## 2. Trò chuyện

* **Khung chat**: trả lời dạng Markdown (đề mục, danh sách, bảng, khối mã; liên kết chỉ hiện địa chỉ, không bấm được). Các lệnh gọi công cụ của một lượt được gập thành một dòng "Đã chạy N bước"; bấm để xem từng bước, vào/ra của nó. Thẻ duyệt không bao giờ bị gập.
* **Chọn thư mục và mô hình** dưới khung nhập: mặc định là tất cả thư mục; chọn một thư mục thì lượt chạy bị giới hạn trong đó. "Thêm thư mục…" mở hộp thoại chọn thư mục. Lựa chọn được nhớ trên máy, bị khóa khi agent đang chạy.
* **Gọi kỹ năng** bằng `/tên` ở đầu tin nhắn (menu gợi ý; ↑↓, Enter/Tab, Esc). Kỹ năng chỉ áp dụng cho lượt đó và không bao giờ ghi đè quy tắc duyệt hay an toàn.
* **Đính kèm tệp** (kéo thả hoặc chọn) vào tin nhắn.
* **Danh sách việc**: với việc từ 3 bước trở lên, agent giữ một checklist hiển thị, lưu theo phiên.
* **Đồng hồ ngữ cảnh**: hiển thị mức đã dùng so với ngân sách. Vượt 60% ngân sách (Cài đặt, mặc định 150000 token) thì kết quả công cụ cũ được lưu vào `sessions/<id>.archive.jsonl` rồi thay bằng chỗ giữ; nếu vẫn vượt thì phần hội thoại cũ được tóm tắt thành một bản tóm tắt. Bản gốc luôn được lưu, không bao giờ cắt hay xóa.
* **Đổi tên, ẩn** cuộc trò chuyện ("Xóa" chỉ ẩn khỏi danh sách; tệp vẫn còn).
* **Quay lại** (nút "↩ Quay lại (n)" ở đầu màn, xem mục 9).
* Tin nhắn của agent mang nhãn **Athena** với biểu tượng Athena.

## 3. Công cụ của agent (chế độ API)

| Nhóm | Công cụ | Duyệt? |
|---|---|---|
| Đọc | `list_dir`, `read_file`, `search_files` (chuỗi hoặc regex), `glob_files`, `skill_view` | Không |
| Tài liệu Excel, CSV, Word, PowerPoint, PDF | `doc_outline` (bản đồ), `doc_read` (đọc một đoạn), `doc_search` (tìm từ khóa trong một tệp hoặc cả thư mục), `sheet_query` (lọc, đếm, cộng, trung bình, nhóm theo cột) | Không |
| OCR PDF quét | `doc_ocr` (đọc chữ của trang PDF là ảnh, gửi trang đó cho Anthropic) | **Có, mỗi lần** |
| Hiểu mã nguồn lớn | `code_map`, `code_symbols`, `code_refs`, `code_impact`, `code_calls`, `code_trace` | Không |
| Hỏi và lập kế hoạch | `ask_user` (tối đa 6 lựa chọn), `todo_write` | Không |
| Đề xuất | `propose_change` (chỉ điền Hộp đề xuất, không sửa gì) | Không |
| Ghi tệp | `write_file`, `edit_file`, `multi_edit` (tối đa 20 thay thế, tất cả hoặc không) | **Có**, hiện diff |
| Shell | `run_command` | **Có, mỗi lần** |
| Web | `web_fetch`, `web_search` | **Có** (tìm kiếm của Anthropic không cần duyệt) |
| Lưu | `skill_save`, `memory_add` | **Có** |
| Git | `git_info` (status/diff/log/branches) | Không |
| Git ghi | `git_init`, `git_commit`, `git_branch` | **Có, mỗi lần** |
| GitHub | `github_tools`, `github` (MCP), `git_publish` (tạo repo MỚI và đẩy một lần) | **Có, mỗi lần** |
| Song song | `run_agents` (tối đa 4 agent con), `assign_task` (tối đa 5 việc nền) | `assign_task` luôn hỏi |

Tùy chọn của thẻ duyệt: cho phép **một lần**, cho phép công cụ đó **trong phiên này**, hoặc từ chối. `run_command`, `assign_task` và các công cụ git ghi/GitHub luôn hỏi lại mỗi lần. Chọn "trong phiên này" cho công cụ ghi tệp thì các lần ghi sau không hỏi nữa: hãy đọc đường dẫn kỹ trước khi chọn.

### Đọc tài liệu Excel, CSV, Word, PowerPoint và PDF

`read_file` chỉ đọc văn bản. Với `.xlsx`, `.xlsm`, `.csv`, `.tsv`, `.docx`, `.pptx` và `.pdf`, agent dùng ba công cụ riêng để không phải đưa cả tệp vào cuộc trò chuyện:

1. `doc_outline`: bản đồ của tệp. Excel: từng sheet (số dòng, cột, dòng đầu là tiêu đề). PDF: từng trang (dòng đầu, trang không có chữ). CSV: một bảng (dấu phân cách tự nhận ra: phẩy, tab, chấm phẩy; mã hóa UTF-8, UTF-16 hoặc Shift_JIS). Word: các mục cắt theo tiêu đề. PowerPoint: từng slide.
2. `doc_search`: tìm một từ, cụm từ hoặc mẫu (regex) trong một tệp hoặc cả thư mục (tối đa 100 tệp). Mỗi kết quả ghi rõ tệp, sheet và dòng, hoặc trang và dòng.
3. `doc_read`: đọc một đoạn nhỏ. Excel: một sheet và khoảng dòng (tối đa 300 dòng, tiêu đề được lặp lại). PDF: một trang hoặc khoảng trang (tối đa 5 trang). CSV đọc như một sheet. Word: một mục (theo số hoặc tên) hoặc khoảng mục (tối đa 5); dòng bắt đầu bằng `#` là tiêu đề, dòng `| a | b |` là hàng của bảng. PowerPoint: một slide hoặc khoảng slide (tối đa 10), kèm bảng và ghi chú người trình bày (dòng `[notes]`).

Giới hạn: `.xls`, `.doc`, `.ppt` cũ không đọc được (lưu sang định dạng mới trước). Word không đọc đầu trang, chân trang, chú thích cuối trang, bình luận và nội dung đã xóa khi theo dõi thay đổi; ảnh, biểu đồ và SmartArt không được mô tả. `sheet_query` dùng được cho CSV nhưng không dùng cho Word và PowerPoint.

Cách trích xuất: mỗi tệp được đọc một lần và lưu vào `doc_cache` trong thư mục dữ liệu của agent (theo mã băm nội dung, nên tệp đổi thì đọc lại). Ứng dụng không xóa thư mục này. Dung lượng của `doc_cache`, `code_cache`, điểm quay lại, phiên trò chuyện và việc nền hiện trong Cài đặt, mục "Dung lượng lưu trữ" (kèm đường dẫn); muốn giải phóng chỗ thì bạn tự xóa thư mục bằng trình quản lý tệp khi ứng dụng đang đóng, ứng dụng không có nút xóa.

4. `sheet_query`: lọc, đếm, cộng, trung bình, nhỏ nhất/lớn nhất, hoặc nhóm theo một cột trong MỘT sheet, tính bằng code chứ không phải model tự cộng. Cột gọi theo tên tiêu đề (không phân biệt hoa thường) hoặc theo chữ cột (A, B...). Điều kiện: `eq`, `ne`, `contains`, `gt`, `ge`, `lt`, `le`, `empty`, `not_empty` (tối đa 10, tất cả phải đúng). Kết quả luôn nói bao nhiêu dòng khớp và dòng nào không có số nên bị bỏ qua khi cộng. Số đọc được dạng `1,200`, `¥5,000`, `12%`; chữ không bao giờ lớn hơn số; ngày so sánh theo dạng `2023-03-15`.

Khi mở một bước trong cuộc trò chuyện: kết quả `sheet_query` dạng danh sách dòng hiện thành bảng (văn bản gốc nằm trong mục "Văn bản gốc"), còn trong kết quả của các công cụ `code_*` và `doc_search`, mỗi `đường/dẫn/tệp.đuôi:dòng` là một nút bấm để sao chép vị trí (ứng dụng chưa mở được tệp trong trình soạn thảo).

5. `doc_ocr`: với trang PDF là ảnh quét (không có lớp chữ), gửi từng trang (tối đa 5 trang mỗi lần) cho Anthropic để chuyển thành chữ. **Luôn hỏi bạn trước** vì nội dung trang rời khỏi máy và tốn token (mỗi trang một yêu cầu). Chỉ dùng được khi nhà cung cấp là Anthropic (không dùng được với FPT), và không có trong lượt chạy theo lịch hay việc nền. Kết quả được lưu trong `doc_cache`, nên lần sau không gửi lại và `doc_read`, `doc_search` đọc được trang đó, kèm ghi chú "text read by OCR". Đây là kết quả đọc của model, không chính xác tuyệt đối: số tiền, ngày, mã phải đối chiếu với trang gốc, và agent được dặn nói rõ con số đến từ OCR.

* Excel: giá trị là cái tệp lưu (công thức hiện kết quả đã lưu, hoặc `=công thức` khi chưa có), ngày được đổi sang dạng `2023-03-15` khi ô có định dạng ngày, sheet ẩn được ghi chú, ô quá 300 ký tự bị cắt. Chưa hỗ trợ `.xls` cũ.
* PDF: chỉ lấy lớp chữ. Trang là ảnh quét thì báo "cần OCR"; dùng `doc_ocr` để đọc. Bảng trong PDF thành các dòng chữ, có thể mất cột.
* Giới hạn: tệp tối đa 50 MiB, 1 triệu ô, 200 sheet, 2000 trang. PDF có mật khẩu bị từ chối.
* Chỉ đọc: không cần duyệt, có cả trong lượt chạy theo lịch và việc nền chỉ đọc. Tệp tên bí mật và thư mục `node_modules`, `.git`... bị bỏ qua như các công cụ đọc khác.

### Đo độ chính xác của agent (dành cho người phát triển)

Thư mục `app/eval` có 11 câu hỏi mẫu về tệp mẫu (Excel, CSV Shift_JIS, Word, PowerPoint, PDF, một dự án Python nhỏ có spec lệch với mã). Lệnh `cargo test --test eval_live -- --ignored --nocapture` (cần `ANTHROPIC_API_KEY` trong môi trường, tốn token) chạy agent thật với prompt và công cụ thật trên bản sao của thư mục mẫu, tự từ chối mọi yêu cầu duyệt, rồi in bảng PASS / FAIL / FLAKY cho từng câu: số lần gọi công cụ, thời gian, token, lý do sai và đoạn đầu câu trả lời. `ATHENA_EVAL_REPEAT=3` chạy mỗi câu 3 lần để phát hiện câu không ổn định. Bạn thêm câu hỏi riêng từ tài liệu và mã thật của mình theo mẫu `eval/cases.json`. Kiểm theo từ khóa (số được so không tính dấu phẩy hay ký hiệu tiền tệ), không có model chấm điểm, nên cần đọc câu trả lời in ra.

### Hiểu mã nguồn lớn

Sáu công cụ chỉ đọc, phân tích tĩnh bằng mẫu theo từng ngôn ngữ (Rust, Python, JS/TS, Java, Kotlin, C#, VB.NET, Go, C/C++, PHP, Ruby, Swift, COBOL, SQL). Không cần trình biên dịch, không thêm thư viện, không ghi gì vào dự án. Kết quả phân tích từng tệp (tên định nghĩa, import, số dòng; không lưu nội dung tệp) được lưu trong `code_cache` của thư mục dữ liệu agent theo kích thước và thời gian sửa tệp, nên lần gọi sau chỉ đọc lại tệp mới hoặc đã đổi; nếu một lần quét hết 10 giây thì phần đã làm được giữ lại và gọi lại sẽ làm tiếp. `code_map` cho biết bao nhiêu tệp đọc lại, bao nhiêu lấy từ cache. Ứng dụng không xóa thư mục này. Đọc tối đa 30.000 tệp nguồn trong 10 giây (quá thì báo kết quả một phần); bỏ qua `node_modules`, `target`, `dist`, `build`, `.git`, thư mục ẩn, tệp nhị phân, tệp quá 1 MB hoặc đã nén (minify), symlink và tệp tên bí mật.

1. `code_map`: bản đồ repo: ngôn ngữ (tệp, dòng), thư mục cấp một, tệp build/cấu hình, điểm vào có thể, số tệp test, tệp lớn nhất, tài liệu gần mã. Dùng đầu tiên khi gặp mã lạ.
2. `code_symbols`: liệt kê định nghĩa (hàm, lớp, kiểu, namespace, chương trình và đoạn COBOL, đối tượng SQL...) theo tên, loại hoặc tệp (dàn ý của một tệp).
3. `code_refs`: nơi một tên được dùng (nguyên từ), nhóm theo tệp, tách đếm trong test và trong chú thích, nói rõ nơi định nghĩa.
4. `code_impact`: ước lượng ảnh hưởng khi sửa một tệp hoặc một tên: tệp phụ thuộc qua import (trực tiếp, rồi gián tiếp đến 4 bước), tệp dùng các tên đặc trưng của nó, các test liên quan (hoặc "không có test nào"), và tổng số tệp có thể bị ảnh hưởng. Import được suy ra theo quy tắc đường dẫn của từng ngôn ngữ (JS/TS đường dẫn tương đối, Python module, Rust `mod`/`use`, Java/Kotlin package, C#/VB namespace, Go package, C `#include`, COBOL `COPY`/`CALL`).
5. `code_calls`: chuỗi gọi hàm của MỘT hàm: ai gọi nó (lên đến 3 cấp, kèm tệp:dòng của nơi gọi, đánh dấu test và mã ở cấp tệp) và nó gọi những hàm nào (kèm nơi định nghĩa, cộng các tên nó gọi mà không định nghĩa trong thư mục). Phạm vi thân hàm xác định theo thụt lề (Python), dấu ngoặc nhọn (họ C) hoặc đến định nghĩa kế tiếp; COBOL hiểu `PERFORM` và `CALL`. Nếu nhiều hàm trùng tên thì chỉ ghép theo tên và nói rõ (không lần theo tiếp). Gọi qua biến, callback, reflection hoặc DI sẽ bị bỏ sót.
6. `code_trace`: đối chiếu thuật ngữ của tài liệu với mã. Mỗi thuật ngữ (tối đa 30) được thử các cách viết của lập trình viên ("order status" thành `order_status`, `OrderStatus`, `orderStatus`...) và cho kết quả DEFINED (có định nghĩa: tệp:dòng), USED (xuất hiện nhưng không có định nghĩa cùng tên) hoặc NOT FOUND.

Quy trình agent được hướng dẫn: `code_map`, rồi `code_symbols` và `code_refs`, rồi chỉ đọc đúng đoạn cần bằng `read_file`; trả lời kèm tệp:dòng đã đọc; trước khi sửa mã dùng chung thì chạy `code_impact`; đối chiếu tài liệu thì đọc tài liệu, lấy tên (màn hình, trường, bảng, hàm, trạng thái), chạy `code_trace`, đọc mã của từng mục DEFINED để kiểm hành vi, và báo các mục NOT FOUND và chỗ lệch như phát hiện kèm vị trí trong tài liệu và trong mã.

Giới hạn quan trọng: kết quả dựa trên văn bản mã, không phải hiểu ngữ nghĩa. Có thể bỏ sót chỗ dùng qua reflection, dependency injection, mã sinh tự động, chuỗi ký tự hoặc tệp cấu hình; tên chung chung có thể khớp nhầm mã không liên quan; `NOT FOUND` có thể do tài liệu dùng từ khác. Công cụ luôn nhắc điều này và agent được dặn coi đó là manh mối cần kiểm chứng trong mã, không phải bằng chứng.

## 4. Giao việc (việc nền)

Giao một việc rõ ràng để agent làm ở nền, không cần mở Trò chuyện.
* **Một việc gồm**: tiêu đề, yêu cầu (việc không thấy cuộc chat nào), tiêu chí hoàn thành, **một** thư mục, mô hình, kỹ năng tùy chọn, quyền, giới hạn.
* **Quyền**: `chỉ đọc`; `sửa` (thêm công cụ ghi tệp trong thư mục của việc); `sửa và chạy lệnh` (thêm `run_command`). Mọi thao tác ghi và lệnh vẫn hiện thẻ duyệt.
* **Giới hạn** (mặc định 25 vòng, 120 phút, 500000 token): đạt giới hạn thì việc dừng với lý do.
* **Hàng đợi**: tối đa 2 việc chạy cùng lúc; hai việc có thể ghi cùng thư mục thì không chạy cùng lúc.
* **Chọn repo và nhánh** khi giao việc (nếu thư mục chứa repo git):
  * *Nhánh hiện tại*;
  * *Nhánh mới* `hermes/<tên>-<id>` tạo ở lần chạy đầu;
  * *Worktree riêng* tại `<repo>\.athena\worktrees\<tên>`: việc làm trong bản sao làm việc riêng, nhiều việc không dẫm lên nhau. Worktree không bao giờ tự xóa. `.athena/` được thêm vào `.git/info/exclude`.
* **Trạng thái**: nháp, xếp hàng, đang chạy, chờ bạn, xong, lỗi, đã dừng, bị gián đoạn. Đóng ứng dụng đánh dấu việc đang chạy là "gián đoạn"; chạy lại được. Việc chỉ được lưu trữ, không xóa.
* **Thông báo hệ điều hành** khi việc cần bạn hoặc đã xong (chỉ khi cửa sổ không được chọn; không chứa đường dẫn hay kết quả). Tắt được trong Cài đặt.
* Trang chi tiết: dòng thời gian, thẻ duyệt hoặc câu hỏi, báo cáo cuối, git của việc, nút "Tiếp tục trong Chat".

## 5. Phiên làm việc, Bộ nhớ, Kỹ năng, Lịch chạy

* **Phiên làm việc**: danh sách mọi cuộc trò chuyện đã lưu, mở lại để tiếp tục.
* **Bộ nhớ**: `MEMORY.md` (ghi chú của agent) và `USER.md` (thông tin về bạn) đưa vào lời nhắc hệ thống (có giới hạn kích thước). Sửa trong màn Bộ nhớ.
* **Kỹ năng**: các `SKILL.md` của bạn, agent đọc danh sách và tải khi cần.
  * **Tải lên**: tệp `.md` hoặc gói `.skill`/`.zip` (giới hạn 4 MiB, 200 tệp). Có xem trước; kỹ năng cũ chỉ bị thay khi bạn tích ô ghi đè, và tệp bị thay được sao lưu. Từ chối đường dẫn nguy hiểm (`..`, tuyệt đối, symlink, tệp mã hóa).
  * Gói kỹ năng đồng bộ (`skills/synced`) là chỉ đọc.
* **Lịch chạy**: prompt theo chu kỳ hoặc hằng ngày. Chỉ chạy khi ứng dụng đang mở, chỉ có công cụ đọc, không bù lần bị lỡ.

## 6. Hộp đề xuất

* Nhập tài liệu đề xuất (`learning-reviewer`, `skill-curator`), hoặc để agent tự tạo qua `propose_change` khi bạn nhờ ("đề xuất sửa skill X…").
* Mỗi khối được xem **diff** trước. **Áp dụng** tạo bản sao lưu `.bak.<giờ>` và có nút **Hoàn tác**; **Từ chối** không đổi gì.
* Đích được phép: các thư mục làm việc, cùng `skills` và `memories` của chính ứng dụng. Đường dẫn tương đối dạng `skills/<tên>/SKILL.md` được tìm cả trong dữ liệu của ứng dụng.

## 7. Nhật ký

Bảng ghi theo ngày mọi thay đổi và hành động của agent: ghi tệp, lệnh, git, GitHub, fetch/tìm kiếm (chỉ máy chủ và đường dẫn, không có chuỗi truy vấn hay khóa), lưu kỹ năng/bộ nhớ, từ chối, hook đã chạy, khôi phục tệp, áp dụng/hoàn tác đề xuất, đổi cài đặt. Lọc theo kết quả và loại; có khung chi tiết. Nhật ký chỉ thêm, không sửa.

## 8. Hooks

Lệnh của bạn, chạy tự động quanh lệnh gọi công cụ, để việc kiểm tra không phụ thuộc vào việc agent có nhớ làm hay không. Cài đặt → **Hooks** (tối đa 20).

| Trường | Ý nghĩa |
|---|---|
| Khi nào | *Trước khi công cụ chạy* hoặc *Sau khi công cụ chạy xong* |
| Công cụ | Tên công cụ cách nhau bằng `\|` (ví dụ `write_file\|edit_file\|multi_edit`), hoặc `*` |
| Lệnh | Một dòng, tối đa 1000 ký tự |
| Thời gian tối đa | 1–300 giây |
| Bật | Công tắc |

* **Trước**: lệnh thoát khác 0, quá thời gian hoặc không khởi động được thì **công cụ bị chặn** và agent nhận lý do (output của lệnh). Hook chạy trước thẻ duyệt.
* **Sau**: nếu lệnh lỗi, output được gắn vào kết quả công cụ để agent sửa tiếp. Thay đổi đã làm vẫn giữ.
* Chạy trên máy bạn (không qua sandbox), trong thư mục đầu tiên của danh sách thư mục cho phép, với môi trường đã lọc như `run_command` (không có khóa). Biến: `ATHENA_EVENT`, `ATHENA_TOOL`, `ATHENA_FILE` (đường dẫn như agent viết), `ATHENA_SESSION`, `ATHENA_TOOL_INPUT` (JSON, chuỗi dài bị cắt).
* Chỉ bạn tạo được hook: agent không ghi được tệp cài đặt. Áp dụng cho chat, lịch, việc nền và agent con ở chế độ API; **không** áp dụng cho Claude Code CLI.
* Mỗi lần chạy ghi vào Nhật ký (tên hook, công cụ, kết quả; không ghi output).

**Ví dụ (Windows).** Giá trị đặt trong các ô nói trên.

| Mục đích | Khi nào | Công cụ | Lệnh |
|---|---|---|---|
| Chạy test sau khi sửa | Sau | `write_file\|edit_file\|multi_edit` | `npm test` (thời gian 120) |
| Lint tệp vừa sửa | Sau | `write_file\|edit_file\|multi_edit` | `powershell -NoProfile -Command "npx eslint --quiet $env:ATHENA_FILE; exit $LASTEXITCODE"` |
| Chặn ghi vào `.git` | Trước | `write_file\|edit_file\|multi_edit` | `powershell -NoProfile -Command "if ($env:ATHENA_FILE -match '(^\|[\\/])\.git([\\/]\|$)') { 'Khong duoc ghi vao .git'; exit 1 }"` |
| Chặn lệnh nguy hiểm | Trước | `run_command` | `powershell -NoProfile -Command "if ($env:ATHENA_TOOL_INPUT -match 'git push\|Remove-Item\|rm -rf') { 'Lenh bi chan'; exit 1 }"` |

(Trong ô nhập, viết `|` bình thường; dấu `\` trước `|` ở bảng này chỉ để bảng Markdown hiển thị đúng.)

**Lưu ý cho cmd:** đừng đặt `%ATHENA_FILE%` hay `%ATHENA_TOOL_INPUT%` thẳng vào lệnh cmd. cmd thay giá trị vào chuỗi lệnh trước khi phân tích, nên một đường dẫn có `&` hoặc dấu nháy do model tạo có thể chèn thêm lệnh. Hãy để PowerShell hoặc một script (`node`, `python`) đọc biến môi trường. Trên Linux/macOS viết `"$ATHENA_FILE"` có dấu nháy.

## 9. Checkpoint và "Quay lại"

* Trước lần đầu một tệp bị đổi trong một lượt, ứng dụng lưu bản sao tại `agent\checkpoints\<phiên>\<id>\`. Tệp do agent tạo được ghi nhận không kèm bản sao. Không lưu được bản sao (đĩa, tệp quá 16 MiB) thì lần ghi bị từ chối.
* Nút **"↩ Quay lại (n)"** ở đầu màn Trò chuyện (hiện khi có lượt đã sửa tệp) mở danh sách lượt, mỗi lượt kèm các tệp và trạng thái: *sẵn sàng*, *đã sửa sau đó*, *không còn*, *đã quay lại*. Bấm "Quay lại" rồi "Xác nhận".
* Khôi phục tệp về trước lượt đó. **Không xóa gì**: bản hiện tại được giữ cạnh tệp với đuôi `.rewound.<giờ>`; tệp do agent tạo được chuyển sang tên đó.
* Tệp bạn đã sửa lại sau lượt đó được **bỏ qua** (hãy quay lại lượt mới hơn trước). Cũng bỏ qua đường dẫn nay nằm ngoài thư mục cho phép, link, tệp tên bí mật, và đường dẫn của ứng dụng. Từ chối khi phiên đang chạy. Mỗi tệp khôi phục ghi vào Nhật ký.
* **Không phủ**: lệnh shell, thao tác git, nội dung hội thoại. Chỉ phủ `write_file`, `edit_file`, `multi_edit`. Bản sao nằm lại trên đĩa (ứng dụng không xóa).

## 10. Bảo mật

* **Thư mục**: công cụ chỉ chạm các thư mục cho phép. Từ chối `..`, symlink/junction, đường dẫn UNC, luồng dữ liệu phụ NTFS. Tệp tên bí mật (`.env`, `*.pem`, `id_*`, `credentials*`, `.ssh`, `.aws`…) không đọc hay ghi được; dữ liệu của ứng dụng và `settings.json` agent không ghi được. Công cụ ghi tệp cũng từ chối mọi đường dẫn nằm trong thư mục `.git` (hook hay cấu hình đặt ở đó sẽ chạy ngoài ứng dụng khi bạn dùng git); hãy dùng công cụ git.
* **Ghi tệp**: bản sao `.bak.<giờ>` trước, ghi nguyên tử, kiểm tra tệp chưa đổi kể từ lúc bạn duyệt. Không có công cụ, lệnh hay giao diện nào xóa tệp.
* **Shell**: hiện lệnh và thư mục trước khi duyệt; môi trường lọc sạch (không `ANTHROPIC_*`, không biến chứa KEY/TOKEN/SECRET/PASSWORD); hết giờ thì dừng (mặc định 60 giây, tối đa 300), output tối đa 20000 ký tự. Có thể tắt shell.
* **Sandbox (tùy chọn)**: chạy mỗi lệnh trong container Docker/Podman dùng một lần: không mạng (trừ khi bật), chỉ mount thư mục làm việc, giới hạn bộ nhớ và số tiến trình, bỏ mọi capability, hệ thống tệp gốc chỉ đọc. Không có engine thì lệnh thất bại, không quay về shell của máy.
* **web_fetch**: chỉ https, mọi địa chỉ phân giải phải là địa chỉ công cộng (chặn loopback, mạng nội bộ, metadata đám mây…), kiểm tra lại ở mỗi lần chuyển hướng, giới hạn 200 KB; nội dung tải về là dữ liệu, không phải chỉ thị.
* **Khóa**: lưu trong Windows Credential Manager (`anthropicKey`, `braveKey`, `fptKey`, `githubKey`) hoặc biến môi trường; không bao giờ vào cài đặt, phiên, nhật ký, sự kiện hay môi trường tiến trình con.
* **Git**: agent không có `reset --hard`, `clean`, xóa nhánh, `push --force`, và không đẩy lên repo có sẵn; chỉ được tạo repo MỚI và đẩy một lần (`git_publish`, có thẻ duyệt). Agent con không có công cụ git ghi hay GitHub.
* **Giao diện**: CSP chặt (`script-src 'self'`), không dùng `innerHTML`/`eval`, quyền Tauri chỉ gồm các lệnh của ứng dụng.
* **Điều cần tự chú ý**: duyệt "trong phiên này" cho `web_fetch` cho phép agent gọi URL bất kỳ không hỏi lại; duyệt một lệnh shell vẫn cho nó làm mọi việc một lệnh làm được.

## 11. Chế độ Claude Code CLI: khác gì

Ứng dụng chạy `claude -p --output-format stream-json`, không bao giờ thấy thông tin đăng nhập của bạn. Hai chế độ: *chỉ đọc* (Read, Glob, Grep) và *chấp nhận chỉnh sửa* (thêm Edit, Write). **Không có Bash.** Nhưng so với chế độ API: **không có thẻ duyệt từng lần, không có bản sao lưu trước khi sửa, không có hook của Athena, không có Quay lại**, và cấu hình người dùng của Claude vẫn được nạp. Các lệnh lỗi (ví dụ "No conversation found") hiển thị kèm chi tiết; mã phiên cũ được bỏ khi CLI không còn nhận ra. Chọn thư mục và mô hình dưới khung chat vẫn dùng được.

## 12. Cài đặt (tóm tắt)

Khóa bí mật • nguồn mô hình (Anthropic, FPT, Claude Code CLI) và mô hình • thư mục làm việc • shell (bật/tắt, thời gian chờ) • sandbox • số vòng công cụ tối đa • ngân sách ngữ cảnh • cho phép `web_fetch` / `web_search` • GitHub (MCP, URL, ghi) • thông báo việc nền • bộ nhớ đệm 1 giờ cho việc nền • hooks • giao diện sáng/tối/hệ thống.

## 13. Chưa được kiểm tra

* Chạy và cài trên **Windows thật**: mọi thứ được viết và kiểm thử trên Linux. Chưa thử: cmd/PowerShell của hook, đường dẫn dài hoặc có dấu, WebView2, biểu tượng trên thanh tác vụ, Credential Manager, antivirus khóa tệp.
* **API thật** (Anthropic, FPT, Brave, GitHub MCP): chỉ thử với máy chủ giả. Cách model thật chọn công cụ, phản ứng khi bị hook chặn: chưa thử.
* **Docker/Podman thật**, **Claude Code CLI thật** trên máy bạn, thông báo hệ điều hành thật.
* Bộ cài chưa ký số.
