# Kế hoạch tg-hydra

Server chạy trên máy, tự bật khi gõ `claude`, chuyển yêu cầu lên Kiro mà không qua Cloudflare.

| Bước | Nội dung | Kiểm chứng |
| --- | --- | --- |
| A | Lõi Rust (chuyển từ tg-gateway), server, đăng nhập Kiro bằng API key hoặc Kiro IDE, lệnh CLI, hook tự bật | So với dữ liệu mẫu ghi từ bản TypeScript (`scripts/golden.mjs`), Kiro giả |
| B | 4 cách kết nối: Local, Proxy, Gateway, Tắt | Proxy/gateway giả, sai mật khẩu phải báo 407 |
| C | Dashboard: tổng quan, log trực tiếp, lịch sử, kết nối, cài đặt | Build, chạy thật trong trình duyệt |
| D | App desktop Tauri 2 | Build Linux, chạy trên màn hình ảo |
| E | README, CI | GitHub Actions |

Cấu trúc: `crates/hydra-core` (toàn bộ logic), `crates/tg-hydra` (lệnh và server),
`src-tauri` (app desktop, chỉ là cửa sổ), `web` (giao diện).

Khác tg-gateway có chủ đích:

- Tóm tắt lịch sử (compact) cũng chạy được với phiên chỉ có một câu hỏi dài; bản gốc bỏ qua.
- Tên tool dài đúng 63–64 ký tự có ký tự lạ được cắt cho vừa giới hạn 64 của Kiro.
