# إعداد النماذج

يفصل JeikCode بين **حسابات المزودين (`provider_accounts`)** و**ملفات النماذج (`models`)**، مع دعم واجهات API الرسمية لمزودي LLM الرئيسيين وبوابات الوكيل (Proxy) وبيئات الاستدلال المحلية المتوافقة مع OpenAI (مثل vLLM وLM Studio).

---

## 1. بروتوكولات المزودين المدعومة

يدعم JeikCode أصليًا بروتوكولات اتصال LLM الصاعدة التالية:

- `chat-completions`: واجهة برمجة التطبيقات المتوافقة مع OpenAI Chat Completions وبوابات الوكيل
- `responses`: بروتوكول البث الأصلي OpenAI Responses
- `anthropic`: بروتوكول Messages الأصلي من Anthropic Claude
- `gemini`: بروتوكول Google Gemini الأصلي

---

## 2. قالب إعداد النماذج الأساسي بصيغة TOML

اضبط حسابات المزودين والنماذج في `~/.jeikcode/config.toml`:

```toml
# =============================================================================
# 1. حسابات المزودين [provider_accounts.<account_id>]
# =============================================================================
[provider_accounts.deepseek]
provider = "deepseek"                       # الإعدادات المدمجة: deepseek, openai, anthropic, zhipu, إلخ.
api_key = "sk-xxxxxxxxxxxxxxxxxxxxxxxx"
# base_url = "https://api.deepseek.com/v1" # نقاط النهاية الافتراضية مدمجة؛ تجاوزها هنا عند الحاجة

[provider_accounts.custom-proxy]
provider = "openai-compatible"              # بروتوكول OpenAI Chat Completions
api_key = "sk-xxxxxxxxxxxxxxxxxxxxxxxx"
base_url = "https://api.your-proxy.com/v1"

# =============================================================================
# 2. ملفات النماذج [models."<account_id>/<model_alias>"]
# =============================================================================
[models."deepseek/flash"]
account = "deepseek"
model = "deepseek-flash"                   # معرف النموذج الفعلي لدى المزود
context_window = 1000000                   # حد نافذة السياق بالرموز (يدعم DeepSeek V4 1M)
max_tokens = 384000                        # الحد الأقصى لرموز الإكمال
reasoning_model = true                     # التصريح عنه كنموذج استدلال/تفكير
reasoning_history = "include"              # استراتيجية إعادة تشغيل التفكير: "include" | "exclude"
reasoning_effort = "max"                   # ميزانية التفكير الافتراضية: "low" | "high" | "max"
reasoning_levels = ["low", "high", "max"]   # مستويات التبديل السريع عبر Ctrl+T في الطرفية
image_input = true                         # تفعيل إدخال الصور متعدد الوسائط مباشرة
```

---

## 3. الإدارة عبر أوامر الطرفية التفاعلية

في الطرفية التفاعلية، لا تحتاج إلى تحرير الملفات يدويًا في كل مرة؛ أدر النماذج وبيانات الاعتماد عبر أوامر الشرطة المائلة:

### تبديل النموذج النشط (`/model`)

```text
/model
```

يفتح قائمة تفاعلية تعرض النماذج المهيأة والنموذج الأساسي النشط حاليًا. استخدم مفاتيح الأسهم للتبديل السريع بين النماذج.

### إعداد المزودين ومفاتيح API (`/provider`)

```text
/provider
```

أضف أو حرّر حسابات المزودين تفاعليًا (DeepSeek وAnthropic Claude وOpenAI وGoogle Gemini وSiliconFlow وZhipu AI وMoonshot وOpenRouter وغيرها) وأدخل مفتاح API لكتابته في إعداداتك.

---

## 4. متغيرات البيئة

يمكنك أيضًا تصدير مفاتيح API عبر متغيرات البيئة، حيث يقرؤها JeikCode عند بدء التشغيل:

::: code-group

```bash [Linux / macOS]
# DeepSeek
export DEEPSEEK_API_KEY="sk-..."

# Anthropic Claude
export ANTHROPIC_API_KEY="sk-ant-..."

# OpenAI أو بوابة متوافقة
export OPENAI_API_KEY="sk-..."

# Google Gemini
export GEMINI_API_KEY="AIza..."
```

```powershell [Windows (PowerShell)]
# جلسة الطرفية الحالية
$env:DEEPSEEK_API_KEY="sk-..."
$env:ANTHROPIC_API_KEY="sk-ant-..."
$env:OPENAI_API_KEY="sk-..."

# متغير بيئة دائم للمستخدم
[Environment]::SetEnvironmentVariable("DEEPSEEK_API_KEY", "sk-...", "User")
```

:::

---

## 5. احتياطي معالج الرؤية المسبق (`vision_preprocessor_provider`)

إذا كان النموذج الأساسي النشط لديك نموذجًا نصيًا للبرمجة فقط ولكنك تحتاج إلى إرفاق لقطات شاشة أو أصول تصميم:

```toml
# ملف النموذج المستخدم للمعالجة المسبقة وتحليل مرفقات الصور
vision_preprocessor_provider = "custom/claude-sonnet"
```

يقوم الوكيل تلقائيًا بتوجيه الصور المرفقة إلى هذا النموذج الداعم للرؤية أولًا، ويحوّل مخططات واجهة المستخدم وآثار المكدس إلى أوصاف منظمة قبل توجيه الطلب إلى النموذج الأساسي.
