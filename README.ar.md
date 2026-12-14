<div align="center" dir="rtl">
  <img src="./assets/jeikcode-logo.svg" alt="JeikCode Logo" width="120" />
  <h1>JeikCode: مخطط كود أصلي · تخزين مؤقت فائق لـ KV · وكيل شامل متعدد المنصات (TUI / WebUI / Desktop)</h1>
  <p><strong>مخطط كود أصلي · حماية تخزين مؤقت لـ KV بنسبة 98–99% · وكيل شامل لجميع الأجهزة · استرداد ذاتي فائق السرعة</strong></p>
  <p>
    <em>الجيل الجديد من وكلاء البرمجة الذاتية بالذكاء الاصطناعي المصمم خصيصًا للهندسة البرمجية المعقدة في الإنتاج — يقضي على تضخم السياق وحلقات الأدوات المتعطلة وفقدان التخزين المؤقت.</em>
  </p>
  <p>
    <a href="./README.md"><strong>English (Default)</strong></a> · <a href="./README.zh-CN.md"><strong>简体中文</strong></a> · <a href="./README.zh-TW.md"><strong>繁體中文</strong></a> · <a href="./README.ja.md"><strong>日本語</strong></a> · <a href="./README.ko.md"><strong>한국어</strong></a> · <a href="./README.ru.md"><strong>Русский</strong></a> · <a href="./README.fr.md"><strong>Français</strong></a> · <a href="./README.es.md"><strong>Español</strong></a> · <a href="./README.de.md"><strong>Deutsch</strong></a> · <strong>العربية</strong> · <a href="./README.vi.md"><strong>Tiếng Việt</strong></a>
  </p>
  <p>
    <a href="https://github.com/jeikl/JeikCode/releases" target="_blank">
      <img src="https://img.shields.io/github/v/release/jeikl/JeikCode?color=blue&label=version" alt="version">
    </a>
    <img src="https://img.shields.io/badge/rust-1.93%2B-orange.svg" alt="rust">
    <img src="https://img.shields.io/badge/license-Commercial%20Use%20Requires%20Authorization-blue.svg" alt="license">
    <img src="https://img.shields.io/badge/platform-macOS%20%7C%20Linux%20%7C%20Windows-lightgrey.svg" alt="platform">
    <a href="https://github.com/jeikl/JeikCode" target="_blank">
      <img src="https://img.shields.io/github/stars/jeikl/JeikCode?style=social" alt="GitHub Stars"/>
    </a>
  </p>
  <p>⭐ <a href="https://jeikcode.top"><strong>الموقع الرسمي ودليل الاستخدام</strong></a></p>
</div>

---

## ✨ أبرز الميزات

JeikCode هو وكيل برمجة بالذكاء الاصطناعي مبني بلغة Rust وموجه للمستودعات الحقيقية. يجمع بين استرجاع الرموز والعلاقات باللغة الطبيعية، والتخزين المؤقت المستقر، ونظام أدوات قابل للتخصيص عبر الطرفية وسطح المكتب وWebUI.

- **CodeExplore**: العثور على الرموز وسلاسل الاستدعاء والاعتماديات بلغة طبيعية.
- **تخزين مؤقت مستقر**: الحفاظ على ثبات بادئة المطالبة لتقليل التأخير وتكلفة الرموز.
- **أدوات خفيفة**: تقليل العمل المتكرر وأخطاء الأدوات القابلة للتجنب.
- **تحكم عبر المنصات**: استخدام الوكيل نفسه في TUI وWebUI وسطح المكتب والخوادم، مع تخصيص المطالبات والأدوات وMCP وSkills.

<p align="center">
  <img src="./assets/jeikcode-desktop.png" width="900" alt="مساحة عمل JeikCode لسطح المكتب" />
</p>

## 🚀 التثبيت والبدء السريع

[👉 **المستخدمون في البر الرئيسي الصيني: انقر هنا للتنزيل (الموقع الرسمي والمرايا)**](https://jeikcode.top)

### 1. التثبيت بسطر واحد والتثبيت عبر الذكاء الاصطناعي (موصى به)

**التثبيت عبر الذكاء الاصطناعي (انسخ هذا الأمر إلى مساعدك الذكي)**

```text
ساعد المستخدم في تثبيت JeikCode. عند عدم التأكد، تحقّق من نظام التشغيل والمعمارية واسأل المستخدم إن كان يفضّل Desktop + TUI أم TUI فقط وقدّم توصيتك: https://jeikcode.top/ar/guide/installation.html
```

**التثبيت بسطر واحد (تثبيت تلقائي لسطح المكتب + TUI)**

```bash
# Linux / macOS / OpenWrt
curl -fsSL https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.sh | sh
```

```powershell
# Windows (PowerShell)
irm https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.ps1 | iex
```

> الأجهزة بلا واجهة (الصناديق، NAS، الموجّهات البرمجية) تحتاج فقط إلى ثنائي CLI. راجع [دليل التثبيت](https://jeikcode.top/ar/guide/installation).

### 2. التثبيت اليدوي لتطبيق سطح المكتب

تطبيق سطح مكتب جاهز للاستخدام ومتعدد المنصات، يتضمن WebUI مدمجة ويضيف CLI ‏`jeikcode` تلقائياً إلى PATH:

| نظام التشغيل / المعمارية | المثبّت | الوصف |
| :--- | :--- | :--- |
| **Windows** (64-bit) | [📥 **تنزيل مثبّت Windows (.exe)**](https://github.com/jeikl/JeikCode/releases/latest) | معالج تثبيت رسومي |
| **macOS** (Apple Silicon / Intel) | [🍏 **تنزيل مثبّت macOS (.dmg)**](https://github.com/jeikl/JeikCode/releases/latest) | يدعم أجهزة Apple Mac |
| **Linux** (x64: Debian / Ubuntu / عام) | [🐧 **تنزيل حزمة Linux (.deb / .AppImage)**](https://github.com/jeikl/JeikCode/releases/latest) | حزمة مستقلة |

> 🍎 **macOS: إصلاح رسالة «التطبيق تالف ولا يمكن فتحه»**:
> اسحب التطبيق إلى `/Applications` ثم نفّذ في الطرفية:
> `xattr -cr "/Applications/JeikCode Desktop.app"`

---

## 🖼️ معاينة المنتج

### CodeExplore

يمكنك بناء مخطط الكود مباشرة من WebUI باستخدام `/init`.

<p align="center">
  <img src="./assets/jeikcode-codegraph.png" width="900" alt="بناء مخطط كود من WebUI" />
</p>

### كفاءة التخزين المؤقت

اعرض استهلاك الرموز والتخزين المؤقت بعد كل طلب.

<p align="center">
  <img src="./assets/jeikcode-cache.png" width="900" alt="إحصاءات إصابة تخزين JeikCode" />
</p>

---

## 💡 البدء السريع

انتقل إلى أي مستودع شيفرة ثم شغّل:

```bash
cd /path/to/your/project
jeikcode
```

خيارات CLI الشائعة:
```bash
# البدء في دليل محدد
jeikcode -C /path/to/project

# فتح WebUI في المتصفح
jeikcode webui

# متابعة الجلسة السابقة
jeikcode -c

# تنفيذ مهمة بلا واجهة (CI/CD والسكربتات)
jeikcode -p "Investigate and fix OAuth callback 404 issue"

# الترقية إلى أحدث إصدار بنقرة واحدة
jeikcode update
```

---

## 📝 سجل التغييرات (Changelog)

> السجل الكامل في [CHANGELOG.md](./CHANGELOG.md) و[GitHub Releases](https://github.com/jeikl/JeikCode/releases).

---

## ☕ الدعم والرعاية

إذا كان JeikCode مفيداً لسير عملك، يمكنك دعم التطوير المستمر وصيانة المصدر المفتوح!

<div align="center">
  <img src="./assets/jeikpaypal.jpg" width="220" alt="PayPal Sponsor QR Code" style="border-radius: 8px; box-shadow: 0 4px 12px rgba(0,0,0,0.15);" />
</div>

---


## 📄 الترخيص

يستخدم هذا المشروع **ترخيص JeikCode للاستخدام التجاري بالتفويض**. الاستخدام غير التجاري والتعديل والتوزيع مسموحة بحرية. أي استخدام تجاري يتطلب تفويضًا كتابيًا مسبقًا من المؤلف. راجع [LICENSE](./LICENSE).
