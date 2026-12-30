# TG Hydra

Dùng Claude Code và Claude Desktop với tài khoản Kiro qua một server chạy ngay trên máy bạn. Gõ `claude` là server tự bật, không cần Docker hay Cloudflare. Toàn bộ viết bằng Rust, kể cả app desktop.

![Trang Overview, với số liệu mẫu](docs/screenshots/overview.png)

## Có gì

- **Tự bật, tự tắt.** Claude Code gọi server khi mở phiên và trước mỗi prompt. Không dùng 30 phút thì server tự tắt (đổi được).
- **Bốn chế độ**, đổi giữa chừng không cần mở lại phiên:
  - **Local**: từ máy bạn thẳng tới Kiro.
  - **Proxy**: tới Kiro qua proxy http, https, socks5 hoặc socks5h.
  - **Gateway**: chuyển cho một gateway tương thích Anthropic (tg-gateway, LiteLLM...). Dán khối `env` của Claude Code là xong, kể cả `ANTHROPIC_CUSTOM_HEADERS`. Khối không có token thì Claude Code giữ đăng nhập claude.ai của bạn, và tg-hydra chuyển tiếp đăng nhập đó (không lưu); cần mở phiên mới, và không dùng được với Claude Desktop.
  - **Off**: Claude chạy như khi chưa cài. Áp dụng cho phiên mới.
- **Log trực tiếp** cho cả ba chế độ: model, trạng thái, thời gian, token, credit, từng bước và câu trả lời đang chạy. Proxy hỏng thì báo lỗi, không lén đi thẳng.
- **Overview**: số yêu cầu, credit và token theo ngày, tuần, tháng, lịch hoạt động, credit Kiro còn lại, và nút thử từng kết nối.
- **Nhiều tài khoản Kiro**: API key, đăng nhập có sẵn của Kiro IDE hoặc của Kiro CLI (`kiro-cli`). Dùng tài khoản trên cùng; hết credit hoặc lỗi đăng nhập thì chuyển sang tài khoản kế tiếp. Bị giới hạn tốc độ (429) thì không chuyển.
- **Ảnh trong hội thoại**: ảnh bạn dán và ảnh do tool trả về đều tới được Kiro.
- **Claude Desktop**: nối và gỡ bằng một nút trong **Connect**.
- **Chạy nền**: đóng cửa sổ thì app và server vẫn chạy. Mở lại từ biểu tượng ở khay (Windows), Dock hoặc thanh menu (macOS). Chọn thoát hẳn khi đóng, hoặc mở cùng máy, trong **Settings** → **Run in background**.
- **Tiết kiệm credit**: bỏ kết quả tool cũ, tóm tắt hội thoại dài, nhớ câu trả lời giống hệt. Việc nhỏ như đặt tiêu đề và kiểm tra auto mode dùng model rẻ hơn (mặc định `claude-haiku-5.5`).
- **Tự khớp model**: Claude gọi phiên bản chưa bật thì dùng model cùng dòng (Opus, Sonnet, Haiku) đang bật.
- **Giao diện** tiếng Anh, sáng hoặc tối, ba bộ màu. Phím `1` đến `6` để chuyển trang, `/` để tìm trong log và lịch sử.

![Trang Live log, với số liệu mẫu](docs/screenshots/log.png)

## Cài

1. Tải bản cho máy của bạn ở mục [Releases](https://github.com/trangioi1999/tg-hydra/releases), hoặc trong lần chạy mới nhất ở [Actions](https://github.com/trangioi1999/tg-hydra/actions).
2. Giải nén. Hai tệp `tg-hydra` và `tg-hydra-app` phải nằm cùng chỗ. macOS: kéo **TG Hydra.app** vào Applications.
3. Mở app, vào **Accounts**, bấm **Add account**, rồi nhập API key của Kiro hoặc chọn đăng nhập có sẵn của Kiro IDE hay Kiro CLI. App tự kiểm tra, không tốn credit.
4. Vào **Connect**, chọn **Local**, đồng ý sửa `settings.json` của Claude Code.
5. Mở phiên `claude` mới.

App chưa ký bằng tài khoản nhà phát triển nên hệ điều hành sẽ cảnh báo lần đầu:

- macOS: Cài đặt hệ thống → Quyền riêng tư & Bảo mật → **Vẫn mở**.
- Windows: **Thông tin thêm** → **Vẫn chạy**.

Linux cần `libxkbcommon-x11` (Ubuntu: `sudo apt install libxkbcommon-x11-0`) và một dịch vụ Secret Service như GNOME Keyring để giữ key.

### Đổi cổng

Mặc định là 8787. Đổi trong **Settings** → **Connection and limits** → **Port** (từ 1024 đến 65535). Server khởi động lại ở cổng mới, Claude Code và Claude Desktop đang nối được sửa theo. Không sửa được thì tất cả trở về cổng cũ.

### Claude Desktop

Mở Claude Desktop một lần, rồi trong TG Hydra vào **Connect** → **Claude Desktop** → **Connect** (hoặc chạy `tg-hydra desktop on`). Thoát hẳn Claude Desktop, cả biểu tượng ở khay, rồi mở lại.

- App chuyển sang chế độ dùng server riêng (third-party inference), không dùng tài khoản Claude của bạn cho tới khi bấm **Disconnect**.
- tg-hydra không cài chứng chỉ và không sửa tệp `hosts`: app gọi `http://127.0.0.1`.
- App chỉ nhận model Claude, nên các model khác trong danh sách không hiện ở đó.
- Máy do công ty quản lý cấu hình Claude Desktop thì cấu hình của công ty được ưu tiên.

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
| `tg-hydra setup` | Nối Claude Code, `--port` để đổi cổng (mặc định 8787), `--new-key` để thay khoá của máy |
| `tg-hydra key set` | Nhập API key, không hiện ra màn hình |
| `tg-hydra key test` | Xem gói và credit. Thêm `--chat` để hỏi thử một câu (tốn ít credit) |
| `tg-hydra account` | Xem các tài khoản Kiro |
| `tg-hydra account add key` | Thêm API key. Thay `key` bằng `ide` hoặc `cli` để dùng đăng nhập có sẵn |
| `tg-hydra account first "Tên"` | Dùng tài khoản này trước. Còn có `on`, `off`, `remove` |
| `tg-hydra desktop on` | Nối Claude Desktop. `off` để gỡ |
| `tg-hydra status` | Server, chế độ, đăng nhập |
| `tg-hydra logs -f` | Log chạy liên tục. Lọc bằng `--mode proxy`, `--errors` |
| `tg-hydra mode` | Xem chế độ. Đổi: `tg-hydra mode proxy "Văn phòng"` |
| `tg-hydra open` | Mở app |
| `tg-hydra stop` | Dừng server |
| `tg-hydra uninstall` | Trả `settings.json` và Claude Desktop về như cũ |

## Dữ liệu và bảo mật

- Server chỉ nghe ở `127.0.0.1`, đòi khoá riêng của máy và từ chối mọi yêu cầu đến từ trang web.
- Khi đang nối Claude Code, `settings.json` của nó chứa khoá này nên chỉ bạn đọc được (quyền `600`). Gỡ ra thì quyền cũ trở lại. Trên máy nhiều người dùng, nếu từng chạy bản 1.0.0 thì nên thay khoá: `tg-hydra setup --new-key`, rồi mở lại các phiên Claude.
- Server phải chứng minh nó biết khoá trước khi tg-hydra tin. Nếu chương trình khác chiếm cổng, prompt bị chặn lại thay vì gửi tới đó.
- API key, token và header riêng của gateway, mật khẩu proxy nằm trong Keychain (macOS), Credential Manager (Windows) hoặc Secret Service (Linux). Không ghi vào log.
- Lịch sử nằm trong `~/.tg-hydra`. Nội dung prompt **không** được lưu, trừ khi bạn bật trong Settings.
- Đăng nhập của Kiro IDE và Kiro CLI chỉ được đọc, không ghi. Khi token hết hạn, tg-hydra tự làm mới bản của mình, việc này có thể khiến chương trình đó phải đăng nhập lại. Đừng dùng chung một đăng nhập Kiro IDE cho cả tg-hydra và tg-gateway trên Cloudflare.
- Cấu hình ghi vào Claude Desktop không chứa khoá: app chạy `tg-hydra desktop-key` để lấy.
- Proxy của hệ điều hành cấu hình bằng tệp PAC không được đọc. Hãy thêm proxy bằng tay.

## Phát triển

```bash
cargo test
```

Test dùng Kiro, proxy và gateway giả trong thư mục tạm, không đụng tới `~/.claude`, Claude Desktop, Kiro hay Keychain thật. Xem [docs/plan.md](docs/plan.md).

Nguồn của icon nằm trong [design/icons](design/icons).

Giấy phép AGPL-3.0-or-later. Dự án độc lập, không thuộc AWS, Kiro hay Anthropic.
