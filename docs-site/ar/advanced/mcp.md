# بروتوكول سياق النموذج (MCP)

يدعم JeikCode أصليًا **بروتوكول سياق النموذج (Model Context Protocol - MCP)**، مما يتيح ربط قواعد البيانات الخارجية، وواجهات API التابعة لجهات خارجية، وأتمتة المتصفح، وأنظمة الملفات، وغيرها من الأدوات بالوكيل.

## 1. مواقع الإعداد والنطاق

يمتلك إعداد MCP طبقتين:

- **عام (Global)**: `$JEIKCODE_HOME/mcp.json`، والافتراضي هو `~/.jeikcode/mcp.json`؛
- **مساحة العمل (Workspace)**: `<workspace>/.jeikcode/mcp.json` عند وجوده، وإلا `<workspace>/.mcp.json`.

يُناسب إعداد مساحة العمل المشاركة عبر Git؛ بينما يُناسب الإعداد العام الأدوات والخدمات الشخصية. يتجاوز تعريف مساحة العمل التعريف العام الذي يحمل الاسم نفسه، بينما تُدمج حالة التعطيل عبر كلتا الطبقتين.

استخدم **إعدادات النظام ← MCP وSkills** وبدّل بين **عام / مساحة العمل** لإدارة كل طبقة. ولا يخلط العرض العام تجاوزات مساحة العمل داخله.

## 2. الإدارة والحالة في WebUI

توفّر صفحة **إعدادات النظام ← MCP وSkills**:

- التبديل بين النطاق العام ونطاق مساحة العمل؛
- التحرير عبر النماذج وعبر JSON؛
- عناصر تحكم التفعيل والتعطيل والوثوق وإعادة الاتصال؛
- فحص حالة الاتصال وكتالوج الأدوات؛
- إعادة التحميل الفوري بعد الحفظ دون إعادة تشغيل JeikCode.

وتفيد لوحة **MCP** في الشريط الجانبي للتحقق السريع من حالات Running / Failed / Blocked. يُحظر إعداد المشروع القادم من مستودع غير موثوق؛ ثِق به في الإعدادات أو نفّذ `/mcp trust` في الطرفية.

## 3. الإعداد السريع عبر CLI

```bash
# الإضافة إلى مساحة العمل الحالية: .jeikcode/mcp.json أولًا، وإلا .mcp.json
jeikcode mcp add playwright npx @playwright/mcp@latest

# الإضافة إلى الملف العام ~/.jeikcode/mcp.json
jeikcode mcp add playwright npx -y @playwright/mcp@latest --global

# استهداف مساحة عمل محددة
jeikcode mcp add playwright npx @playwright/mcp@latest -C /path/to/repo

# خادم GitHub MCP الرسمي البعيد
jeikcode mcp add-github-oauth github --global
jeikcode mcp login github
```

الأوامر الشائعة:

```bash
jeikcode mcp list
jeikcode mcp reload
jeikcode mcp trust
```

## 4. أوضاع دورة الحياة `scope`

يتحكم `scope` في حدود الاتصال والعملية:

```json
{
  "mcpServers": {
    "playwright": {
      "command": "npx",
      "args": ["-y", "@playwright/mcp@latest"],
      "scope": "session"
    },
    "filesystem": {
      "command": "npx",
      "args": ["-y", "@modelcontextprotocol/server-filesystem", "/workspace"],
      "scope": "project"
    },
    "shared-search": {
      "url": "https://mcp.example.com/mcp",
      "scope": "global"
    }
  }
}
```

- **`project` (الافتراضي)**: تتشارك جلسات المقدمة وجلسات الخلفية والطرفيات في مساحة العمل الواحدة الاتصالات عبر تجمّع المشروع.
- **`session`**: تحصل كل جلسة على قناة نقل وعملية مستقلة، وهو مناسب لحالة تسجيل دخول المتصفح، وأدوات التصميم، والخدمات الأخرى ذات الحالة.
- **`global`**: يُصرّح عنه في الإعدادات العامة ويُشارك عبر مساحات العمل، وهو مناسب للأدوات العامة عديمة الحالة.

## 5. دورة حياة العملية والتزامن

بعد بقاء الجلسة خاملة لمدة تتجاوز `[mcp.session] idle_ttl_secs` (600 ثانية افتراضيًا)، يغلق JeikCode عمليات MCP المرتبطة بنطاق الجلسة ويعيد تشغيلها عند الاستدعاء التالي. ويؤدي حذف جلسة أو الخروج من JeikCode إلى تنظيف جميع عمليات MCP.

يمكن لكل خادم تقييد الاستدعاءات المتزامنة عبر `maxConcurrentCalls`، الذي قيمته الافتراضية `8` ويقبل `1–64`. استخدم `1` للخدمات ذات الحالة وأبقِ القيمة الافتراضية للاستعلامات عديمة الحالة.
