# التثبيت السريع (أمر واحد، سطح المكتب، ملف مستقل)

يوفر JeikCode إصدارين مبنيين على نفس النواة المكتوبة بلغة Rust:

- **Headless / TUI** — ملف تنفيذي مستقل واحد `jeikcode` يتضمن WebUI المدمجة وواجهة HTTP API وتسجيل خدمة النظام والتحديث التلقائي. مثالي للخوادم و NAS وأجهزة OpenWrt وبيئات CI.
- **Desktop** — واجهة Tauri للأجهزة الرسومية تفتح نفس WebUI وتضيف `jeikcode` إلى `PATH`.

## التثبيت بأمر واحد (موصى به: تثبيت تلقائي لسطح المكتب + TUI)

يكتشف المثبّت تلقائياً نظام التشغيل ومعمارية المعالج، ويتحقق من SHA256 وحجم الملف، ثم يوجّهك لتثبيت تطبيق سطح المكتب أو TUI حسب منصتك. اختر سكربت GitHub الأصلي أو مرآة مخصّصة:

### 1. سكربت GitHub الأصلي

<ChinaMirrorBanner />

**Linux / macOS / OpenWrt (Terminal / Shell)**

```bash
curl -fsSL https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.sh | sh
```

**Windows (PowerShell)**

```powershell
irm https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.ps1 | iex
```

**التثبيت غير التفاعلي (مناسب لـ Agent / CI)**

```bash
# Linux / macOS / OpenWrt: ‎-y يعتمد افتراضي المنصة، ‎-n يثبت TUI فقط
curl -fsSL https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.sh | sh -s -- -y
curl -fsSL https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.sh | sh -s -- -n
```

```powershell
# Windows (PowerShell): ‎-y يثبت Desktop، ‎-n يثبت TUI فقط
& ([scriptblock]::Create((irm https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.ps1))) -y
& ([scriptblock]::Create((irm https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.ps1))) -n
```

### 2. مرآة مخصّصة أو وكيل GitHub

يكفي متغير واحد `JEIKCODE_MIRROR` (يدعم بادئة وكيل GitHub أو قالب `{url}` أو مرآة Releases):

**Linux / macOS / OpenWrt (Terminal / Shell)**

```bash
# باستخدام بادئة وكيل GitHub (مثل v4.gh-proxy.org)
curl -fsSL https://v4.gh-proxy.org/https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.sh | JEIKCODE_MIRROR=https://v4.gh-proxy.org sh

# أو باستخدام مرآة Releases مخصّصة
curl -fsSL https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.sh | JEIKCODE_MIRROR=https://your-mirror.example.com/releases sh
```

**Windows (PowerShell)**

```powershell
# باستخدام بادئة وكيل GitHub (مثل v4.gh-proxy.org)
$env:JEIKCODE_MIRROR="https://v4.gh-proxy.org"; irm https://v4.gh-proxy.org/https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.ps1 | iex

# أو باستخدام مرآة Releases مخصّصة
$env:JEIKCODE_MIRROR="https://your-mirror.example.com/releases"; irm https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.ps1 | iex
```

#### المرايا الموصى بها للصين القارية

<InstallMirrorPresets>

| رابط المرآة | الوصف |
|---|---|
| `https://v4.gh-proxy.org` | المفضل |
| `https://gh-proxy.org` | مرآة بديلة |
| `https://v6.gh-proxy.org` | مرآة بديلة |
| `https://g.blfrp.cn` | مرآة بديلة |

</InstallMirrorPresets>

## تثبيت تطبيق سطح المكتب يدوياً

إذا كنت تفضّل تنزيل الحزمة الرسومية وتثبيتها يدوياً لأنظمة **Windows أو macOS أو Linux**، يمكنك الحصول عليها من صفحة GitHub Releases:

[تنزيل مثبّت JeikCode Desktop يدوياً](https://github.com/jeikl/JeikCode/releases/latest)

> ملاحظة macOS عند التنزيل عبر المتصفح: إذا ظهر تنبيه بأن التطبيق تالف ولا يمكن فتحه، اسحب التطبيق إلى `/Applications` ثم نفّذ `xattr -cr "/Applications/JeikCode Desktop.app"`. التثبيت بأمر واحد أعلاه يعالج ذلك تلقائياً.

## الملف التنفيذي المستقل والبناء من المصدر

ملفات الإصدار هي **ملف تنفيذي واحد لكل منصة** (`.exe` على Windows، بدون أرشفة). نزّله من [GitHub Releases](https://github.com/jeikl/JeikCode/releases)، وامنحه صلاحية التنفيذ ثم ضعه في `PATH`.

البناء من المصدر (Rust 1.93+، محدد عبر `rust-toolchain.toml`):

```bash
git clone https://github.com/jeikl/JeikCode.git
cd JeikCode
cd webui && npm run build && cd ..
cargo install --path crates/jeikcode-cli --bin jeikcode --locked
```
