use super::messages::{CompactFoldReason, Msg};
use std::borrow::Cow;

pub(super) fn ar(msg: Msg<'_>) -> Cow<'static, str> {
    match msg {
        Msg::SessionShared => "تمت مشاركة الجلسة الحالية (مزامنة مباشرة مع المتصفح)".into(),
        Msg::SessionModelRequired => "لم يتم تكوين أي نموذج: استخدم /model أو /provider لإضافة نموذج قبل بدء المحادثة.".into(),
        Msg::ConfigSyncIntroduction => "\n🔍 تم اكتشاف تغييرات في الإعدادات الافتراضية (تبقى النماذج المخصصة والاختيار الافتراضي والمستويات محمية):\n   عناصر MCP / skills غير محددة افتراضيًا. استخدم مفتاح المسافة لتحديدها واستبدالها.\n   الملفات أو المجلدات المراد تحديثها (↑/↓ للتنقل، [Space] تحديد/إلغاء، [d] عرض الفرق، [a] تحديد الكل، [Enter] تحديث، [ESC] تخطي):\n".into(),
        Msg::ConfigSyncSourceTarget { change, source, target } => match change {
            super::ConfigSyncChange::New => format!("المصدر: {source} ← الهدف (إنشاء): {target}").into(),
            super::ConfigSyncChange::Modified => format!("المصدر: {source} ← الهدف (استبدال): {target}").into(),
            super::ConfigSyncChange::Obsolete => format!("الهدف (تنظيف/ترحيل): {target}").into(),
        },
        Msg::ServerNoServices => "لا توجد خدمات JeikCode مثبتة.".into(),
        Msg::WelcomeBannerLine1 => "مرحبًا بك في JeikCode — مساعد البرمجة بالذكاء الاصطناعي في الطرفية".into(),
        Msg::WelcomeBannerLine2 => "اكتب سؤالاً أو مهمة للبدء. اكتب / لعرض قائمة الأوامر.".into(),
        Msg::WelcomeOptionConfigureManually => "تكوين يدوي".into(),
        Msg::WelcomeOptionConfigureManuallyHint => "إدخال مفتاح API وعنوان URL المخصص".into(),
        Msg::WelcomeOptionSkip => "تخطي الآن".into(),
        Msg::WelcomeOptionSkipHint => "الانتقال مباشرة إلى الدردشة والتكوين لاحقًا".into(),
        Msg::WelcomeTipsHeading => "نصائح للبدء:".into(),
        Msg::WelcomeTipModel => "تبديل النموذج النشط".into(),
        Msg::WelcomeTipProvider => "إدارة المزودين".into(),
        Msg::WelcomeTipModels => "إدارة النماذج".into(),
        Msg::WelcomeTipResume => "عرض سجل الجلسات".into(),
        Msg::WelcomeTipSkills => "عرض المهارات المتاحة".into(),
        Msg::WelcomeTipPlugin => "إدارة الإضافات والأسواق".into(),
        Msg::WelcomeTipWebui => "فتح واجهة الويب".into(),
        Msg::WelcomeTipMcp => "التحقق من حالة خوادم MCP".into(),
        Msg::WelcomeTipPlan => "التبديل إلى وضع الخطة (Plan)".into(),
        Msg::WelcomeTipSession => "بدء جلسة جديدة".into(),
        Msg::WelcomeTipGoal => "تفعيل وضع الأهداف".into(),
        Msg::WelcomeTipInit => "تهيئة تكوين المشروع".into(),
        Msg::WelcomeTipLanguage => "تغيير اللغة".into(),
        Msg::ProviderPanelTabAccounts => "المزودون".into(),
        Msg::ProviderPanelTabModels => "النماذج".into(),
        Msg::ProviderPanelEmptyAccounts => "(لا يوجد مزودون — اضغط على Ctrl+A للإضافة)".into(),
        Msg::ProviderPanelTabEndpoints => "نقاط النهاية".into(),
        Msg::ProviderPanelAddEndpointRow => "+ إضافة نقطة نهاية".into(),
        Msg::ProviderPanelEndpointsHint => "Enter افتراضي · Ctrl+A إضافة · Ctrl+E تعديل · Ctrl+Dx2 حذف · Tab · Esc".into(),
        Msg::ProviderPanelFilteredEndpointsHint { account } =>
            format!("[{account}] · Enter افتراضي · Ctrl+A إضافة · Ctrl+E تعديل · Ctrl+Dx2 حذف · Tab الكل · Esc").into(),
        Msg::ProviderPanelAddEndpointTitle => "[إضافة نقطة نهاية]".into(),
        Msg::ProviderPanelEditEndpointTitle { id } =>
            format!("[تعديل نقطة النهاية {id}]").into(),
        Msg::ProviderPanelEndpointFormHint => "مسافة تبديل · Ctrl+S حفظ · Esc رجوع".into(),
        Msg::ProviderPanelEndpointSaved => "تم حفظ نقطة النهاية.".into(),
        Msg::ProviderPanelNoMatchingAccounts => "(لا يوجد مزود مطابق)".into(),
        Msg::ProviderPanelEmptyModels => "(لا توجد نماذج — اضغط على Ctrl+A للإضافة)".into(),
        Msg::ProviderPanelNoMatchingModels => "(لا يوجد نموذج مطابق)".into(),
        Msg::ProviderPanelLegacyBadge => "قديم".into(),
        Msg::ProviderPanelDefaultBadge => "افتراضي".into(),
        Msg::ProviderPanelModelCount { count } => format!("{count} نماذج").into(),
        Msg::ProviderPanelAddModelRow => "+ إضافة نموذج".into(),
        Msg::ProviderPanelAddProviderRow => "+ إضافة مزود مخصص".into(),
        Msg::ProviderPanelCustomProvider => "مزود مخصص".into(),
        Msg::ProviderPanelAccountsHint =>
            "Ctrl+A إضافة · Enter/Ctrl+E تعديل · Ctrl+Dx2 حذف · Tab · Esc".into(),
        Msg::ProviderPanelModelsHint =>
            "Enter افتراضي · Ctrl+A إضافة · Ctrl+E تعديل · Ctrl+Dx2 حذف · Tab · Esc".into(),
        Msg::ProviderPanelFilteredModelsHint { account } =>
            format!("[{account}] · Enter افتراضي · Ctrl+A إضافة · Ctrl+E تعديل · Ctrl+Dx2 حذف · Tab الكل · Esc").into(),
        Msg::ProviderPanelModelSaved { model } => format!("تم حفظ النموذج \"{model}\".").into(),
        Msg::ProviderPanelImageDirectWhileVlSet => {
            "يتم إرسال الصور مباشرة إلى هذا النموذج؛ عطل إدخال الصور لاستخدام VL.".into()
        }
        Msg::ProviderPanelAddTitle => "[إضافة مزود]".into(),
        Msg::ProviderPanelEditAccountTitle { account } =>
            format!("[تعديل المزود {account}]").into(),
        Msg::ProviderPanelAddModelTitle => "[إضافة نموذج]".into(),
        Msg::ProviderPanelEditModelTitle => "[تعديل النموذج]".into(),
        Msg::ProviderPanelFieldVendor => "المزود".into(),
        Msg::ProviderPanelFieldProvider => "المزود".into(),
        Msg::ProviderPanelFieldAccount => "المزود".into(),
        Msg::ProviderPanelFieldEndpoint => "نقطة النهاية".into(),
        Msg::ProviderPanelFieldEndpoints { count } => format!("نقاط النهاية ({count})").into(),
        Msg::ProviderPanelEndpointCount { count } => format!("{count} نقاط نهاية").into(),
        Msg::ProviderPanelEndpointFullUrl => "مخصص".into(),
        Msg::ProviderPanelSaveButton => "حفظ".into(),
        Msg::ProviderPanelFieldName => "الاسم".into(),
        Msg::ProviderPanelFieldProtocol => "البروتوكول".into(),
        Msg::ProviderPanelRequired => "(مطلوب)".into(),
        Msg::ProviderPanelLocked => "(مقفل)".into(),
        Msg::ProviderPanelFieldBaseUrl => "عنوان URL الأساسي".into(),
        Msg::ProviderPanelFieldApiKey => "مفتاح API".into(),
        Msg::ProviderPanelFieldModel => "النموذج".into(),
        Msg::ProviderPanelFieldWindow => "نافذة السياق".into(),
        Msg::ProviderPanelFieldMaxTokens => "الحد الأقصى للإخراج".into(),
        Msg::ProviderPanelRecommended => "موصى به".into(),
        Msg::ProviderPanelCapabilitySourceVendorList => "تصريح المزود".into(),
        Msg::ProviderPanelCapabilitySourceModelsDev => "إجماع الكتالوج".into(),
        Msg::ProviderPanelCapabilitySourceNameInference => "استنتاج من الاسم".into(),
        Msg::ProviderPanelCapabilitySourceUnknown => "لم يتم الكشف".into(),
        Msg::ProviderPanelFieldSupportsVision => "إدخال الصور".into(),
        Msg::ProviderPanelVisionYes => "نعم [✓]".into(),
        Msg::ProviderPanelVisionNo => "لا [ ]".into(),
        Msg::ProviderPanelFieldSupportsVideo => "هل يدعم الفيديو؟".into(),
        Msg::ProviderPanelFieldSupportsAudio => "هل يدعم الصوت؟".into(),
        Msg::ProviderPanelFieldSupportsRichMedia => "هل يدعم المستندات والوسائط المتعددة؟".into(),
        Msg::ProviderPanelFieldReasoningModel => "نموذج تفكير".into(),
        Msg::ProviderPanelFieldReasoningHistory => "سجل التفكير".into(),
        Msg::ProviderPanelReasoningYes => "نعم [✓]".into(),
        Msg::ProviderPanelReasoningNo => "لا [ ]".into(),
        Msg::ProviderPanelFieldMakeDefault => "تعيين كافتراضي".into(),
        Msg::ProviderPanelSwitchHint => "".into(),
        Msg::ProviderPanelSearchHint => "Enter".into(),
        Msg::ProviderPanelPickProviderTitle => "اختر المزوّد".into(),
        Msg::ProviderPanelPickAccountTitle => "اختر المزود".into(),
        Msg::ProviderPanelPickEndpointTitle => "اختر نقطة النهاية".into(),
        Msg::ProviderPanelSelectHint => "Enter تأكيد · Esc رجوع".into(),
        Msg::ProviderPanelEnterSearch => "Enter بحث".into(),
        Msg::ProviderPanelNoMatches => "لا توجد خيارات مطابقة".into(),
        Msg::ProviderPanelEnvHint { env } => format!("فارغ يستخدم ${env}").into(),
        Msg::ProviderPanelDefaultValue => "مقترح تلقائيًا".into(),
        Msg::ProviderPanelKeepOriginal => "فارغ للاحتفاظ بالقيمة الحالية".into(),
        Msg::ProviderPanelProviderFormHint => "مسافة تبديل · Esc رجوع".into(),
        Msg::ProviderPanelAccountFormHint => "Esc رجوع".into(),
        Msg::ProviderPanelAddAccountHint => "مسافة تبديل · Ctrl+N إضافة · Ctrl+D حذف · Ctrl+S حفظ · Esc رجوع".into(),
        Msg::ProviderPanelEditAccountLockedHint => "مسافة تبديل · Ctrl+S حفظ · Esc رجوع".into(),
        Msg::ProviderPanelEditAccountHint => "مسافة تبديل · Ctrl+N إضافة · Ctrl+D حذف · Ctrl+S حفظ · Esc رجوع".into(),
        Msg::ProviderPanelAccountNeedsKeyHint => "(المزود غير مهيأ بعد)".into(),
        Msg::ProviderPanelModelFormHint => "مسافة تبديل · Ctrl+S حفظ · Esc رجوع".into(),
        Msg::ProviderPanelModelPlaceholder => "—".into(),
        Msg::ProviderPanelUpstreamListLabel => "نماذج المزود".into(),
        Msg::ProviderPanelUpstreamPickHint => "Tab/Enter".into(),
        Msg::ProviderPanelUpstreamLoading => "جارٍ التحميل…".into(),
        Msg::ProviderPanelUpstreamLoaded { n } =>
            format!("{n} نماذج").into(),
        Msg::ProviderPanelUpstreamEmpty => "القائمة فارغة — اكتب معرف النموذج مباشرة".into(),
        Msg::ProviderPanelUpstreamFailed { error } =>
            format!("فشل جلب القائمة ({error}) — اكتب معرف النموذج").into(),
        Msg::ProviderPanelUpstreamNoUrl => "لا يوجد عنوان URL — اكتب معرف النموذج".into(),
        Msg::ModelPickerTitle => "اختيار نموذج".into(),
        Msg::ModelPickerSearchPlaceholder => "ابحث بالنموذج أو المزود أو النوع…".into(),
        Msg::ModelsManagerTitle => "إدارة النماذج".into(),
        Msg::ModelsManagerHint => "Enter تعديل · Ctrl+A إضافة · Ctrl+D حذف · Esc رجوع".into(),
        Msg::ModelsAddNewRow => "+ إضافة نموذج جديد".into(),
        Msg::ModelsDeleteConfirmTitle => "حذف النموذج".into(),
        Msg::ModelsDeleteConfirmBody { provider, model } =>
            format!("حذف {provider} · {model}؟").into(),
        Msg::ModelsDeleteConfirmYes => "حذف".into(),
        Msg::ModelsDeleteConfirmNo => "إلغاء".into(),
        Msg::ModelPickerNoModelsConfigured => "(لا توجد نماذج مجهزة — استخدم /provider للإضافة)".into(),
        Msg::ModelPickerNoModelsMatch => "(لا يوجد نموذج مطابق)".into(),
        Msg::ModelPickerNoModelsMatchQuery { query } =>
            format!("(لا توجد نماذج مطابقة لـ \"{query}\" — مسافة للخلف للمسح)").into(),
        Msg::ModelSwitched { provider, model } =>
            format!("  تم التبديل إلى {provider} · {model} لهذه الجلسة\n").into(),
        Msg::ModelSwitchedAndDefault { provider, model } =>
            format!("  تم التبديل إلى {provider} · {model} وتعيينه كافتراضي للجلسات الجديدة\n").into(),
        Msg::LanguageSwitched { label, locale } =>
            format!("✓ تم تغيير اللغة إلى {label} ({locale})\n").into(),
        Msg::CmdDescHelp => "عرض المساعدة والأوامر المتاحة".into(),
        Msg::CmdDescModel => "تبديل النموذج".into(),
        Msg::CmdDescProvider => "إضافة مزود".into(),
        Msg::CmdDescQuit => "إنهاء JeikCode".into(),
        Msg::StreamStalled => "اضغط على esc للإلغاء".into(),
        Msg::CompactNothingShort => "(لا شيء لضغطه — المحادثة قصيرة)\n".into(),
        Msg::CompactStarting => "(جارٍ الضغط بملخص LLM...)\n".into(),
        Msg::CompactInterrupted => "(تمت مقاطعة الضغط — تغيّر coding runtime أو توقف)\n".into(),
        Msg::CompactWindowTooSmall { window, overhead } =>
            format!("نافذة سياق النموذج المستهدف ({window}) صغيرة جداً مقارنةً بتعليمات النظام وتعريفات الأدوات وعبء التلخيص (نحو {overhead}). تم إيقاف الضغط التلقائي مؤقتاً؛ وسّع النافذة أو انتقل إلى نموذج أكبر أو ابدأ جلسة جديدة.").into(),
        Msg::CompactModelDownshiftNote { from_window, to_window } =>
            format!("تم الضغط باستخدام النموذج السابق ({from_window} → {to_window})").into(),
        Msg::CompactUnavailableDuringSync => "لا يمكن الضغط أثناء المزامنة الحية؛ نفّذ /sync off أولاً".into(),
        Msg::CompactUnavailableDuringResync => "لا يمكن الضغط حتى يستعيد runtime المحلي آخر محادثة متزامنة".into(),
        Msg::LocalRuntimeRestorePending => "يقوم runtime المحلي باستعادة المحادثة المتزامنة؛ يُرجى الانتظار".into(),
        Msg::LocalRuntimeRestoreTimedOut => "انتهت مهلة استعادة runtime المحلي؛ تمت استعادة المزامنة الحية".into(),
        Msg::CompactNothingNoSavings { before, after } =>
            format!("(لا شيء لضغطه — لن يوفّر tokens: {} → {})\n", before, after).into(),
        Msg::CompactDropped { messages, before, after } =>
            format!("(تم الضغط — حُذفت {} رسائل، {} → {} tokens)\n", messages, before, after).into(),
        Msg::Compacting => "جارٍ الضغط…".into(),
        Msg::CompactingSlow => "جارٍ الضغط… (بطيء)".into(),
        Msg::CompactMarkDrain { messages, before, after } =>
            format!("تم الضغط · تم تلخيص {} رسالة · ~{}→~{} tok", messages, before, after).into(),
        Msg::CompactMarkStub { saved, reason } if reason.is_empty() =>
            format!("تم طيّ مخرجات الأداة · توفير ~{} tok", saved).into(),
        Msg::CompactMarkStub { saved, reason } =>
            format!("تم طيّ مخرجات الأداة ({}) · توفير ~{} tok", reason, saved).into(),
        Msg::CompactFoldReason(reason) => match reason {
            CompactFoldReason::ColdCache => "ذاكرة مؤقتة باردة خاملة، طي مجاني",
            CompactFoldReason::PrecomputeUnavailable =>
                "فشل الضغط المسبق، تم تفعيل الطي الهندسي",
            CompactFoldReason::MaxWatermark => "بلغ الحد الأقصى للماء، طي هندسي طارئ",
            CompactFoldReason::ColdWatermark => "بلغت الذاكرة الباردة الحد، طي هندسي",
            CompactFoldReason::Threshold => "بلغ حد الضغط، طي هندسي",
            CompactFoldReason::Suppressed => "تم كبت الملخص، استخدام الطي الهندسي",
            CompactFoldReason::SummaryFailed =>
                "فشل الملخص، الرجوع إلى طي مخرجات الأدوات",
            CompactFoldReason::SummaryTimedOut =>
                "انتهت مهلة الملخص، الرجوع إلى طي مخرجات الأدوات",
            CompactFoldReason::ManualFallback =>
                "لا يوجد ما يمكن تلخيصه في الضغط اليدوي، الرجوع إلى طي مخرجات الأدوات",
            CompactFoldReason::OverflowFold =>
                "تجاوز السياق، طي مخرجات الأدوات بشكل طارئ",
            CompactFoldReason::OverflowTruncate => "تجاوز السياق، اقتطاع الرسائل الطويلة",
        }
        .into(),
        Msg::AgentRetryEmpty { attempt, max, wait } => if wait > 0 {
            format!("أعاد النموذج استجابة فارغة، ستتم إعادة المحاولة خلال {wait} ثانية ({attempt}/{max})…")
        } else {
            format!("أعاد النموذج استجابة فارغة، جارٍ إعادة المحاولة ({attempt}/{max})…")
        }.into(),
        Msg::AgentRetryThinking { attempt, max, wait } => if wait > 0 {
            format!("أعاد النموذج التفكير فقط، ستتم إعادة المحاولة خلال {wait} ثانية ({attempt}/{max})…")
        } else {
            format!("أعاد النموذج التفكير فقط، جارٍ إعادة المحاولة ({attempt}/{max})…")
        }.into(),
        Msg::AgentRetryMalformed { attempt, max, wait } => if wait > 0 {
            format!("تنسيق الاستجابة غير صالح، ستتم إعادة المحاولة خلال {wait} ثانية ({attempt}/{max})…")
        } else {
            format!("تنسيق الاستجابة غير صالح، جارٍ إعادة المحاولة ({attempt}/{max})…")
        }.into(),
        Msg::AgentRetryFirstToken { secs, attempt, max } =>
            format!("استجابة النموذج بطيئة: لم تصل أي بيانات خلال {secs} ثانية، جارٍ إعادة المحاولة ({attempt}/{max})…").into(),
        Msg::AgentRetryApi { reason, wait, attempt, max } =>
            format!("خطأ API {reason}، ستتم إعادة المحاولة خلال {wait} ثانية ({attempt}/{max})…").into(),
        Msg::AgentOverWindow { estimate_k, window_k, buffer_k } =>
            format!(
                "وصل الطلب (~{estimate_k}K tokens) إلى حد السياق (النافذة ~{window_k}K − الاحتياطي {buffer_k}K): اختصر الإدخال أو انتقل إلى نموذج بنافذة أكبر."
            ).into(),
        Msg::AgentContextOverflow { round, attempt } =>
            format!("تجاوز السياق في الجولة {round} (المحاولة {attempt})؛ جارٍ الضغط وإعادة المحاولة").into(),
        Msg::AgentReasoningCompatFallback =>
            "رفض النموذج الحالي سجل التفكير من نموذج آخر؛ جارٍ استبعاد الكتل غير المتوافقة وإعادة المحاولة".into(),
        Msg::AgentReasoningCompatRecovered =>
            "تمت استعادة الطلب بعد عزل سجل التفكير غير المتوافق لهذا النموذج (يبقى السجل الأصلي محفوظاً)".into(),
        Msg::AgentStreamReconnecting { attempt, max } =>
            format!("انتهت مهلة سكون البث — جارٍ إعادة الاتصال ({attempt}/{max})").into(),
        Msg::AgentResponseTruncated => "تم اقتطاع الاستجابة: finish_reason=length".into(),
        Msg::AgentUnsupportedSnapshot { version, supported } =>
            format!("إصدار اللقطة {version} غير مدعوم (المدعوم {supported})؛ جارٍ البدء بجلسة فارغة").into(),
        Msg::AgentModelHighLatencyTerminal { retries, secs } =>
            format!("زمن استجابة النموذج مرتفع جدًا، يُرجى المحاولة لاحقًا ({retries} محاولات متتالية دون أول استجابة خلال {secs} ثانية)").into(),
        Msg::AgentExhaustedMalformed { max } =>
            format!("أعاد النموذج استجابات غير قابلة للتحليل {max} مرات متتالية (عطل مؤقت من المزوّد). يمكنك إعادة المحاولة الآن أو لاحقًا.").into(),
        Msg::AgentExhaustedThinkingOverWindowIntro { max } =>
            format!("أعاد النموذج التفكير فقط دون نص أو أدوات {max} مرات متتالية. يتجاوز هذا الطلب نافذة السياق — اختصر الإدخال أو استخدم /compact ثم أعد المحاولة.").into(),
        Msg::AgentExhaustedThinkingOverWindowSize { max, prompt_k, window_k } =>
            format!("أعاد النموذج التفكير فقط دون نص أو أدوات {max} مرات متتالية. الطلب الحالي ~{prompt_k}K tokens قريب من نافذة النموذج (~{window_k}K)؛ يُنصح باستخدام /compact أو اختصار الإدخال.").into(),
        Msg::AgentExhaustedThinkingGeneric { max } =>
            format!("أعاد النموذج التفكير فقط دون نص أو أدوات {max} مرات متتالية. يمكنك إعادة المحاولة الآن أو لاحقًا.").into(),
        Msg::AgentExhaustedEmptyOverWindowIntro { max } =>
            format!("أعاد النموذج استجابات فارغة {max} مرات متتالية. يتجاوز هذا الطلب نافذة السياق — اختصر الإدخال أو استخدم /compact ثم أعد المحاولة.").into(),
        Msg::AgentExhaustedEmptyOverWindowSize { max, prompt_k, window_k } =>
            format!("أعاد النموذج استجابات فارغة {max} مرات متتالية. الطلب الحالي ~{prompt_k}K tokens قريب من نافذة النموذج (~{window_k}K)؛ يُنصح باستخدام /compact أو اختصار الإدخال.").into(),
        Msg::AgentExhaustedEmptyGeneric { max } =>
            format!("أعاد النموذج استجابات فارغة {max} مرات متتالية (عطل مؤقت من المزوّد لا يتعلق بطول السياق). يمكنك إعادة المحاولة الآن أو لاحقًا.").into(),
        Msg::AgentStatusRateLimited => "تم تجاوز حد معدل الطلبات أو نفاد الحصة".into(),
        Msg::AgentStatusUpstreamUnavailable => "الخدمة البعيدة غير متاحة مؤقتًا".into(),
        Msg::AgentStatusResponseTimeout => "انتهت مهلة استجابة النموذج".into(),
        Msg::AgentStatusConnectionFailed => "فشل الاتصال بالشبكة".into(),
        Msg::AgentStatusInsufficientBalance => "رصيد الحساب غير كافٍ".into(),
        Msg::AgentStatusUnauthorized => "مفتاح API غير مصرح به أو منتهي الصلاحية".into(),
        Msg::StreamReadRetryExhausted { attempts } =>
            format!("انقطع اتصال الشبكة: أغلق المضيف البعيد الاتصال أو أعاد ضبطه وفشلت إعادة الاتصال بعد {attempts} محاولات. يمكنك إعادة المحاولة.").into(),
        Msg::StreamReadPartialResponse =>
            "انقطعت الاستجابة: تم الاحتفاظ بالجزء الآمن من الاستجابة ويمكنك المتابعة.".into(),
        Msg::StreamReadInterrupted =>
            "انقطع اتصال الشبكة: أغلق المضيف البعيد الاتصال أو أعاد ضبطه. يمكنك إعادة المحاولة.".into(),
        Msg::AgentAutoRetry { max } =>
            format!("انقطع الاتصال، جارٍ إعادة الاتصال تلقائيًا (حتى {max} محاولات) مع الاحتفاظ بالمخرجات الحالية…").into(),
        Msg::AgentRetryProgress { attempt, max } =>
            format!("انقطع الاتصال مع الاحتفاظ بالمخرجات الحالية، إعادة المحاولة {attempt}/{max}").into(),
        Msg::AgentRetryStallProgress { attempt, max, has_output } => if has_output {
            format!("توقف البث بسبب انتهاء المهلة مع الاحتفاظ بالمخرجات الحالية، إعادة المحاولة {attempt}/{max}")
        } else {
            format!("توقف البث بسبب انتهاء المهلة، إعادة المحاولة {attempt}/{max}")
        }.into(),
        Msg::AgentRetryDropProgress { attempt, max, has_output } => if has_output {
            format!("انقطع اتصال الشبكة مع الاحتفاظ بالمخرجات الحالية، إعادة المحاولة {attempt}/{max}")
        } else {
            format!("انقطع اتصال الشبكة، إعادة المحاولة {attempt}/{max}")
        }.into(),
        Msg::AgentRetryRecovered { attempts } =>
            format!("تمت استعادة الاتصال بعد {attempts} محاولة، جارٍ المتابعة").into(),
        Msg::AgentStreamTimeoutTerminal =>
            "استمرت مهلة البث في الانتهاء بعد محاولات إعادة الاتصال التلقائي؛ تم إنهاء هذه الجولة".into(),
        Msg::AgentRateLimitedWaiting { secs } =>
            format!("تم بلوغ حد المعدل، ستتم إعادة المحاولة تلقائيًا بعد {secs} ثانية…").into(),
        Msg::AgentRateLimitedPaused { detail } => if detail.trim().is_empty() {
            "تم بلوغ حصة حد المعدل وتوقف التنفيذ مؤقتًا؛ انتظر إعادة التعيين أو بدّل النموذج للمتابعة".into()
        } else {
            format!("تم الإيقاف المؤقت بسبب حد المعدل: {detail}").into()
        },
        Msg::AgentStreamTimeoutPartialResponse =>
            "انتهت مهلة البث بعد استجابة جزئية؛ تم الاحتفاظ بالجزء المستلم ويمكنك المتابعة.".into(),
        Msg::StreamReadResetHint =>
            "يحدث هذا الخطأ غالبًا في شبكات الشركات أو بيئات الوكيل؛ يُرجى التحقق من إعدادات الوكيل أو VPN أو جدار الحماية.".into(),
        Msg::StreamReadDetailsPrefix => "التفاصيل: ".into(),
        Msg::AgentEchoLoopNotice { final_warning } => if final_warning {
            "احتمال حلقة تكرار: تم رصد تكرار نفس المخرجات واستدعاءات الأدوات؛ يُطلب من النموذج تغيير المسار قبل إيقاف هذه الجولة.".into()
        } else {
            "احتمال حلقة تكرار: تم رصد تكرار نفس المخرجات واستدعاءات الأدوات؛ يُطلب من النموذج تغيير المسار.".into()
        },
        Msg::AgentEchoLoopTerminal { rounds } =>
            format!("تم الإيقاف: أعاد النموذج نفس نمط التفكير والنص واستدعاء الأدوات لمدة {rounds} جولات متتالية").into(),
        Msg::AgentToolLoopWarning { threshold } =>
            format!("احتمال حلقة أدوات: أعاد الاستدعاء نفسه أو دفعة القراءة فقط نفس النتيجة {threshold} مرات؛ يُطلب من النموذج تغيير المسار").into(),
        Msg::AgentToolLoopTerminal { threshold } =>
            format!("تم اكتشاف حلقة أدوات: أعاد الاستدعاء نفسه أو دفعة القراءة فقط نفس النتيجة {threshold} مرات؛ تم الإيقاف قبل إرسال طلب جديد").into(),
        Msg::AgentRepeatLoopTerminal { rounds } =>
            format!("تم الإيقاف: كرر النموذج نفس نمط استدعاءات الأدوات لمدة {rounds} جولات متتالية").into(),
        Msg::AgentMaxRoundsReached { cap } =>
            format!("تم بلوغ الحد الأقصى للجولات ({cap})؛ تم إيقاف استدعاء الأدوات لتلخيص التقدم والخطوات التالية.").into(),
        Msg::ProviderStepType => {
            "النوع؟ (chat-completions / responses / anthropic / gemini)".into()
        }
        Msg::ProviderStepTypeWithHint { current } => format!(
            "النوع؟ [{current}] (chat-completions / responses / anthropic / gemini، اتركه فارغاً للإبقاء)"
        )
        .into(),
        Msg::ProviderUnknownType => {
            "نوع غير معروف. اختر chat-completions / responses / anthropic / gemini.".into()
        }
        Msg::ProviderUnknownTypeEdit => {
            "نوع غير معروف. اختر chat-completions / responses / anthropic / gemini أو اتركه فارغاً."
                .into()
        }
        Msg::RemoteTlsEmptyDomain => "(لم يتم إدخال نطاق)".into(),
        Msg::RemoteTlsEmptyPath => "(لم يتم إدخال مسار)".into(),
        Msg::RemoteTlsLogSelfSignedInit => "[01/04] جارٍ تهيئة مهمة إصدار شهادة الشبكة المحلية الموقّعة ذاتيًا...".into(),
        Msg::RemoteTlsLogSelfSignedCa { ips } => format!("[02/04] جارٍ تجهيز المرجع الجذري المحلي وعناوين SAN ({ips})...").into(),
        Msg::RemoteTlsLogSelfSignedSaved => "[03/04] تم إصدار شهادة خادم ECDSA P-256 وحفظها في ~/.jeikcode/certs/self-signed/.".into(),
        Msg::RemoteTlsLogSelfSignedApply => "[04/04] تم التحقق من الشهادة والمفتاح؛ جارٍ إعادة تحميل HTTPS فوريًا...".into(),
        Msg::RemoteTlsLogAcmeInit => "[01/05] جارٍ تهيئة مهمة إصدار شهادة Let's Encrypt...".into(),
        Msg::RemoteTlsLogAcmeAccount { domain } => format!("[02/05] جارٍ جلب دليل ACME وتسجيل حساب بدون بريد إلكتروني ({domain})...").into(),
        Msg::RemoteTlsLogAcmePort80 => "[03/05] تم تشغيل مستمع HTTP-01 مؤقت على المنفذ 80؛ بانتظار تحقق الجهة المُصدرة...".into(),
        Msg::RemoteTlsLogAcmePort80Fallback { port, err } => format!("[03/05] ملاحظة: تعذر ربط المنفذ 80 مباشرة ({err})؛ يظل التحقق ممكنًا عبر الوكيل العكسي إلى المنفذ {port}...").into(),
        Msg::RemoteTlsLogAcmeTrigger => "[03/05] تم تسجيل رمز التحقق HTTP-01 وإشعار Let's Encrypt لبدء التحقق...".into(),
        Msg::RemoteTlsLogAcmeCsr { domain } => format!("[04/05] تم التحقق من ملكية النطاق؛ جارٍ إرسال CSR وتنزيل الشهادة ({domain})...").into(),
        Msg::RemoteTlsLogAcmeApply => "[05/05] تم التحقق من الشهادة وحفظها في ~/.jeikcode/certs/acme/؛ جارٍ تفعيل HTTPS...".into(),
        Msg::RemoteTlsLogCustomInit => "[01/03] جارٍ تهيئة محلل الشهادة المحلية المخصصة...".into(),
        Msg::RemoteTlsLogCustomRead { cert, key } => format!("[02/03] جارٍ قراءة الشهادة ({cert}) والمفتاح الخاص ({key}) والتحقق منهما...").into(),
        Msg::RemoteTlsLogCustomApply { hosts } => format!("[03/03] تم التحقق من الشهادة (المضيفون: {hosts})؛ جارٍ إعادة تحميل HTTPS...").into(),
        Msg::RemoteTlsLogSucceeded => "[OK] تم إصدار الشهادة والتحقق منها وحفظها وتفعيلها بنجاح.".into(),
        Msg::RemoteTlsLogStopped => "[STOP] أوقف المستخدم مهمة إصدار الشهادة.".into(),
        Msg::RemoteTlsLogRestartInterrupted => "[STOP] تم رصد إعادة تشغيل الخدمة؛ انقطعت المهمة السابقة. انقر إعادة المحاولة.".into(),
        Msg::RemoteTlsLogErrorLine { detail } => format!("[ERR] {detail}").into(),
        Msg::RemoteTlsErrRestartInterrupted => "انقطعت مهمة إصدار الشهادة السابقة بسبب إعادة تشغيل الخدمة؛ انقر إعادة المحاولة للمتابعة.".into(),
        Msg::RemoteTlsErrStopped => "تم إيقاف إصدار الشهادة. عدّل الإعدادات أو انقر إعادة المحاولة.".into(),
        Msg::RemoteTlsErrNoIps => "لم يتم اكتشاف أي عنوان IP استماع متاح لإصدار شهادة LAN الموقّعة ذاتيًا.".into(),
        Msg::RemoteTlsErrCancelled => "ملغى".into(),
        Msg::RemoteTlsErrCustomPathsMissing => "أدخل مساري ملف الشهادة والمفتاح الخاص بالكامل قبل عرض روابط الوصول.".into(),
        Msg::RemoteTlsErrCustomNoHosts => "الشهادة لا تحتوي على أسماء SAN أو CN؛ تعذر تحديد روابط الوصول.".into(),
        Msg::RemoteTlsErrInvalidDomain => "أدخل نطاقًا عامًا صالحًا (مثل ai.example.com)، ولا يُسمح بعنوان IP أو بقيمة فارغة.".into(),
        Msg::RemoteTlsErrAcmeTimeout { domain } => format!("انتهت مهلة تحقق HTTP-01 للنطاق {domain}. تأكد من指向 DNS إلى هذا الجهاز ووصول المنفذ 80.").into(),
        Msg::RemoteTlsErrAcmeFailed { domain } => format!("فشل تحقق ACME للنطاق {domain}؛ تحقق من DNS والمنفذ 80 ثم أعد المحاولة.").into(),
        Msg::RemoteTlsErrSavedVerify { detail } => format!("فشل التحقق من الشهادة المحفوظة: {detail}").into(),
        Msg::RemoteTlsErrReadFile { path, detail } => format!("فشل قراءة الملف {path}: {detail}").into(),
        Msg::RemoteTlsErrPemInvalid { detail } => format!("ملف PEM للشهادة أو المفتاح غير صالح: {detail}").into(),
        Msg::RemoteTlsErrAcmeRequest { detail } => format!("خطأ في طلب ACME: {detail}").into(),
        Msg::RemoteTlsErrNeedSelfSigned => "لم يتم إنشاء شهادة LAN الموقّعة ذاتيًا بعد؛ انقر تطبيق للإنشاء.".into(),
        Msg::RemoteTlsErrMissingSelfSignedKey => "تعذر العثور على ملف المفتاح الخاص لشهادة LAN.".into(),
        Msg::RemoteTlsErrNoDomainConfigured => "لم يتم تكوين نطاق بعد.".into(),
        Msg::RemoteTlsErrNoAcmeCert { domain } => format!("لم يتم إصدار شهادة Let's Encrypt للنطاق {domain} بعد؛ انقر تطبيق للإصدار.").into(),
        Msg::RemoteTlsErrMissingAcmeKey { domain } => format!("ملف المفتاح الخاص للنطاق {domain} غير موجود.").into(),
        Msg::OnboardingStepHeaderInstallCli => "الخطوة 3/4 · تثبيت CLI".into(),
        Msg::OnboardingInstallCliPrompt =>
            "لم يتم تثبيت JeikCode CLI في مسار النظام PATH بعد. هل تريد تثبيت jeikcode كأمر للنظام؟".into(),
        Msg::OnboardingInstallCliYes => "نعم".into(),
        Msg::OnboardingInstallCliYesHint =>
            "تثبيت jeikcode في PATH لتشغيله من أي طرفية".into(),
        Msg::OnboardingInstallCliNo => "لا".into(),
        Msg::OnboardingInstallCliNoHint => "تخطي الآن ومتابعة الإعداد".into(),
        Msg::OnboardingInstallCliInstalling => "جارٍ تثبيت JeikCode CLI في PATH...".into(),
        Msg::OnboardingInstallCliSuccess { path } =>
            format!("✓ تم تثبيت JeikCode CLI في PATH: {path}").into(),
        Msg::OnboardingInstallCliFailed { error } =>
            format!("تعذر تثبيت JeikCode CLI في PATH: {error}").into(),
        Msg::AttachMaxImagesLimit { limit } =>
            format!("يمكنك إرفاق ما يصل إلى {limit} صور في الطلب الواحد. يمكنك رفع هذا الحد من إعدادات النظام.").into(),
        Msg::StatusBgTasksBadge { count } => format!("{count} مهام خلفية").into(),
        Msg::BgTaskPromotedBadge { id } => format!("[منقولة للخلفية {id}]").into(),
        Msg::BgTaskDetachedBadge { id } => format!("[خدمة دائمة {id}]").into(),
        Msg::BgTaskHandoffBadge { id } => format!("[مسلّمة للمستخدم {id}]").into(),
        Msg::SysEventTaskCompleted => "اكتملت المهمة الخلفية".into(),
        Msg::SysEventTaskFailed => "فشلت المهمة الخلفية".into(),
        Msg::SysEventUserTerminated => "أوقف المستخدم المهمة يدوياً".into(),
        Msg::SysEventExternalKilled => "تم إنهاء العملية الخلفية بإشارة خارجية".into(),
        Msg::SysEventHardTimeout => "تجاوزت المهمة الحد الأقصى للمهلة وتم إيقافها".into(),
        Msg::SysEventHardTimeoutWarning => "المهمة تقترب من الحد الأقصى للمهلة".into(),
        Msg::SysEventDaemonRestarted => "تنبيه حول مهام غير مكتملة قبل إعادة تشغيل الخدمة".into(),
        Msg::SysEventProgressPulse => "فحص التقدم الدوري".into(),
        Msg::SysEventTaskUpdate => "تحديث مهمة الخلفية".into(),
        Msg::TasksPanelHeader { foreground, background } => format!("العمليات · أمامي {foreground} · خلفي {background}").into(),
        Msg::TasksPanelMore { count } => format!("… والمزيد {count} · /tasks لعرض القائمة").into(),
        Msg::CmdDescTasks => "المهام الخلفية".into(),
        Msg::CmdDescProcess => "فتح عارض تفاصيل العملية".into(),
        Msg::TasksModalTitle => "قائمة العمليات".into(),
        Msg::TasksModalEmpty => "لا توجد مهام خلفية نشطة".into(),
        Msg::TasksModalHint => "↑/↓ اختيار · Enter السجل · t استلام الطرفية · k إيقاف · Esc إغلاق".into(),
        Msg::TasksLogTitle { id } => format!("سجل المهمة · {id}").into(),
        Msg::TasksLogHint => "↑/↓ تمرير · PgUp/PgDn صفحة · Esc رجوع".into(),
        Msg::TasksLogMissing => "ملف السجل غير متاح".into(),
        Msg::TasksAttachTitle { id } => format!("استلام المهمة · {id}").into(),
        Msg::TasksAttachHint => "Enter إرسال · Esc رجوع (العملية تستمر)".into(),
        Msg::TasksAttachUnavailable => "إدخال الطرفية متاح فقط لمهام PTY قيد التشغيل".into(),
        Msg::TasksPtyAgentControlled => "الوكيل يتولى هذا الطرفية؛ انتظر حتى يسلم الوكيل الإدخال إليك".into(),
        Msg::TasksAttachInputLabel => "الإدخال".into(),
        Msg::Sleeping => "في وضع السكون".into(),
        Msg::TasksPtyWaitingBadge => "إدخال".into(),
        Msg::TasksPtyWaitingHint { count } => {
            format!("{count} طرفية بانتظار الإدخال · Ctrl+G").into()
        }
        Msg::TasksPtyTabHint => {
            "Tab/Shift+Tab تبديل · Enter إرسال · Shift+Enter سطر جديد · Ctrl+Enter/F2 إعادة إلى Agent · Ctrl+C ^C · Ctrl+H إخفاء · Esc رجوع".into()
        }
        Msg::TasksPtyLockedHint => "Tab/Shift+Tab تبديل · Esc/Ctrl+G رجوع".into(),
        Msg::TasksPtyOwnerChanged => {
            "عاد التحكم في الإدخال إلى الذكاء الاصطناعي قبل الإرسال؛ اضغط Esc للعودة.".into()
        }
        Msg::TasksPtyExited => "انتهت عملية الطرفية.".into(),
        Msg::TasksPtyMaskOn => "مخفي".into(),
        Msg::TasksPtyMaskOff => "مرئي".into(),
        Msg::TasksKillHint { id } => format!("اضغط k مرة أخرى لإيقاف {id}").into(),
        Msg::TasksKilled { id } => format!("تم إيقاف {id}").into(),
        Msg::TasksKilling { id } => format!("تم إرسال إشارة الإيقاف إلى {id}").into(),
        Msg::TasksKillFailed { id } => format!("تعذر إيقاف {id}").into(),
        Msg::ProcessModalTitle => "عارض العملية".into(),
        Msg::ProcessModalEmpty => "لا توجد تفاصيل للعملية بعد".into(),
        Msg::ProcessModalHint => "↑/↓ اختيار · Enter/مسافة طي · PgUp/PgDn تمرير · Esc إغلاق".into(),
        Msg::ProcessKindThinking => "تفكير".into(),
        Msg::ProcessKindTool => "أداة".into(),
        Msg::ProcessKindEvent => "حدث مهمة".into(),
        Msg::TaskKindPromoted => "أمامي".into(),
        Msg::TaskKindDetached => "خلفي".into(),
        Msg::TaskKindHandoff => "تسليم للمستخدم".into(),
        Msg::SystemEventOwnerUser => "المستخدم".into(),
        Msg::SystemEventOwnerAgent => "Agent".into(),
        Msg::SystemEventReason { detail } => format!("السبب: {detail}").into(),
        Msg::CacheEstimateMarker => "تقدير".into(),
        Msg::CmdDescTokens => "استخدام السياق".into(),
        Msg::TokensModalTitle => "استخدام الرموز والسياق".into(),
        Msg::TokensModalHint => "↑/↓ تمرير · PgUp/PgDn صفحة · Esc إغلاق".into(),
        Msg::WelcomeTipTokens => "عرض استخدام السياق".into(),
        Msg::WelcomeTipCtrlT => "تبديل شدة التفكير".into(),
        Msg::WelcomeTipPageKeys => "تصفح قائمة المهام صفحة بصفحة".into(),
        Msg::WelcomeTipTaskPageKeys => "تصفح قائمة المهام النشطة صفحة بصفحة".into(),
        Msg::ProviderPanelFieldReasoningEffort => "قوة التفكير".into(),
        Msg::InitCodeGraphTitle => "بناء رسم الكود".into(),
        Msg::InitCodeGraphBody => "تأكد من أن الدليل الحالي ليس جذرًا ضخمًا (مثل /root أو جذر القرص C: أو دليل كبير يضم عدة مشاريع غير مترابطة)، وإلا فسيسبب ضوضاء واستهلاكًا كبيرًا للأداء.".into(),
        Msg::InitCodeGraphConfirm => "تم التأكيد".into(),
        Msg::InitCodeGraphCancel => "إلغاء".into(),
        Msg::InitCodeGraphBusy => "جارٍ تهيئة رسم الكود…".into(),
        Msg::InitCodeGraphSuccessTitle => "تمت تهيئة رسم الكود بنجاح".into(),
        Msg::InitCodeGraphSuccessBody => "تم إنشاء فهرس .jeikcode/codegraph للمشروع الحالي.".into(),
        Msg::InitCodeGraphFailed => "فشلت تهيئة رسم الكود".into(),
        Msg::InitCodeGraphNoticeHint => "Enter / Esc للإغلاق".into(),
        Msg::CmdDescWebui => "فتح واجهة الويب".into(),
        Msg::CmdDescModelAdd => "إدارة النماذج".into(),
        Msg::CmdDescNew => "بدء محادثة جديدة (مسح المحادثة)".into(),
        Msg::CmdDescSessions => "عرض سجل الجلسات وتبديلها".into(),
        Msg::CmdDescInit => "تهيئة رسم الكود".into(),
        Msg::CmdDescSetup => "إعادة تهيئة JeikCode".into(),
        Msg::SetupConfirmTitle => "/setup إعادة التهيئة".into(),
        Msg::SetupConfirmBody =>
            "ستتم إعادة مزامنة موارد الإعداد الافتراضية والمطالبات والإعدادات إلى القيم الافتراضية، وإعادة تحميل المهارات والأوامر.\nيتم الاحتفاظ بسجل المحادثات وسجلات الجلسات وجلسات المشروع وإعدادات النماذج، ولن يتم حذفها.\nبعد التأكيد سيتم مسح الشاشة والعودة إلى صفحة الترحيب. هل تريد المتابعة؟".into(),
        Msg::SetupConfirmAccept => "تأكيد إعادة التعيين".into(),
        Msg::SetupConfirmCancel => "إلغاء".into(),
        Msg::HintMultiLineInput =>
            "  ⓘ سطر جديد: Ctrl+J، Shift/Ctrl+Enter، Alt+Enter ملء الشاشة\n    لصق صورة: Alt+V\n\n"
                .into(),
        Msg::CtxLabelSkillsPrompt => "موجه المهارات".into(),
        Msg::CtxLabelMcpPrompt => "موجه MCP".into(),
        Msg::CliHelpResume => "استئناف جلسة محددة حسب المعرّف (أو \"latest\")".into(),
        Msg::CliHelpInitialPrompt => "تشغيل الواجهة التفاعلية وإرسال رسالة ابتدائية فورًا".into(),
        _ => super::en::en(msg),
    }
}
