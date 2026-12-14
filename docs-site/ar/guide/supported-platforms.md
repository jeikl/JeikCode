# المنصات المدعومة

يُطرح JeikCode في خطَّي منتجات من نواة Rust نفسها:

- **Headless** — ملف تنفيذي واحد مستقل `jeikcode`. يدمج بداخله WebUI وواجهة HTTP API ومثبّت خدمة المضيف (`systemd` / `procd` / `launchd` / مهمة تسجيل دخول Windows) والمحدّث الذاتي. لا يتطلب Node.js أو WebView أو بيئة تشغيل سطح مكتب.
- **Desktop** — غلاف Tauri خفيف يفتح نفس واجهة WebUI المدمجة وينسخ نفس CLI إلى `PATH` لديك.

تُعد هذه الصفحة المصدر الموثوق الوحيد لما ينشره خط أنابيب الإصدارات فعليًا. تُولَّد الجداول أدناه من [`scripts/platforms.json`](https://github.com/jeikl/JeikCode/blob/main/scripts/platforms.json) ويتم التحقق منها في CI.

---

## سياسة الدعم

- **مساحة المستخدم 64-بت فقط.** تستهدف الملفات التنفيذية المنشورة معماريتي `x86_64` و`aarch64`. لا تدعم الحزم الحالية مساحة مستخدم 32-بت على عتاد 64-بت (`armv8l`).
- **مساحة القرص:** ما لا يقل عن **256 MB مساحة فارغة** للملف التنفيذي، وذاكرة البذور المدمجة، وفهرس الشيفرة SQLite، وملفات الجلسات.
- **الذاكرة:** الملف التنفيذي نفسه صغير الحجم؛ تكفي 512 MB من RAM لتشغيل TUI/الخدمة الخلفية على المشاريع الصغيرة. يحتفظ CodeGraph برسم رموز مساحة العمل في الذاكرة، لذا تستفيد المستودعات المتوسطة من 1 GB+، وتحتاج عمليات البناء والاختبار التي يطلقها الوكيل إلى مساحة ذاكرة إضافية خاصة بها.
- **التحقق لا مجرد الترجمة البرمجية.** يُفحص كل ناتج إصدار للتأكد من نوع الجهاز الصحيح؛ ويجب أن تكون نواتج Linux مرتبطة استاتيكيًا ومتوافقة مع حجم الصفحة؛ كما تخضع نواتج Linux لاختبار تشغيل أولي (`--version` + `--host` + `GET /health`) أصليًا أو تحت QEMU قبل نشر الإصدار.

---

## واجهة CLI بدون شاشة (Headless)

<!-- >>> platforms:cli -->
| الملف الثنائي Headless | نظام التشغيل | المعمارية | ملاحظات |
| --- | --- | --- | --- |
| `darwin-arm64` | macOS | ARM64 | ملف Mach-O |
| `darwin-x64` | macOS | x64 | ملف Mach-O |
| `linux-arm64` | Linux | ARM64 | ملف musl ثابت |
| `linux-x64` | Linux | x64 | ملف musl ثابت |
| `windows-arm64` | Windows | ARM64 | ملف `.exe` |
| `windows-x64` | Windows | x64 | ملف `.exe` |
<!-- <<< platforms:cli -->

ثبّت عبر الأمر الرسمي الموحد:

```bash
# Linux / macOS / OpenWrt
curl -fsSL https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.sh | sh
```

```powershell
# Windows (PowerShell)
irm https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.ps1 | iex
```

شغّل خادمًا بدون شاشة (لا حاجة لغلاف سطح المكتب):

```bash
jeikcode --host 0.0.0.0 --port 4096 --token sk-your-secret-token
# أو ما يكافئه:
jeikcode serve --host 0.0.0.0 --port 4096 --token sk-your-secret-token
```

ثم افتح `http://<host>:4096/?token=sk-your-secret-token`.

---

## سطح المكتب (Desktop)

<!-- >>> platforms:desktop -->
| حزمة سطح المكتب | نظام التشغيل | المعمارية | الصيغ |
| --- | --- | --- | --- |
| `windows-x64` | Windows | x64 | NSIS `.exe` |
| `macos-arm64` | macOS | ARM64 | `.dmg` / `.app` |
| `macos-x64` | macOS | x64 | `.dmg` / `.app` |
| `linux-x64` | Linux | x64 | `.deb` / `.AppImage` |
<!-- <<< platforms:desktop -->

تتوفر مثبتات سطح المكتب للأجهزة ذات الواجهة الرسومية. أما الأجهزة بدون شاشة (الأجهزة المصغرة، NAS، الموجهات، عقد CI) فينبغي لها استخدام الملف التنفيذي CLI بدلًا من ذلك — إذ يضيف غلاف Tauri اعتمادية WebView للنظام دون أي قدرة إضافية للتشغيل بدون شاشة.

---

## منصات غير منشورة عمدًا

| المنصة | الحالة | السبب |
| --- | --- | --- |
| HarmonyOS / OpenHarmony | غير مدعوم | تمت إزالة الدعم من خط أنابيب الإصدارات والمثبّت والمحدّث وحزمة npm. |
| 32-بت ARM (`armv7l` / `armv8l`) | غير منشور بعد | مُتابع كهدف مستقبلي **محدود (limited)**: يمكن بناء musl `armv7` الاستاتيكي، لكنه ليس جزءًا من بيان الإصدار الحالي. يفشل المثبّت برسالة صريحة لـ 64-بت بدلًا من تنزيل ملف لمعمارية خاطئة. |
| 32-بت x86 (`i386` / `i686`) | غير مدعوم | لا توجد قاعدة أجهزة ذات جدوى غير منخفضة المواصفات لهذا الوكيل. |
| MIPS / MIPSEL | غير مدعوم | هدف Rust من الفئة tier-3 دون `std` مُترجم مسبقًا؛ غير مجدٍ ضمن ميزانية الإصدار. |
| 32-بت Android / Termux | غير مدعوم | لا يُبنى أي ناتج لنظام Android؛ استخدم مضيف Linux بمعمارية 64-بت بدلًا من ذلك. |

يتوقف كل من المثبّت و`jeikcode upgrade` بأمان (fail closed) على هذه المنصات مع رسالة خطأ مقروءة — ولا يرجعان أبدًا إلى ملف تنفيذي لمعمارية مختلفة.

---

## ما يتحقق منه CI لكل منصة

| الناتج | فحص المعمارية | اختبار التشغيل الأولي (Smoke) |
| --- | --- | --- |
| `linux-x64` | ELF `x86_64`، دون `PT_INTERP`، استاتيكي | `--version` + `--host` + `/health` |
| `linux-arm64` | ELF `aarch64`، استاتيكي، محاذاة `PT_LOAD` ≥ 16 KiB | `--version` + `--host` + `/health` تحت `qemu-aarch64` |
| `windows-x64` / `windows-arm64` | نوع آلة PE `0x8664` / `0xAA64` | `--version` أصليًا على `windows-latest` (x64) |
| `darwin-x64` / `darwin-arm64` | نوع معالج Mach-O | `--version` أصليًا على مشغلات macOS |
| arm64 بدون شاشة (من المصدر) | بناء أصلي على `ubuntu-24.04-arm` | `cargo test --workspace --lib` + `--version` + `--host` + `GET /health` |
| المثبّت (arm64) | اختبار بيان `linux-arm64` الأصلي | `scripts/test_installers.py` على arm64 أصلي |

> اختبار التشغيل الأولي للوضع بدون شاشة هو معيار القبول: البناء الذي يترجم برمجيًا فقط لا يُعد منصة مدعومة.
