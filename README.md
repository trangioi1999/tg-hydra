# TG Hydra

Dùng Claude Code với tài khoản Kiro qua một server chạy ngay trên máy bạn. Gõ `claude` là server tự bật, không cần Cloudflare. Toàn bộ viết bằng Rust, kể cả app desktop.

![Tổng quan](docs/screenshots/tong-quan.png)

## Có gì

- **Tự bật, tự tắt.** Claude Code gọi server khi mở phiên và trước mỗi prompt. Không dùng 30 phút thì server tự tắt (đổi được).
- **Bốn đường đi**, đổi giữa chừng không cần mở lại phiên:
  - **Local**: từ máy bạn thẳng tới Kiro.
  - **Proxy**: tới Kiro qua proxy http, https, socks5 hoặc socks5h.
  - **Gateway**: chuyển cho một gateway tương thích Anthropic (tg-gateway, LiteLLM...).
  - **Không đi**: Claude chạy như khi chưa cài. Áp dụng cho phiên mới.
- **Log trực tiếp** cho cả ba đường: model, trạng thái, thời gian, token, credit, từng bước và câu trả lời đang chạy. Proxy hỏng thì báo lỗi, không lén đi thẳng.
- **Đăng nhập Kiro** bằng API key (mặc định) hoặc bằng đăng nhập có sẵn của Kiro IDE.
- **Tiết kiệm credit**: bỏ kết quả tool cũ, tóm tắt hội thoại dài, nhớ câu trả lời giống hệt.

## Cài

1. Tải bản cho máy của bạn ở mục [Releases](https://github.com/trangioi1999/tg-hydra/releases), hoặc trong lần chạy mới nhất ở [Actions](https://github.com/trangioi1999/tg-hydra/actions).
2. Giải nén. Hai tệp `tg-hydra` và `tg-hydra-app` phải nằm cùng chỗ. macOS: kéo **TG Hydra.app** vào Applications.
3. Mở app, vào **Cài đặt**, dán API key của Kiro, bấm **Kiểm tra đăng nhập** (không tốn credit).
4. Vào **Kết nối**, chọn **Local**, đồng ý sửa `settings.json` của Claude Code.
5. Mở phiên `claude` mới.

App chưa ký bằng tài khoản nhà phát triển nên hệ điều hành sẽ cảnh báo lần đầu:

- macOS: Cài đặt hệ thống → Quyền riêng tư & Bảo mật → **Vẫn mở**.
- Windows: **Thông tin thêm** → **Vẫn chạy**.

Linux cần `libxkbcommon-x11` (Ubuntu: `sudo apt install libxkbcommon-x11-0`) và một dịch vụ Secret Service như GNOME Keyring để giữ key.

### Tự build

Cần Rust 1.95 trở lên. Linux cần thêm `libdbus-1-dev`.

```bash
cargo build --release
```

```bash
./target/release/tg-hydra-app
```

## Dùng bằng lệnh

| Lệnh | Việc |
| --- | --- |
| `tg-hydra setup` | Nối Claude Code, `--port` để đổi cổng (mặc định 8787) |
| `tg-hydra key set` | Nhập API key, không hiện ra màn hình |
| `tg-hydra key test` | Xem gói và credit. Thêm `--chat` để hỏi thử một câu (tốn ít credit) |
| `tg-hydra status` | Server, đường đi, đăng nhập |
| `tg-hydra logs -f` | Log chạy liên tục. Lọc bằng `--mode proxy`, `--errors` |
| `tg-hydra mode` | Xem đường đi. Đổi: `tg-hydra mode proxy "Văn phòng"` |
| `tg-hydra open` | Mở app |
| `tg-hydra stop` | Dừng server |
| `tg-hydra uninstall` | Trả `settings.json` về như cũ |

## Dữ liệu và bảo mật

- Server chỉ nghe ở `127.0.0.1`, đòi khoá riêng của máy và từ chối mọi yêu cầu đến từ trang web.
- API key, token gateway và mật khẩu proxy nằm trong Keychain (macOS), Credential Manager (Windows) hoặc Secret Service (Linux). Không ghi vào log.
- Lịch sử nằm trong `~/.tg-hydra`. Nội dung prompt **không** được lưu, trừ khi bạn bật trong Cài đặt.
- Đăng nhập Kiro IDE chỉ được đọc, không ghi. Khi token hết hạn, tg-hydra tự làm mới bản của mình, việc này có thể khiến Kiro IDE phải đăng nhập lại. Đừng dùng chung một đăng nhập Kiro IDE cho cả tg-hydra và tg-gateway trên Cloudflare.
- Proxy của hệ điều hành cấu hình bằng tệp PAC không được đọc. Hãy thêm proxy bằng tay.

## Phát triển

```bash
cargo test
```

Test dùng Kiro, proxy và gateway giả trong thư mục tạm, không đụng tới `~/.claude`, Kiro hay Keychain thật. Xem [docs/plan.md](docs/plan.md).

Giấy phép AGPL-3.0-or-later. Dự án độc lập, không thuộc AWS, Kiro hay Anthropic.
