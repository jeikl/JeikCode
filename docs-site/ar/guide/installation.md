# التثبيت السريع (الطرفية، سطح المكتب، التنفيذي المستقل)

يُطرح JeikCode في خطَّي منتجات من نواة Rust نفسها:

- **Headless** — ملف تنفيذي واحد مستقل `jeikcode` يتضمن WebUI المدمج، وواجهة برمجة تطبيقات HTTP، وتسجيل خدمة المضيف، والمحدّث الذاتي. وهو الخيار الأنسب للأجهزة المصغرة وNAS والخوادم وCI.
- **Desktop** — غلاف Tauri للأجهزة ذات الواجهة الرسومية. يفتح نفس واجهة WebUI ويضيف CLI إلى `PATH`.

## تنزيل تطبيق سطح المكتب

يدعم تطبيق سطح المكتب أنظمة **Windows وmacOS وLinux**.

[تنزيل مثبّت سطح المكتب لـ JeikCode](https://github.com/jeikl/JeikCode/releases/latest)

> إصلاح رسالة “app is damaged” على macOS: اسحب التطبيق إلى `/Applications`، ثم نفّذ `xattr -cr "/Applications/JeikCode Desktop.app"`.

## سطر أوامر الطرفية (Terminal / TUI)

المحرك الأساسي مكتوب بلغة Rust ويدعم Linux وmacOS وWindows وOpenWrt على معماريتي x64 / ARM64:

```bash [Linux / macOS / OpenWrt]
curl -fsSL https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.sh | sh
```

```powershell [Windows (PowerShell)]
irm https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.ps1 | iex
```

يكتشف المثبّت نظام التشغيل ومعمارية المعالج تلقائيًا، ويقرأ بيان الإصدار، ويتحقق من SHA256 وحجم الملف، ثم يثبّت ملفًا تنفيذيًا واحدًا.

## الملف التنفيذي المستقل والبناء من المصدر

تأتي ملفات الإصدار كـ **ملف تنفيذي واحد لكل هدف** (`.exe` على Windows، دون أرشيف مضغوط). نزّله من [GitHub Releases](https://github.com/jeikl/JeikCode/releases)، واجعله قابلًا للتنفيذ، وضعه ضمن `PATH`.

للبناء من المصدر (Rust 1.93+، مثبت عبر `rust-toolchain.toml`):

```bash
git clone https://github.com/jeikl/JeikCode.git
cd JeikCode
cd webui && npm run build && cd ..
cargo install --path crates/jeikcode-cli --bin jeikcode --locked
```
