# Kế hoạch tg-hydra

Server chạy trên máy, tự bật khi gõ `claude`, chuyển yêu cầu lên Kiro mà không qua Cloudflare.

| Bước | Nội dung | Kiểm chứng |
| --- | --- | --- |
| A | Lõi Rust (chuyển từ tg-gateway), server, đăng nhập Kiro bằng API key hoặc Kiro IDE, lệnh CLI, hook tự bật | So với dữ liệu mẫu ghi từ bản TypeScript (`scripts/golden.mjs`), Kiro giả |
| B | 4 cách kết nối: Local, Proxy, Gateway, Tắt | Proxy/gateway giả, sai mật khẩu phải báo 407 |
| C | App desktop viết 100% bằng Rust (egui): tổng quan, log trực tiếp, lịch sử, kết nối, cài đặt | Chạy trên màn hình ảo, chụp ảnh từng màn |
| D | Biểu tượng ở khay hệ thống, đóng gói 3 hệ điều hành | GitHub Actions |
| E | README, CI | GitHub Actions |
| F (0.2.0) | Ảnh, đăng nhập Kiro CLI, nhiều tài khoản, nối Claude Desktop | Kiro và cơ sở dữ liệu `kiro-cli` giả; thư mục Claude Desktop tạm. Chưa thử với Claude Desktop và `kiro-cli` thật |

Cấu trúc: `crates/hydra-core` (toàn bộ logic), `crates/tg-hydra` (lệnh và server),
`crates/tg-hydra-app` (app desktop, gọi server qua HTTP trên máy).

Khác tg-gateway có chủ đích:

- Tóm tắt lịch sử (compact) cũng chạy được với phiên chỉ có một câu hỏi dài; bản gốc bỏ qua.
- Tên tool dài đúng 63–64 ký tự có ký tự lạ được cắt cho vừa giới hạn 64 của Kiro.
